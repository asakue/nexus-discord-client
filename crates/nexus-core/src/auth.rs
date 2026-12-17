//! Account authentication.
//!
//! Discord does not hand out tokens with a single call any more: a password
//! login can answer with a token, demand a second factor, or demand an hCaptcha
//! solved by a human. There is also a QR flow where an already signed-in phone
//! approves the session, which is the smoothest way in for a desktop client.
//!
//! Three entry points:
//! * [`AuthClient::login`] — email/username + password.
//! * [`AuthClient::mfa_totp`] / [`AuthClient::mfa_backup`] — second factor.
//! * [`QrSession`] — remote auth (QR code the phone scans).

use crate::error::{Error, Result};
use base64::Engine;
use rsa::pkcs8::EncodePublicKey;
use rsa::{Oaep, RsaPrivateKey, RsaPublicKey};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};
use tracing::{debug, info};

const API: &str = "https://discord.com/api/v10";
const REMOTE_AUTH: &str = "wss://remote-auth-gateway.discord.gg/?v=2";

/// What `/auth/login` can answer.
#[derive(Debug, Clone, PartialEq)]
pub enum LoginOutcome {
    /// We have a session token.
    Token { token: String, mfa: bool },
    /// A second factor is required; pass `ticket` to `mfa_totp`/`mfa_backup`.
    Mfa {
        ticket: String,
        methods: Vec<String>,
    },
    /// Discord wants a CAPTCHA solved by a person before it will look at the
    /// password at all.
    Captcha(CaptchaChallenge),
    /// The account needs email/phone verification first.
    Verification { message: String },
    /// Wrong password, unknown login, or a disabled account.
    Rejected { code: String, message: String },
    /// Too many attempts.
    RateLimited { retry_after_ms: u64 },
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct CaptchaChallenge {
    pub service: String,
    pub sitekey: String,
    pub session_id: Option<String>,
    pub rqdata: Option<String>,
    pub rqtoken: Option<String>,
}

impl LoginOutcome {
    pub fn is_token(&self) -> bool {
        matches!(self, LoginOutcome::Token { .. })
    }
}

fn str_field(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(|x| x.as_str()).map(str::to_string)
}

/// Turn a `/auth/login` response into an outcome. Split out so it is testable
/// against captured payloads without touching the network.
pub fn parse_login_response(status: u16, body: &Value) -> LoginOutcome {
    if status == 429 {
        let retry = body
            .get("retry_after")
            .and_then(|v| v.as_f64())
            .map(|s| (s * 1000.0) as u64)
            .unwrap_or(5000);
        return LoginOutcome::RateLimited {
            retry_after_ms: retry,
        };
    }

    if let Some(token) = str_field(body, "token") {
        let mfa = body.get("mfa").and_then(|v| v.as_bool()).unwrap_or(false);
        return LoginOutcome::Token { token, mfa };
    }

    // 2FA: { "mfa": true, "ticket": "...", "sms": false, "login_instance_id": ... }
    if body.get("mfa").and_then(|v| v.as_bool()) == Some(true) {
        if let Some(ticket) = str_field(body, "ticket") {
            let mut methods = vec!["totp".to_string()];
            if body.get("sms").and_then(|v| v.as_bool()) == Some(true) {
                methods.push("sms".into());
            }
            if body.get("webauthn_challenge").is_some() {
                methods.push("webauthn".into());
            }
            return LoginOutcome::Mfa { ticket, methods };
        }
    }

    // CAPTCHA: { "captcha_key": ["captcha-required"], "captcha_sitekey": ..., ... }
    if body.get("captcha_key").is_some() || body.get("captcha_service").is_some() {
        return LoginOutcome::Captcha(CaptchaChallenge {
            service: str_field(body, "captcha_service").unwrap_or_else(|| "hcaptcha".into()),
            sitekey: str_field(body, "captcha_sitekey").unwrap_or_default(),
            session_id: str_field(body, "captcha_session_id"),
            rqdata: str_field(body, "captcha_rqdata"),
            rqtoken: str_field(body, "captcha_rqtoken"),
        });
    }

    // Explicit field errors: { "code": 50035, "errors": { "login": { "_errors": [ { "code": "INVALID_LOGIN", ... } ] } } }
    let first_error = body
        .get("errors")
        .and_then(|e| e.as_object())
        .and_then(|e| e.values().next())
        .and_then(|v| v.get("_errors"))
        .and_then(|v| v.as_array())
        .and_then(|v| v.first())
        .cloned();

    if let Some(err) = first_error {
        let code = str_field(&err, "code").unwrap_or_default();
        let message = str_field(&err, "message")
            .or_else(|| str_field(body, "message"))
            .unwrap_or_else(|| "login rejected".into());
        if code == "ACCOUNT_DISABLED" || message.to_lowercase().contains("disabled") {
            return LoginOutcome::Rejected { code, message };
        }
        if code == "EMAIL_VERIFICATION_REQUIRED"
            || code == "PHONE_VERIFICATION_REQUIRED"
            || message.to_lowercase().contains("verify")
        {
            return LoginOutcome::Verification { message };
        }
        return LoginOutcome::Rejected { code, message };
    }

    let message = str_field(body, "message").unwrap_or_else(|| {
        if status == 200 {
            "unexpected login response".into()
        } else {
            format!("login failed with HTTP {status}")
        }
    });

    if body
        .get("required_actions")
        .and_then(|v| v.as_array())
        .map(|a| !a.is_empty())
        .unwrap_or(false)
    {
        return LoginOutcome::Verification { message };
    }

    let lower = message.to_lowercase();
    if lower.contains("verify") || lower.contains("verification") {
        return LoginOutcome::Verification { message };
    }

    LoginOutcome::Rejected {
        code: body
            .get("code")
            .and_then(|c| c.as_i64())
            .map(|c| c.to_string())
            .unwrap_or_default(),
        message,
    }
}

/// The unauthenticated REST client used for the login endpoints.
pub struct AuthClient {
    http: reqwest::Client,
    fingerprint: Option<String>,
}

impl AuthClient {
    pub fn new() -> Result<Self> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()?;
        Ok(AuthClient {
            http,
            fingerprint: None,
        })
    }

