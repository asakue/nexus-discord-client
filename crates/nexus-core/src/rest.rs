//! Discord REST v10 client with a per-route token-bucket rate limiter.

use crate::error::{Error, Result};
use crate::ids::Id;
use crate::models::{Attachment, Channel, Guild, GuildMember, Message, UploadFile, User};
use reqwest::header::{HeaderMap, HeaderValue, AUTHORIZATION};
use reqwest::{Method, StatusCode};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tracing::{debug, warn};

const API: &str = "https://discord.com/api/v10";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthScheme {
    /// A user account token: sent verbatim.
    User,
    /// A bot token: sent with the `Bot ` prefix.
    Bot,
}

/// The rate-limit bucket for one route.
#[derive(Clone, Copy)]
struct Bucket {
    remaining: u32,
    reset_at: Instant,
}

#[derive(Default)]
struct LimiterState {
    buckets: HashMap<String, Bucket>,
    /// Set when Discord returns a global 429.
    global_until: Option<Instant>,
}

/// Route-aware rate limiter. Discord buckets by method + path with ids collapsed
/// into `:id` placeholders, which is exactly what `route_key` produces.
///
/// The state never needs `unwrap`: a poisoned mutex only means some other task
/// panicked while holding it, and the bucket map is still perfectly readable.
#[derive(Default)]
pub struct RateLimiter {
    state: Mutex<LimiterState>,
}

impl RateLimiter {
    /// Lock the bucket state, recovering from a poisoned mutex instead of
    /// taking the whole client down with it.
    fn state(&self) -> std::sync::MutexGuard<'_, LimiterState> {
        self.state.lock().unwrap_or_else(|poisoned| {
            tracing::warn!("rate limiter state was poisoned, recovering");
            poisoned.into_inner()
        })
    }

    fn route_key(method: &Method, route: &str) -> String {
        let mut key = String::with_capacity(route.len() + 8);
        key.push_str(method.as_str());
        key.push(' ');
        for segment in route.trim_start_matches('/').split('/') {
            if segment.is_empty() {
                continue;
            }
            key.push('/');
            if segment.chars().all(|c| c.is_ascii_digit()) {
                key.push_str(":id");
            } else {
                key.push_str(segment.split('?').next().unwrap_or(segment));
            }
        }
        key
    }

    /// Wait until the caller is allowed to make one request on `key`.
    async fn acquire(&self, key: &str) {
        loop {
            let wait = {
                let mut state = self.state();
                let now = Instant::now();
                if let Some(until) = state.global_until {
                    if now < until {
                        Some(until - now)
                    } else {
                        state.global_until = None;
                        None
                    }
                } else {
                    None
                }
                .or_else(|| match state.buckets.get_mut(key) {
                    None => None,
                    Some(bucket) if bucket.remaining > 0 => {
                        bucket.remaining -= 1;
                        None
                    }
                    Some(bucket) if now >= bucket.reset_at => {
                        state.buckets.remove(key);
                        None
                    }
                    Some(bucket) => Some(bucket.reset_at - now),
                })
            };

            match wait {
                None => return,
                Some(d) => {
                    // Never sleep longer than a second at a time so a reset on the
                    // server side is picked up promptly.
                    tokio::time::sleep(d.min(Duration::from_millis(750))).await;
                }
            }
        }
    }

    fn observe(&self, key: &str, headers: &HeaderMap) {
        let get = |name: &str| {
            headers
                .get(name)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<f64>().ok())
        };
        let remaining = get("x-ratelimit-remaining").map(|v| v as u32);
        let reset_after = get("x-ratelimit-reset-after").map(Duration::from_secs_f64);
        let global = headers
            .get("x-ratelimit-global")
            .and_then(|v| v.to_str().ok())
            .map(|v| v == "true")
            .unwrap_or(false);

        let mut state = self.state();
        if global {
            let secs = reset_after.unwrap_or(Duration::from_secs(1));
            state.global_until = Some(Instant::now() + secs);
            return;
        }
        if let (Some(remaining), Some(reset_after)) = (remaining, reset_after) {
            state.buckets.insert(
                key.to_string(),
                Bucket {
                    remaining,
                    reset_at: Instant::now() + reset_after,
                },
            );
        }
    }

    fn force_wait(&self, d: Duration) {
        self.state().global_until = Some(Instant::now() + d);
    }
}

const MAX_DOWNLOAD_BYTES: usize = 25 * 1024 * 1024;

