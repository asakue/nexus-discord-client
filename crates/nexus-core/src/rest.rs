//! Discord REST v10 client with a per-route token-bucket rate limiter.

use crate::error::{Error, Result};
use crate::ids::Id;
use crate::models::{
    Attachment, Channel, Guild, GuildMember, Invite, Message, Relationship, UploadFile, User,
};
use reqwest::header::{HeaderMap, HeaderValue, AUTHORIZATION};
use reqwest::{Method, StatusCode};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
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

const MAX_RATE_LIMIT_BUCKETS: usize = 512;
const MAX_RATE_LIMIT_SECS: f64 = 3600.0;

fn parse_duration_secs(secs: f64) -> Option<Duration> {
    if secs.is_finite() && secs >= 0.0 {
        Some(Duration::from_secs_f64(secs.min(MAX_RATE_LIMIT_SECS)))
    } else {
        None
    }
}

fn parse_retry_after_secs(body_retry: Option<f64>, header_retry: Option<f64>) -> Duration {
    let secs = body_retry
        .filter(|v| v.is_finite() && *v >= 0.0)
        .or_else(|| header_retry.filter(|v| v.is_finite() && *v >= 0.0))
        .unwrap_or(1.0)
        .clamp(0.05, MAX_RATE_LIMIT_SECS);
    Duration::from_secs_f64(secs)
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
/// into `:id` placeholders, which `route_key` produces, and `bucket_key` extends
/// with major parameter separation (`channels/{id}`, `guilds/{id}`, `webhooks/{id}`)
/// and reaction emoji collapsing.
///
/// The state never needs `unwrap`: a poisoned mutex only means some other task
/// panicked while holding it, and the bucket map is still perfectly readable.
#[derive(Default)]
pub struct RateLimiter {
    state: Mutex<LimiterState>,
    hits_429: AtomicU64,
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

    #[cfg_attr(not(test), allow(dead_code))]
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

    /// Bucket key that preserves Discord major parameters (`channels/{id}`,
    /// `guilds/{id}`, `webhooks/{id}`) while collapsing minor numeric IDs and
    /// reaction emoji path segments.
    fn bucket_key(method: &Method, route: &str) -> String {
        let mut key = String::with_capacity(route.len() + 8);
        key.push_str(method.as_str());
        key.push(' ');
        let mut prev: Option<&str> = None;
        for raw_segment in route.trim_start_matches('/').split('/') {
            let segment = raw_segment.split('?').next().unwrap_or(raw_segment);
            if segment.is_empty() {
                continue;
            }
            key.push('/');
            if prev == Some("reactions") {
                key.push_str(":emoji");
            } else if segment.bytes().all(|b| b.is_ascii_digit()) {
                if matches!(prev, Some("channels" | "guilds" | "webhooks")) {
                    key.push_str(segment);
                } else {
                    key.push_str(":id");
                }
            } else {
                key.push_str(segment);
            }
            prev = Some(segment);
        }
        key
    }

    fn prune_expired(buckets: &mut HashMap<String, Bucket>, now: Instant) {
        buckets.retain(|_, b| b.reset_at > now);
    }

    fn insert_bucket(
        buckets: &mut HashMap<String, Bucket>,
        now: Instant,
        key: &str,
        bucket: Bucket,
    ) {
        if buckets.len() >= 64 {
            Self::prune_expired(buckets, now);
        }
        if buckets.len() >= MAX_RATE_LIMIT_BUCKETS && !buckets.contains_key(key) {
            if let Some(oldest_key) = buckets
                .iter()
                .min_by_key(|(_, b)| b.reset_at)
                .map(|(k, _)| k.clone())
            {
                buckets.remove(&oldest_key);
            }
        }
        buckets.insert(key.to_string(), bucket);
    }

    /// Wait until the caller is allowed to make one request on `key`.
    async fn acquire(&self, key: &str) {
        loop {
            let wait = {
                let mut state = self.state();
                let now = Instant::now();
                if state.buckets.len() >= 64 {
                    Self::prune_expired(&mut state.buckets, now);
                }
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
                    Some(bucket) if now >= bucket.reset_at => {
                        state.buckets.remove(key);
                        None
                    }
                    Some(bucket) if bucket.remaining > 0 => {
                        bucket.remaining -= 1;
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
        let remaining = get("x-ratelimit-remaining")
            .filter(|v| v.is_finite() && *v >= 0.0)
            .map(|v| v.min(u32::MAX as f64) as u32);
        let reset_after = get("x-ratelimit-reset-after").and_then(parse_duration_secs);
        let global = headers
            .get("x-ratelimit-global")
            .and_then(|v| v.to_str().ok())
            .map(|v| v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);

        let mut state = self.state();
        let now = Instant::now();
        if global {
            let secs = reset_after.unwrap_or(Duration::from_secs(1));
            let until = now + secs;
            state.global_until = Some(match state.global_until {
                Some(prev) => prev.max(until),
                None => until,
            });
            return;
        }
        if let (Some(remaining), Some(reset_after)) = (remaining, reset_after) {
            Self::insert_bucket(
                &mut state.buckets,
                now,
                key,
                Bucket {
                    remaining,
                    reset_at: now + reset_after,
                },
            );
        }
    }

    fn handle_429(&self, key: &str, retry_after: Duration, global: bool) {
        self.hits_429.fetch_add(1, Ordering::Relaxed);
        let mut state = self.state();
        let now = Instant::now();
        let clamped = retry_after.min(Duration::from_secs_f64(MAX_RATE_LIMIT_SECS));
        let until = now + clamped;
        if global {
            state.global_until = Some(match state.global_until {
                Some(prev) => prev.max(until),
                None => until,
            });
            return;
        }
        Self::insert_bucket(
            &mut state.buckets,
            now,
            key,
            Bucket {
                remaining: 0,
                reset_at: until,
            },
        );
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

    pub fn rate_limit_hits(&self) -> u64 {
        self.limiter.hits_429.load(Ordering::Relaxed)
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
        let key = RateLimiter::bucket_key(&method, route);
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
                let header_global = resp
                    .headers()
                    .get("x-ratelimit-global")
                    .and_then(|v| v.to_str().ok())
                    .map(|v| v.eq_ignore_ascii_case("true"))
                    .unwrap_or(false);
                let header_retry = resp
                    .headers()
                    .get("retry-after")
                    .or_else(|| resp.headers().get("x-ratelimit-reset-after"))
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse::<f64>().ok());
                let body_bytes = resp.bytes().await.unwrap_or_default();
                let body_json = serde_json::from_slice::<Value>(&body_bytes).ok();
                let body_global = body_json
                    .as_ref()
                    .and_then(|v| v.get("global"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let body_retry = body_json
                    .as_ref()
                    .and_then(|v| v.get("retry_after"))
                    .and_then(|v| v.as_f64());

                let is_global = header_global || body_global;
                let retry_after = parse_retry_after_secs(body_retry, header_retry);
                warn!(
                    route,
                    retry_after_secs = retry_after.as_secs_f64(),
                    global = is_global,
                    "429 from discord, backing off"
                );
                self.limiter.handle_429(&key, retry_after, is_global);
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
        let payload = json!({ "recipient_id": user.to_string() });
        self.send_with(Method::POST, "/users/@me/channels", Some(&payload), None)
            .await
    }

    pub async fn pin_message(&self, channel: Id, message: Id) -> Result<()> {
        let _: Value = self
            .send(Method::PUT, &format!("/channels/{channel}/pins/{message}"))
            .await?;
        Ok(())
    }

    pub async fn unpin_message(&self, channel: Id, message: Id) -> Result<()> {
        let _: Value = self
            .send(
                Method::DELETE,
                &format!("/channels/{channel}/pins/{message}"),
            )
            .await?;
        Ok(())
    }

    pub async fn create_channel(
        &self,
        guild: Id,
        name: &str,
        kind: u8,
        parent_id: Option<Id>,
    ) -> Result<Channel> {
        let mut payload = json!({ "name": name, "type": kind });
        if let Some(pid) = parent_id {
            payload["parent_id"] = json!(pid.to_string());
        }
        self.send_with(
            Method::POST,
            &format!("/guilds/{guild}/channels"),
            Some(&payload),
            None,
        )
        .await
    }

    pub async fn create_invite(&self, channel: Id) -> Result<Invite> {
        let payload = json!({ "max_age": 86400, "max_uses": 0, "unique": false });
        self.send_with(
            Method::POST,
            &format!("/channels/{channel}/invites"),
            Some(&payload),
            None,
        )
        .await
    }

    pub async fn accept_invite(&self, code_or_url: &str) -> Result<Invite> {
        let code = normalize_invite_code(code_or_url);
        if code.is_empty() {
            return Err(Error::Other("empty invite code".into()));
        }
        self.send_with(
            Method::POST,
            &format!("/invites/{code}"),
            Some(&json!({})),
            None,
        )
        .await
    }

    pub async fn create_guild(&self, name: &str) -> Result<Guild> {
        self.send_with(
            Method::POST,
            "/guilds",
            Some(&json!({ "name": name })),
            None,
        )
        .await
    }

    pub async fn leave_guild(&self, guild: Id) -> Result<()> {
        let _: Value = self
            .send(Method::DELETE, &format!("/users/@me/guilds/{guild}"))
            .await?;
        Ok(())
    }

    pub async fn relationships(&self) -> Result<Vec<Relationship>> {
        self.send(Method::GET, "/users/@me/relationships").await
    }

    pub async fn send_friend_request(&self, username: &str) -> Result<()> {
        let trimmed = username.trim();
        let payload = if let Some((name, discrim)) = trimmed.split_once('#') {
            json!({
                "username": name,
                "discriminator": discrim.parse::<u16>().unwrap_or(0)
            })
        } else {
            json!({ "username": trimmed })
        };
        let _: Value = self
            .send_with(
                Method::POST,
                "/users/@me/relationships",
                Some(&payload),
                None,
            )
            .await?;
        Ok(())
    }

    pub async fn accept_friend_request(&self, user: Id) -> Result<()> {
        let _: Value = self
            .send_with(
                Method::PUT,
                &format!("/users/@me/relationships/{user}"),
                Some(&json!({})),
                None,
            )
            .await?;
        Ok(())
    }

    pub async fn remove_relationship(&self, user: Id) -> Result<()> {
        let _: Value = self
            .send(Method::DELETE, &format!("/users/@me/relationships/{user}"))
            .await?;
        Ok(())
    }

    pub async fn search_guild_messages(
        &self,
        guild: Id,
        channel: Option<Id>,
        query: &str,
    ) -> Result<Vec<Message>> {
        let encoded = encode_query(query);
        let route = match channel {
            Some(ch) => {
                format!("/guilds/{guild}/messages/search?content={encoded}&channel_id={ch}")
            }
            None => format!("/guilds/{guild}/messages/search?content={encoded}"),
        };
        let v: Value = self.send(Method::GET, &route).await?;
        Ok(extract_search_messages(&v))
    }

    pub async fn search_channel_messages(&self, channel: Id, query: &str) -> Result<Vec<Message>> {
        let encoded = encode_query(query);
        let route = format!("/channels/{channel}/messages/search?content={encoded}");
        let v: Value = self.send(Method::GET, &route).await?;
        Ok(extract_search_messages(&v))
    }

    pub async fn create_thread_from_message(
        &self,
        channel: Id,
        message: Id,
        name: &str,
    ) -> Result<Channel> {
        let payload = json!({ "name": name, "auto_archive_duration": 1440 });
        self.send_with(
            Method::POST,
            &format!("/channels/{channel}/messages/{message}/threads"),
            Some(&payload),
            None,
        )
        .await
    }

    pub async fn ack_message(&self, channel: Id, message: Id) -> Result<()> {
        let _: Value = self
            .send_with(
                Method::POST,
                &format!("/channels/{channel}/messages/{message}/ack"),
                Some(&json!({ "token": Value::Null })),
                None,
            )
            .await?;
        Ok(())
    }

    pub async fn ring_dm_call(&self, channel: Id) -> Result<()> {
        let _: Value = self
            .send_with(
                Method::POST,
                &format!("/channels/{channel}/call/ring"),
                Some(&json!({ "recipients": Value::Null })),
                None,
            )
            .await?;
        Ok(())
    }

    pub async fn edit_profile(&self, global_name: &str) -> Result<User> {
        self.send_with(
            Method::PATCH,
            "/users/@me",
            Some(&json!({ "global_name": global_name })),
            None,
        )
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
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(emoji.len() * 3);
    for b in emoji.bytes() {
        if b.is_ascii_alphanumeric() || b == b'_' || b == b'-' {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0F) as usize] as char);
        }
    }
    out
}

pub fn encode_query(input: &str) -> String {
    encode_emoji(input)
}

/// Normalize invite links like `https://discord.gg/rust-lang?event=1` to `rust-lang`.
pub fn normalize_invite_code(input: &str) -> String {
    let trimmed = input.trim();
    let without_query = trimmed.split(['?', '#']).next().unwrap_or(trimmed);
    let trimmed_slash = without_query.trim_end_matches('/');
    trimmed_slash
        .rsplit('/')
        .next()
        .unwrap_or(trimmed_slash)
        .trim()
        .to_string()
}

fn extract_search_messages(value: &Value) -> Vec<Message> {
    let mut out = Vec::new();
    if let Some(groups) = value.get("messages").and_then(|v| v.as_array()) {
        for group in groups {
            if let Some(arr) = group.as_array() {
                if let Some(hit) = arr
                    .iter()
                    .find(|m| m.get("hit").and_then(|h| h.as_bool()).unwrap_or(false))
                    .or_else(|| arr.first())
                {
                    if let Ok(msg) = serde_json::from_value::<Message>(hit.clone()) {
                        out.push(msg);
                    }
                }
            }
        }
    }
    out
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

    #[test]
    fn bucket_key_preserves_major_params_and_collapses_minor_and_emojis() {
        assert_eq!(
            RateLimiter::bucket_key(&Method::GET, "/channels/111/messages?limit=50"),
            "GET /channels/111/messages"
        );
        assert_eq!(
            RateLimiter::bucket_key(&Method::GET, "/channels/222/messages?limit=50"),
            "GET /channels/222/messages"
        );
        assert_eq!(
            RateLimiter::bucket_key(&Method::PATCH, "/channels/111/messages/999"),
            "PATCH /channels/111/messages/:id"
        );
        assert_eq!(
            RateLimiter::bucket_key(&Method::GET, "/guilds/333/members?limit=1000"),
            "GET /guilds/333/members"
        );
        assert_eq!(
            RateLimiter::bucket_key(&Method::POST, "/webhooks/444/secret-token"),
            "POST /webhooks/444/secret-token"
        );
        assert_eq!(
            RateLimiter::bucket_key(
                &Method::PUT,
                "/channels/111/messages/999/reactions/%F0%9F%91%8D/@me"
            ),
            "PUT /channels/111/messages/:id/reactions/:emoji/@me"
        );
        assert_eq!(
            RateLimiter::bucket_key(
                &Method::PUT,
                "/channels/111/messages/888/reactions/custom%3A123/@me"
            ),
            "PUT /channels/111/messages/:id/reactions/:emoji/@me"
        );
    }

    #[test]
    fn prunes_expired_buckets_and_bounds_map_size() {
        let limiter = RateLimiter::default();
        let now = Instant::now();
        {
            let mut state = limiter.state();
            for i in 0..80 {
                RateLimiter::insert_bucket(
                    &mut state.buckets,
                    now,
                    &format!("GET /expired/{i}"),
                    Bucket {
                        remaining: 1,
                        reset_at: now - Duration::from_secs(1),
                    },
                );
            }
            // Expired entries should have been pruned once size passed 64.
            assert!(state.buckets.len() < 64);

            // Live entries are bounded by MAX_RATE_LIMIT_BUCKETS.
            for i in 0..(MAX_RATE_LIMIT_BUCKETS + 25) {
                RateLimiter::insert_bucket(
                    &mut state.buckets,
                    now,
                    &format!("GET /channels/{i}/messages"),
                    Bucket {
                        remaining: 5,
                        reset_at: now + Duration::from_secs(60 + i as u64),
                    },
                );
            }
            assert_eq!(state.buckets.len(), MAX_RATE_LIMIT_BUCKETS);
        }
    }

    #[tokio::test]
    async fn per_route_429_does_not_block_other_routes_while_global_does() {
        let limiter = RateLimiter::default();
        let ch1 = RateLimiter::bucket_key(&Method::POST, "/channels/100/messages");
        let ch2 = RateLimiter::bucket_key(&Method::POST, "/channels/200/messages");

        // Per-route 429 on ch1 should NOT set global_until or block ch2.
        limiter.handle_429(&ch1, Duration::from_secs(5), false);
        assert!(limiter.state().global_until.is_none());

        let ch2_fast = tokio::time::timeout(Duration::from_millis(50), limiter.acquire(&ch2)).await;
        assert!(ch2_fast.is_ok(), "per-route 429 on ch1 must not block ch2");

        let ch1_blocked =
            tokio::time::timeout(Duration::from_millis(30), limiter.acquire(&ch1)).await;
        assert!(ch1_blocked.is_err(), "per-route 429 must block ch1 itself");

        // Global 429 MUST block unrelated routes too.
        limiter.handle_429(&ch1, Duration::from_secs(5), true);
        assert!(limiter.state().global_until.is_some());
        let ch2_blocked =
            tokio::time::timeout(Duration::from_millis(30), limiter.acquire(&ch2)).await;
        assert!(ch2_blocked.is_err(), "global 429 must block ch2");
    }

    #[test]
    fn encodes_emojis_without_loss() {
        assert_eq!(encode_emoji("👍"), "%F0%9F%91%8D");
        assert_eq!(encode_emoji("custom_1-2:999"), "custom_1-2%3A999");
        assert_eq!(encode_emoji("abcXYZ_09-"), "abcXYZ_09-");
    }

    #[test]
    fn ignores_non_finite_and_negative_ratelimit_durations_without_panicking() {
        let limiter = RateLimiter::default();
        let key = "GET /channels/1/messages";

        for bad in ["-1.0", "NaN", "inf", "-inf"] {
            let mut headers = HeaderMap::new();
            headers.insert("x-ratelimit-remaining", HeaderValue::from_static("0"));
            headers.insert("x-ratelimit-reset-after", HeaderValue::from_static(bad));
            limiter.observe(key, &headers);
            assert!(
                !limiter.state().buckets.contains_key(key),
                "invalid reset-after {bad:?} must not insert a bucket"
            );

            headers.insert("x-ratelimit-global", HeaderValue::from_static("true"));
            limiter.observe(key, &headers);
            assert!(
                limiter.state().global_until.is_some(),
                "global header with invalid reset-after {bad:?} must fall back safely"
            );
            limiter.state().global_until = None;
        }

        // Huge finite header is clamped to MAX_RATE_LIMIT_SECS without panicking.
        let mut huge_headers = HeaderMap::new();
        huge_headers.insert("x-ratelimit-remaining", HeaderValue::from_static("0"));
        huge_headers.insert(
            "x-ratelimit-reset-after",
            HeaderValue::from_static("999999"),
        );
        limiter.observe(key, &huge_headers);
        let bucket = limiter.state().buckets.get(key).copied().unwrap();
        assert!(
            bucket.reset_at <= Instant::now() + Duration::from_secs_f64(MAX_RATE_LIMIT_SECS + 1.0)
        );

        // retry_after sanitization for negative, NaN, inf, and huge values.
        for bad in [-5.0_f64, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(
                parse_retry_after_secs(Some(bad), None),
                Duration::from_secs(1)
            );
            assert_eq!(
                parse_retry_after_secs(None, Some(bad)),
                Duration::from_secs(1)
            );
            assert_eq!(
                parse_retry_after_secs(Some(bad), Some(2.5)),
                Duration::from_secs_f64(2.5)
            );
        }
        assert_eq!(
            parse_retry_after_secs(Some(0.0), None),
            Duration::from_secs_f64(0.05)
        );
        assert_eq!(
            parse_retry_after_secs(Some(999999.0), None),
            Duration::from_secs_f64(MAX_RATE_LIMIT_SECS)
        );

        limiter.handle_429(key, Duration::from_secs(100_000), false);
        limiter.handle_429(key, Duration::from_secs(100_000), true);
        assert_eq!(limiter.hits_429.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn normalizes_invite_codes_and_encodes_search_queries() {
        assert_eq!(normalize_invite_code("abc123"), "abc123");
        assert_eq!(normalize_invite_code("https://discord.gg/rust"), "rust");
        assert_eq!(
            normalize_invite_code("https://discord.com/invite/nexus-rs/?utm=1"),
            "nexus-rs"
        );
        assert_eq!(normalize_invite_code("discord.gg/abc/"), "abc");
        assert_eq!(encode_query("hello world"), "hello%20world");
        assert_eq!(
            encode_query("привет"),
            "%D0%BF%D1%80%D0%B8%D0%B2%D0%B5%D1%82"
        );
    }
}