    /// `X-Fingerprint` is what lets Discord tie the login to this machine.
    pub async fn fingerprint(&mut self) -> Result<String> {
        if let Some(fp) = &self.fingerprint {
            return Ok(fp.clone());
        }
        // The fingerprint lives on the experiments endpoint; `/auth/fingerprint`
        // is not a GET route any more.
        let mut headers = self.base_headers()?;
        headers.insert(
            "X-Context-Properties",
            reqwest::header::HeaderValue::from_static("e30="),
        );
        let response = self
            .http
            .get(format!("{API}/experiments"))
            .headers(headers)
            .send()
            .await?;
        let body: Value = response.json().await.unwrap_or(Value::Null);
        let fp = str_field(&body, "fingerprint")
            .ok_or_else(|| Error::Other("Discord did not return an auth fingerprint".into()))?;
        debug!("obtained auth fingerprint");
        self.fingerprint = Some(fp.clone());
        Ok(fp)
    }

    fn base_headers(&self) -> Result<reqwest::header::HeaderMap> {
        use reqwest::header::{HeaderMap, HeaderValue};
        let mut headers = HeaderMap::new();
        headers.insert(
            reqwest::header::USER_AGENT,
            HeaderValue::from_static(
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) \
                 discord/1.0.9180 Chrome/128.0.6613.186 Electron/32.2.7 Safari/537.36",
            ),
        );
        headers.insert(
            reqwest::header::ORIGIN,
            HeaderValue::from_static("https://discord.com"),
        );
        headers.insert(
            reqwest::header::REFERER,
            HeaderValue::from_static("https://discord.com/login"),
        );
        headers.insert(
            "X-Super-Properties",
            HeaderValue::from_str(&crate::rest::super_properties())
                .map_err(|e| Error::Other(e.to_string()))?,
        );
        headers.insert("X-Discord-Locale", HeaderValue::from_static("en-US"));
        Ok(headers)
    }

    /// Email/username + password. `captcha_key` is the token from a solved
    /// hCaptcha challenge, when you have one.
    pub async fn login(
        &mut self,
        login: &str,
        password: &str,
        captcha_key: Option<&str>,
    ) -> Result<LoginOutcome> {
        let fingerprint = self.fingerprint().await?;
        let mut headers = self.base_headers()?;
        headers.insert(
            "X-Fingerprint",
            reqwest::header::HeaderValue::from_str(&fingerprint)
                .map_err(|e| Error::Other(e.to_string()))?,
        );
        let payload = json!({
            "login": login,
            "password": password,
            "undelete": false,
            "captcha_key": captcha_key,
            "login_source": Value::Null,
            "gift_code_sku_id": Value::Null,
        });
        let response = self
            .http
            .post(format!("{API}/auth/login"))
            .headers(headers)
            .json(&payload)
            .send()
            .await?;
        let status = response.status().as_u16();
        let body: Value = response.json().await.unwrap_or(Value::Null);
        let outcome = parse_login_response(status, &body);
        info!(kind = outcome_name(&outcome), "password login answered");
        Ok(outcome)
    }

    /// 6-digit authenticator code.
    pub async fn mfa_totp(&mut self, ticket: &str, code: &str) -> Result<LoginOutcome> {
        self.mfa("/auth/mfa/totp", ticket, code).await
    }

    /// 8-9 character backup code (dashes are stripped here).
    pub async fn mfa_backup(&mut self, ticket: &str, code: &str) -> Result<LoginOutcome> {
        let cleaned: String = code.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
        self.mfa("/auth/mfa/backup", ticket, &cleaned).await
    }

    async fn mfa(&mut self, path: &str, ticket: &str, code: &str) -> Result<LoginOutcome> {
        let fingerprint = self.fingerprint().await?;
        let mut headers = self.base_headers()?;
        headers.insert(
            "X-Fingerprint",
            reqwest::header::HeaderValue::from_str(&fingerprint)
                .map_err(|e| Error::Other(e.to_string()))?,
        );
        let payload = json!({
            "code": code,
            "ticket": ticket,
            "login_source": Value::Null,
            "gift_code_sku_id": Value::Null,
        });
        let response = self
            .http
            .post(format!("{API}{path}"))
            .headers(headers)
            .json(&payload)
            .send()
            .await?;
        let status = response.status().as_u16();
        let body: Value = response.json().await.unwrap_or(Value::Null);
        Ok(parse_login_response(status, &body))
    }

    /// Exchange a remote-auth ticket for a token (used by older gateway versions).
    pub async fn finish_remote_auth(&self, ticket: &str) -> Result<String> {
        let response = self
            .http
            .post(format!("{API}/users/@me/remote-auth/login"))
            .headers(self.base_headers()?)
            .json(&json!({ "ticket": ticket }))
            .send()
            .await?;
        let status = response.status().as_u16();
        let body: Value = response.json().await.unwrap_or(Value::Null);
        str_field(&body, "encrypted_token")
            .ok_or_else(|| Error::Other(format!("remote auth refused (HTTP {status}): {body}")))
    }
}