const ALLOWED_CDN_HOSTS: &[&str] = &[
    "cdn.discordapp.com",
    "media.discordapp.net",
    "images-ext-1.discordapp.net",
    "images-ext-2.discordapp.net",
    "attachments.discordapp.net",
];

/// Validate that a URL points strictly to an HTTPS Discord CDN host with no userinfo.
pub fn is_allowed_cdn_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    let host = authority
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    ALLOWED_CDN_HOSTS.contains(&host.as_str())
}

#[derive(Clone)]
pub struct Rest {
    http: reqwest::Client,
    cdn: reqwest::Client,
    token: String,
    scheme: AuthScheme,
    limiter: Arc<RateLimiter>,
}

impl std::fmt::Debug for Rest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Rest")
            .field("scheme", &self.scheme)
            .finish_non_exhaustive()
    }
}

impl Rest {
    /// Build a client. `token` may or may not carry the `Bot ` prefix; the
    /// prefix decides the authentication scheme.
    pub fn new(token: impl Into<String>) -> Result<Self> {
        let raw: String = token.into().trim().to_string();
        let (scheme, token) = match raw.strip_prefix("Bot ") {
            Some(rest) => (AuthScheme::Bot, rest.trim().to_string()),
            None => (AuthScheme::User, raw),
        };
        if token.is_empty() {
            return Err(Error::Unauthorized);
        }

        let auth_header_value = match scheme {
            AuthScheme::Bot => format!("Bot {token}"),
            AuthScheme::User => token.clone(),
        };
        let mut auth_val =
            HeaderValue::from_str(&auth_header_value).map_err(|e| Error::Other(e.to_string()))?;
        auth_val.set_sensitive(true);

        let mut headers = HeaderMap::new();
        headers.insert(AUTHORIZATION, auth_val);
        headers.insert(
            reqwest::header::USER_AGENT,
            HeaderValue::from_static(
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) \
                 discord/1.0.9180 Chrome/128.0.6613.186 Electron/32.2.7 Safari/537.36",
            ),
        );
        if scheme == AuthScheme::User {
            headers.insert(
                "X-Super-Properties",
                HeaderValue::from_str(&super_properties())
                    .map_err(|e| Error::Other(e.to_string()))?,
            );
        }

        let http = reqwest::Client::builder()
            .default_headers(headers)
            .timeout(Duration::from_secs(30))
            .build()?;

        let mut cdn_headers = HeaderMap::new();
        cdn_headers.insert(
            reqwest::header::USER_AGENT,
            HeaderValue::from_static("Mozilla/5.0 (Windows NT 10.0; Win64; x64) nexus/0.1"),
        );
        let cdn = reqwest::Client::builder()
            .default_headers(cdn_headers)
            .timeout(Duration::from_secs(20))
            .build()?;