fn outcome_name(outcome: &LoginOutcome) -> &'static str {
    match outcome {
        LoginOutcome::Token { .. } => "token",
        LoginOutcome::Mfa { .. } => "mfa",
        LoginOutcome::Captcha(_) => "captcha",
        LoginOutcome::Verification { .. } => "verification",
        LoginOutcome::Rejected { .. } => "rejected",
        LoginOutcome::RateLimited { .. } => "rate_limited",
    }
}

// ------------------------------------------------------------------ QR flow --

/// One step of the remote-auth (QR) flow.
#[derive(Debug, Clone, PartialEq)]
pub enum QrEvent {
    /// The code is ready to show: render `url` as a QR code.
    ShowCode { url: String, fingerprint: String },
    /// The phone scanned it and showed which account it is.
    Scanned { user: String },
    /// Approved: here is the session token.
    Token { token: String },
    /// Nothing happened yet.
    Pending,
    /// The session was cancelled or expired.
    Closed(String),
}

/// Live remote-auth session. Drive it with [`QrSession::poll`] and stop with
/// [`QrSession::cancel`].
pub struct QrSession {
    write: futures_util::stream::SplitSink<
        tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
        tokio_tungstenite::tungstenite::Message,
    >,
    read: futures_util::stream::SplitStream<
        tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
    >,
    private_key: RsaPrivateKey,
    heartbeat: Duration,
    next_heartbeat: Instant,
    /// Ticket from the legacy `pending_login` op, if Discord sent one.
    pending_ticket: Option<String>,
    /// When to fall back to the legacy ticket exchange if `finish` stays away.
    post_deadline: Option<Instant>,
    post_attempted: bool,
    auth: AuthClient,
    finished: bool,
}

impl QrSession {
    pub async fn connect() -> Result<Self> {
        use futures_util::StreamExt;
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;

        // Discord's edge rejects a bare handshake: the request has to look like
        // it comes from the web client.
        let mut request = REMOTE_AUTH
            .into_client_request()
            .map_err(|e| Error::Ws(format!("remote auth request: {e}")))?;
        let headers = request.headers_mut();
        headers.insert(
            "Origin",
            reqwest::header::HeaderValue::from_static("https://discord.com"),
        );
        headers.insert(
            "User-Agent",
            reqwest::header::HeaderValue::from_static(
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) \
                 discord/1.0.9180 Chrome/128.0.6613.186 Electron/32.2.7 Safari/537.36",
            ),
        );
        headers.insert(
            "Accept-Language",
            reqwest::header::HeaderValue::from_static("en-US,en;q=0.9"),
        );
        let (ws, _) = tokio_tungstenite::connect_async(request)
            .await
            .map_err(|e| Error::Ws(format!("remote auth: {e}")))?;
        let (mut write, mut read) = ws.split();
        let (private_key, encoded) = generate_qr_keypair().await?;

        // Wait for `hello`, then identify our key.
        let hello = tokio::time::timeout(
            Duration::from_secs(15),
            read_until_hello(&mut write, &mut read),
        )
        .await
        .map_err(|_| Error::Timeout("remote auth hello"))??;