        Ok(Rest {
            http,
            cdn,
            token,
            scheme,
            limiter: Arc::new(RateLimiter::default()),
        })
    }

    pub fn scheme(&self) -> AuthScheme {
        self.scheme
    }

    /// The raw token without any auth prefix, as the gateway wants it.
    pub fn token(&self) -> &str {
        &self.token
    }

    async fn send<T: DeserializeOwned>(&self, method: Method, route: &str) -> Result<T> {
        self.send_with(method, route, None, None).await
    }

    async fn send_with<T: DeserializeOwned>(
        &self,
        method: Method,
        route: &str,
        body: Option<&Value>,
        files: Option<(&[UploadFile], &Value)>,
    ) -> Result<T> {
        let key = RateLimiter::route_key(&method, route);
        let url = format!("{API}{route}");

        for attempt in 0..4u32 {
            self.limiter.acquire(&key).await;

            let mut req = self.http.request(method.clone(), &url);
            if let Some((files, payload)) = files {
                let mut form =
                    reqwest::multipart::Form::new().text("payload_json", payload.to_string());
                for (i, file) in files.iter().enumerate() {
                    let part = reqwest::multipart::Part::bytes(file.bytes.clone())
                        .file_name(file.filename.clone())
                        .mime_str(&file.content_type)
                        .map_err(|e| Error::Other(e.to_string()))?;
                    form = form.part(format!("files[{i}]"), part);
                }
                req = req.multipart(form);
            } else if let Some(body) = body {
                req = req.json(body);
            }

            let resp = match req.send().await {
                Ok(r) => r,
                Err(e) if e.is_timeout() && attempt < 3 => {
                    warn!(route, "request timed out, retrying");
                    tokio::time::sleep(Duration::from_millis(400 * (attempt as u64 + 1))).await;
                    continue;
                }
                Err(e) => return Err(e.into()),
            };

            let status = resp.status();
            self.limiter.observe(&key, resp.headers());

            if status == StatusCode::TOO_MANY_REQUESTS {
                let retry_after = resp
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse::<f64>().ok())
                    .unwrap_or(1.0);
                warn!(route, retry_after, "429 from discord, backing off");
                self.limiter
                    .force_wait(Duration::from_secs_f64(retry_after.max(0.05)));
                continue;
            }

            if status == StatusCode::UNAUTHORIZED {
                return Err(Error::Unauthorized);
            }

            let bytes = resp.bytes().await?;
            if !status.is_success() {
                return Err(Error::Api {
                    status: status.as_u16(),
                    body: String::from_utf8_lossy(&bytes).chars().take(600).collect(),
                });
            }
            if bytes.is_empty() {
                return serde_json::from_slice::<T>(b"null").map_err(Error::Json);
            }
            return serde_json::from_slice(&bytes).map_err(Error::Json);
        }

        Err(Error::RateLimited {
            retry_after_ms: 4000,
        })
    }

    // ----------------------------------------------------------------- rest

    pub async fn get_gateway(&self) -> Result<String> {
        let v: Value = self.send(Method::GET, "/gateway").await?;
        v.get("url")
            .and_then(|u| u.as_str())
            .map(|s| s.to_string())
            .ok_or_else(|| Error::Other("gateway response had no url".into()))
    }

    pub async fn current_user(&self) -> Result<User> {
        self.send(Method::GET, "/users/@me").await
    }

    pub async fn guilds(&self) -> Result<Vec<Guild>> {
        self.send(Method::GET, "/users/@me/guilds").await
    }

    pub async fn guild_channels(&self, guild: Id) -> Result<Vec<Channel>> {
        self.send(Method::GET, &format!("/guilds/{guild}/channels"))
            .await
    }

    pub async fn private_channels(&self) -> Result<Vec<Channel>> {
        self.send(Method::GET, "/users/@me/channels").await
    }

    pub async fn channel_messages(
        &self,
        channel: Id,
        before: Option<Id>,
        limit: u8,
    ) -> Result<Vec<Message>> {
        let limit = limit.clamp(1, 100);
        let route = match before {
            Some(b) => format!("/channels/{channel}/messages?limit={limit}&before={b}"),
            None => format!("/channels/{channel}/messages?limit={limit}"),
        };
        self.send(Method::GET, &route).await
    }

    pub async fn send_message(
        &self,
        channel: Id,
        content: &str,
        reply_to: Option<Id>,
        files: &[UploadFile],
    ) -> Result<Message> {
        let mut payload = json!({ "content": content });
        if let Some(reply) = reply_to {
            payload["message_reference"] = json!({
                "message_id": reply.to_string(),
                "channel_id": channel.to_string(),
                "fail_if_not_exists": false,
            });
        }

        let route = format!("/channels/{channel}/messages");
        if files.is_empty() {
            return self
                .send_with(Method::POST, &route, Some(&payload), None)
                .await;
        }
        self.send_with(Method::POST, &route, None, Some((files, &payload)))
            .await
    }

    pub async fn edit_message(&self, channel: Id, message: Id, content: &str) -> Result<Message> {
        self.send_with(
            Method::PATCH,
            &format!("/channels/{channel}/messages/{message}"),
            Some(&json!({ "content": content })),
            None,
        )
        .await
    }

    pub async fn delete_message(&self, channel: Id, message: Id) -> Result<()> {
        let _: Value = self
            .send(
                Method::DELETE,
                &format!("/channels/{channel}/messages/{message}"),
            )
            .await?;
        Ok(())
    }

    pub async fn add_reaction(&self, channel: Id, message: Id, emoji: &str) -> Result<()> {
        let encoded = encode_emoji(emoji);
        let _: Value = self
            .send(
                Method::PUT,
                &format!("/channels/{channel}/messages/{message}/reactions/{encoded}/@me"),
            )
            .await?;
        Ok(())
    }

    pub async fn remove_reaction(&self, channel: Id, message: Id, emoji: &str) -> Result<()> {
        let encoded = encode_emoji(emoji);
        let _: Value = self
            .send(
                Method::DELETE,
                &format!("/channels/{channel}/messages/{message}/reactions/{encoded}/@me"),
            )
            .await?;
        Ok(())
    }

    pub async fn pinned_messages(&self, channel: Id) -> Result<Vec<Message>> {
        self.send(Method::GET, &format!("/channels/{channel}/pins"))
            .await
    }

    pub async fn guild_members(&self, guild: Id, limit: u16) -> Result<Vec<GuildMember>> {
        let limit = limit.clamp(1, 1000);
        self.send(
            Method::GET,
            &format!("/guilds/{guild}/members?limit={limit}"),
        )
        .await
    }

    pub async fn trigger_typing(&self, channel: Id) -> Result<()> {
        let _: Value = self
            .send(Method::POST, &format!("/channels/{channel}/typing"))
            .await?;
        Ok(())
    }

    pub async fn open_dm(&self, user: Id) -> Result<Channel> {
        let payload = json!({ "recipient_id": user });
        self.send_with(Method::POST, "/users/@me/channels", Some(&payload), None)
            .await
    }

    /// Download an attachment from an allowed Discord CDN host without sending auth headers.
    pub async fn download(&self, url: &str) -> Result<Vec<u8>> {
        if !is_allowed_cdn_url(url) {
            return Err(Error::Other("blocked non-CDN download URL".into()));
        }
        let mut resp = self.cdn.get(url).send().await?;
        if !resp.status().is_success() {
            return Err(Error::Api {
                status: resp.status().as_u16(),
                body: "attachment download failed".into(),
            });
        }
        if let Some(len) = resp.content_length() {
            if len > MAX_DOWNLOAD_BYTES as u64 {
                return Err(Error::Other("attachment exceeds 25 MiB limit".into()));
            }
        }
        let mut out = Vec::new();
        while let Some(chunk) = resp.chunk().await? {
            if out.len().saturating_add(chunk.len()) > MAX_DOWNLOAD_BYTES {
                return Err(Error::Other("attachment exceeds 25 MiB limit".into()));
            }
            out.extend_from_slice(&chunk);
        }
        Ok(out)
    }

    /// Fetch a small image for the UI (avatars, icons). Never fails hard.
    pub async fn fetch_image(&self, url: &str) -> Result<Vec<u8>> {
        debug!(url, "fetching image");
        self.download(url).await
    }
}