        let mut session = QrSession {
            write,
            read,
            private_key,
            heartbeat: Duration::from_millis(hello.max(1000)),
            next_heartbeat: Instant::now() + Duration::from_millis(hello.max(1000)),
            pending_ticket: None,
            post_deadline: None,
            post_attempted: false,
            auth: AuthClient::new()?,
            finished: false,
        };
        session
            .send(json!({ "op": "init", "encoded_public_key": encoded }))
            .await?;
        Ok(session)
    }

    async fn send(&mut self, payload: Value) -> Result<()> {
        use futures_util::SinkExt;
        self.write
            .send(tokio_tungstenite::tungstenite::Message::Text(
                payload.to_string(),
            ))
            .await
            .map_err(|e| Error::Ws(e.to_string()))
    }

    fn decrypt(&self, data: &str) -> Result<Vec<u8>> {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data.trim())
            .map_err(|e| Error::Other(format!("remote auth payload is not base64: {e}")))?;
        self.private_key
            .decrypt(Oaep::new::<Sha256>(), &bytes)
            .map_err(|e| Error::Other(format!("remote auth decryption failed: {e}")))
    }

    /// Poll for the next event without blocking for long. Call this in a loop.
    pub async fn poll(&mut self) -> Result<QrEvent> {
        use futures_util::StreamExt;
        if self.finished {
            return Ok(QrEvent::Closed("session finished".into()));
        }
        if Instant::now() >= self.next_heartbeat {
            self.next_heartbeat = Instant::now() + self.heartbeat;
            self.send(json!({ "op": "heartbeat" })).await?;
        }

        // Fallback for servers that only hand out a ticket: exchange it once the
        // `finish` op has had a moment to arrive. A failure here (Discord often
        // answers this route with a captcha demand) must not end the session —
        // the socket may still deliver the token.
        if let Some(deadline) = self.post_deadline {
            if !self.post_attempted && Instant::now() >= deadline {
                self.post_attempted = true;
                if let Some(ticket) = self.pending_ticket.clone() {
                    debug!("no finish op yet, trying the legacy ticket exchange");
                    match self.auth.finish_remote_auth(&ticket).await {
                        Ok(encrypted) => {
                            let token =
                                String::from_utf8_lossy(&self.decrypt(&encrypted)?).to_string();
                            self.finished = true;
                            return Ok(QrEvent::Token { token });
                        }
                        Err(e) => {
                            tracing::warn!(%e, "legacy remote-auth exchange failed, still waiting for finish");
                        }
                    }
                }
            }
        }

        let wait = self
            .next_heartbeat
            .saturating_duration_since(Instant::now())
            .max(Duration::from_millis(20))
            .min(Duration::from_millis(250));

        let frame = tokio::time::timeout(wait, self.read.next()).await;
        let frame = match frame {
            Err(_) => return Ok(QrEvent::Pending),
            Ok(None) => {
                self.finished = true;
                return Ok(QrEvent::Closed("remote auth socket closed".into()));
            }
            Ok(Some(Err(e))) => {
                self.finished = true;
                return Ok(QrEvent::Closed(e.to_string()));
            }
            Ok(Some(Ok(frame))) => frame,
        };

        let text = match frame {
            tokio_tungstenite::tungstenite::Message::Text(t) => t.as_str().to_string(),
            tokio_tungstenite::tungstenite::Message::Binary(b) => {
                String::from_utf8_lossy(&b).to_string()
            }
            tokio_tungstenite::tungstenite::Message::Close(frame) => {
                self.finished = true;
                let reason = frame
                    .map(|f| format!("{} {}", f.code, f.reason))
                    .unwrap_or_else(|| "no reason given".into());
                return Ok(QrEvent::Closed(format!("remote auth closed: {reason}")));
            }
            _ => return Ok(QrEvent::Pending),
        };

        let payload: Value = serde_json::from_str(&text)?;
        let op = payload.get("op").and_then(|o| o.as_str()).unwrap_or("");
        debug!(op, "remote auth op");

        match op {
            "nonce_proof" => {
                let encrypted = payload
                    .get("encrypted_nonce")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| Error::Other("nonce_proof without a nonce".into()))?;
                let nonce = self.decrypt(encrypted)?;
                let digest = Sha256::digest(&nonce);
                let proof = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest);
                self.send(json!({ "op": "nonce_proof", "proof": proof }))
                    .await?;
                Ok(QrEvent::Pending)
            }
            "pending_remote_init" => {
                let fingerprint = payload
                    .get("fingerprint")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string();
                Ok(QrEvent::ShowCode {
                    url: format!("https://discord.com/ra/{fingerprint}"),
                    fingerprint,
                })
            }
            // The phone approved and named the account (v2 calls it
            // `pending_finish`, older servers `pending_ticket`).
            "pending_finish" | "pending_ticket" => {
                let user = payload
                    .get("encrypted_user_payload")
                    .and_then(|v| v.as_str())
                    .map(|enc| self.decrypt(enc))
                    .transpose()?
                    .map(|bytes| String::from_utf8_lossy(&bytes).to_string())
                    .map(|s| {
                        // id:discriminator:avatar:username
                        let parts: Vec<&str> = s.split(':').collect();
                        parts.get(3).copied().unwrap_or("").to_string()
                    })
                    .unwrap_or_default();
                Ok(QrEvent::Scanned { user })
            }
            // Legacy: a ticket to exchange over REST. Modern sockets also send a
            // `finish` op with the token itself, and that route does not sit
            // behind a captcha, so wait for it instead of racing off to REST.
            "pending_login" => {
                if let Some(ticket) = payload.get("ticket").and_then(|v| v.as_str()) {
                    debug!("remote auth sent a ticket; waiting for the finish op");
                    self.pending_ticket = Some(ticket.to_string());
                    self.post_deadline = Some(Instant::now() + Duration::from_millis(1500));
                }
                Ok(QrEvent::Pending)
            }
            "finish" => {
                let encrypted = payload
                    .get("encrypted_token")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| Error::Other("finish without a token".into()))?;
                let token = String::from_utf8_lossy(&self.decrypt(encrypted)?).to_string();
                self.finished = true;
                Ok(QrEvent::Token { token })
            }
            "cancel" => {
                self.finished = true;
                Ok(QrEvent::Closed("login was cancelled on the phone".into()))
            }
            _ => Ok(QrEvent::Pending),
        }
    }

    pub async fn cancel(&mut self) {
        let _ = self.send(json!({ "op": "cancel" })).await;
        self.finished = true;
    }

    pub fn ticket(&self) -> Option<&str> {
        self.pending_ticket.as_deref()
    }
}