fn encode_emoji(emoji: &str) -> String {
    emoji
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b == b'_' || b == b'-' {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

impl Message {
    pub fn first_image(&self) -> Option<&Attachment> {
        self.attachments.iter().find(|a| a.is_image())
    }
}

/// Discord's `X-Super-Properties` header, a base64 encoded JSON blob.
pub(crate) fn super_properties() -> String {
    use base64::Engine;
    let props = json!({
        "os": "Windows",
        "browser": "Chrome",
        "device": "",
        "system_locale": "en-US",
        "browser_user_agent": "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
                               (KHTML, like Gecko) discord/1.0.9180 Chrome/128.0.6613.186 \
                               Electron/32.2.7 Safari/537.36",
        "browser_version": "32.2.7",
        "os_version": "10",
        "release_channel": "stable",
        "client_version": "1.0.9180",
        "client_build_number": 335_520,
        "native_build_number": 51_941,
        "client_event_source": null,
    });
    base64::engine::general_purpose::STANDARD.encode(props.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_bot_vs_user_scheme() {
        let user = Rest::new("my-user-token").unwrap();
        assert_eq!(user.scheme(), AuthScheme::User);
        assert_eq!(user.token(), "my-user-token");

        let bot = Rest::new("Bot my-bot-token").unwrap();
        assert_eq!(bot.scheme(), AuthScheme::Bot);
        assert_eq!(bot.token(), "my-bot-token");
    }

    #[test]
    fn validates_allowed_cdn_urls() {
        assert!(is_allowed_cdn_url(
            "https://cdn.discordapp.com/avatars/1/abc.png?size=96"
        ));
        assert!(is_allowed_cdn_url(
            "https://MEDIA.DISCORDAPP.NET/attachments/1/2/pic.png"
        ));
        assert!(!is_allowed_cdn_url(
            "http://cdn.discordapp.com/avatars/1/abc.png"
        ));
        assert!(!is_allowed_cdn_url("https://evil.example.com/payload.png"));
        assert!(!is_allowed_cdn_url(
            "https://cdn.discordapp.com@evil.example.com/a.png"
        ));
    }

    #[test]
    fn collapses_snowflakes_in_route_key() {
        assert_eq!(
            RateLimiter::route_key(&Method::GET, "/channels/123456789/messages?limit=50"),
            "GET /channels/:id/messages"
        );
    }
}