async fn generate_qr_keypair() -> Result<(RsaPrivateKey, String)> {
    tokio::task::spawn_blocking(|| {
        let private_key = RsaPrivateKey::new(&mut rand::rngs::OsRng, 2048)
            .map_err(|e| Error::Other(format!("rsa key generation failed: {e}")))?;
        let public_key = RsaPublicKey::from(&private_key);
        // Discord expects SubjectPublicKeyInfo DER ("BEGIN PUBLIC KEY"), base64
        // encoded without the PEM armour.
        let der = public_key
            .to_public_key_der()
            .map_err(|e| Error::Other(format!("public key encoding failed: {e}")))?;
        let encoded = base64::engine::general_purpose::STANDARD.encode(der.as_bytes());
        Ok((private_key, encoded))
    })
    .await
    .map_err(|e| Error::Other(format!("rsa key generation task failed: {e}")))?
}

async fn read_until_hello(
    write: &mut futures_util::stream::SplitSink<
        tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
        tokio_tungstenite::tungstenite::Message,
    >,
    read: &mut futures_util::stream::SplitStream<
        tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
    >,
) -> Result<u64> {
    use futures_util::StreamExt;
    let _ = write;
    while let Some(frame) = read.next().await {
        let frame = frame.map_err(|e| Error::Ws(e.to_string()))?;
        let text = match frame {
            tokio_tungstenite::tungstenite::Message::Text(t) => t.as_str().to_string(),
            tokio_tungstenite::tungstenite::Message::Binary(b) => {
                String::from_utf8_lossy(&b).to_string()
            }
            _ => continue,
        };
        let payload: Value = serde_json::from_str(&text)?;
        if payload.get("op").and_then(|o| o.as_str()) == Some("hello") {
            return Ok(payload
                .get("heartbeat_interval")
                .and_then(|v| v.as_u64())
                .unwrap_or(41_250));
        }
    }
    Err(Error::GatewayClosed(
        "remote auth closed before hello".into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::rngs::OsRng;

    fn body(raw: &str) -> Value {
        serde_json::from_str(raw).unwrap()
    }

    #[test]
    fn parses_a_successful_login() {
        // Shape captured from a real sign-in.
        let outcome = parse_login_response(
            200,
            &body(r#"{"token":"mfa.abc.def","user_id":"1","user_settings":{}}"#),
        );
        assert_eq!(
            outcome,
            LoginOutcome::Token {
                token: "mfa.abc.def".into(),
                mfa: false
            }
        );
    }

    #[test]
    fn parses_an_mfa_ticket() {
        let outcome = parse_login_response(
            200,
            &body(r#"{"mfa":true,"ticket":"aTRpY2tldA==","sms":false,"login_instance_id":"x"}"#),
        );
        match outcome {
            LoginOutcome::Mfa { ticket, methods } => {
                assert_eq!(ticket, "aTRpY2tldA==");
                assert_eq!(methods, vec!["totp".to_string()]);
            }
            other => panic!("expected mfa, got {other:?}"),
        }
    }

    #[test]
    fn parses_a_captcha_demand() {
        let outcome = parse_login_response(
            400,
            &body(
                r##"{"captcha_key":["captcha-required"],
                    "captcha_sitekey":"a9b5fb07-92ff-493f-86fe-352a2803b3df",
                    "captcha_service":"hcaptcha",
                    "captcha_session_id":"4470ad4c-0d24-45e3-a0c9-7a688a2a32fe",
                    "captcha_rqdata":"abc","captcha_rqtoken":"def"}"##,
            ),
        );
        match outcome {
            LoginOutcome::Captcha(c) => {
                assert_eq!(c.service, "hcaptcha");
                assert_eq!(c.sitekey, "a9b5fb07-92ff-493f-86fe-352a2803b3df");
                assert_eq!(c.rqdata.as_deref(), Some("abc"));
            }
            other => panic!("expected captcha, got {other:?}"),
        }
    }

    #[test]
    fn parses_a_rejected_password() {
        let outcome = parse_login_response(
            400,
            &body(
                r#"{"message":"Invalid login or password","code":50035,
                    "errors":{"login":{"_errors":[{"code":"INVALID_LOGIN",
                    "message":"Invalid login or password"}]}}}"#,
            ),
        );
        match outcome {
            LoginOutcome::Rejected { code, .. } => assert_eq!(code, "INVALID_LOGIN"),
            other => panic!("expected rejection, got {other:?}"),
        }
    }

    #[test]
    fn parses_rate_limiting() {
        let outcome = parse_login_response(429, &body(r#"{"retry_after":12.5,"global":true}"#));
        assert_eq!(
            outcome,
            LoginOutcome::RateLimited {
                retry_after_ms: 12_500
            }
        );
    }

    #[test]
    fn parses_a_verification_demand() {
        let outcome = parse_login_response(
            400,
            &body(r#"{"message":"You need to verify your email","code":50035}"#),
        );
        assert!(matches!(outcome, LoginOutcome::Verification { .. }));
    }

    /// The QR flow lives and dies by this encryption, so exercise it directly:
    /// encrypt with the exported public key exactly like Discord does, then
    /// decrypt it the way `QrSession` would.
    #[test]
    fn rsa_oaep_roundtrip_matches_the_qr_protocol() {
        let mut rng = OsRng;
        let private = RsaPrivateKey::new(&mut rng, 2048).unwrap();
        let public = RsaPublicKey::from(&private);
        let der = public.to_public_key_der().unwrap();
        let encoded = base64::engine::general_purpose::STANDARD.encode(der.as_bytes());
        // What we send in `init` must decode back to a usable public key.
        let raw = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .unwrap();
        let exported: RsaPublicKey =
            <RsaPublicKey as rsa::pkcs8::DecodePublicKey>::from_public_key_der(&raw).unwrap();

        let nonce = b"server-nonce";
        let ciphertext = exported
            .encrypt(&mut rng, Oaep::new::<Sha256>(), nonce)
            .unwrap();
        let plain = private.decrypt(Oaep::new::<Sha256>(), &ciphertext).unwrap();
        assert_eq!(plain, nonce);

        // The proof is base64url(sha256(nonce)) with padding stripped.
        let digest = Sha256::digest(&plain);
        let proof = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest);
        assert!(!proof.contains('='));
        assert!(!base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(&proof)
            .unwrap()
            .is_empty());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn qr_keypair_generation_offloads_to_blocking_pool() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(5)).await;
            let _ = tx.send(());
        });

        let (key_res, tick_res) = tokio::join!(generate_qr_keypair(), rx.recv());
        let (private_key, encoded) = key_res.unwrap();
        assert_eq!(tick_res, Some(()));
        assert!(!encoded.is_empty());
        let raw = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .unwrap();
        let pubkey =
            <RsaPublicKey as rsa::pkcs8::DecodePublicKey>::from_public_key_der(&raw).unwrap();
        assert_eq!(pubkey, RsaPublicKey::from(&private_key));
    }
}
