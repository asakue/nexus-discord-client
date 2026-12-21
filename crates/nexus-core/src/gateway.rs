//! Discord gateway (v10) client: identify, heartbeat, resume and dispatch parsing.

use crate::error::{Error, Result};
use crate::ids::Id;
use crate::models::{self, ConnectionStatus, Event};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::value::RawValue;
use serde_json::{json, Value};
use std::borrow::Cow;
use std::collections::VecDeque;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message as WsMsg;
use tracing::{debug, error, warn};

#[derive(Debug, Clone)]
pub struct GatewayConfig {
    pub token: String,
    pub intents: u64,
    /// Base gateway url; fetched from REST when `None`.
    pub url: Option<String>,
    pub status: String,
}

impl GatewayConfig {
    pub fn new(token: impl Into<String>) -> Self {
        GatewayConfig {
            token: token.into(),
            intents: models::intents::CLIENT,
            url: None,
            status: "online".into(),
        }
    }
}

#[derive(Debug, Clone)]
pub enum GatewayCommand {
    UpdatePresence {
        status: String,
        activity: Option<String>,
    },
    /// Op 4: join, move or leave a voice channel. `guild_id = None` is a DM call.
    UpdateVoiceState {
        guild_id: Option<crate::ids::Id>,
        channel_id: Option<crate::ids::Id>,
        self_mute: bool,
        self_deaf: bool,
    },
    /// Op 8: request guild members chunk over the gateway.
    RequestGuildMembers {
        guild_id: crate::ids::Id,
        query: String,
        limit: u16,
    },
    /// Op 14: subscribe to a guild's lazy member list / presence updates.
    SubscribeGuild {
        guild_id: crate::ids::Id,
        channel_id: crate::ids::Id,
    },
    Reconnect,
    Shutdown,
}

pub struct GatewayHandle {
    pub events: mpsc::UnboundedReceiver<Event>,
    pub commands: mpsc::UnboundedSender<GatewayCommand>,
    task: tokio::task::JoinHandle<()>,
}

impl GatewayHandle {
    /// Ask the gateway task to stop and wait for it.
    pub async fn shutdown(self) {
        let _ = self.commands.send(GatewayCommand::Shutdown);
        let _ = tokio::time::timeout(Duration::from_secs(3), self.task).await;
    }

    pub fn is_finished(&self) -> bool {
        self.task.is_finished()
    }
}

#[derive(Default)]
struct Session {
    session_id: Option<String>,
    seq: Option<u64>,
    resume_url: Option<String>,
}

#[derive(Debug, Clone)]
struct PresenceState {
    status: String,
    activity: Option<String>,
}

impl PresenceState {
    fn apply(&mut self, status: &str, activity: &Option<String>) {
        self.status.clear();
        self.status.push_str(status);
        self.activity = activity.clone();
    }

    fn activities_json(&self) -> Vec<Value> {
        presence_activities(&self.activity)
    }
}

fn presence_activities(activity: &Option<String>) -> Vec<Value> {
    activity
        .as_ref()
        .map(|name| {
            vec![json!({
                "name": name,
                "type": 0,
                "application_id": Value::Null,
            })]
        })
        .unwrap_or_default()
}

#[derive(Deserialize)]
struct GatewayEnvelope<'a> {
    op: u8,
    #[serde(default)]
    s: Option<u64>,
    #[serde(default)]
    t: Option<&'a str>,
    #[serde(borrow, default)]
    d: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct HelloPayload {
    #[serde(default = "default_heartbeat_interval")]
    heartbeat_interval: u64,
}

fn default_heartbeat_interval() -> u64 {
    41_250
}

#[derive(Deserialize)]
struct IdOnly {
    #[serde(default)]
    id: Id,
}

#[derive(Deserialize)]
struct MessageDeletePayload {
    #[serde(default)]
    id: Id,
    #[serde(default)]
    channel_id: Id,
}

#[derive(Debug)]
enum Disposition {
    /// Session is gone, identify from scratch.
    Reconnect(String),
    /// Resume the existing session.
    Resume(String),
    /// Nothing will help, stop trying.
    Fatal(String),
}

/// Spawn the gateway task. Events are delivered on the returned receiver.
pub fn spawn(cfg: GatewayConfig) -> GatewayHandle {
    let (tx, rx) = mpsc::unbounded_channel();
    let (cmdx, cmdrx) = mpsc::unbounded_channel();
    let task = tokio::spawn(async move {
        run(cfg, tx, cmdrx).await;
    });
    GatewayHandle {
        events: rx,
        commands: cmdx,
        task,
    }
}

fn coalesce_push(pending: &mut VecDeque<GatewayCommand>, cmd: GatewayCommand) {
    match &cmd {
        GatewayCommand::Shutdown => {
            pending.clear();
            pending.push_back(cmd);
        }
        GatewayCommand::Reconnect => {
            if !pending
                .iter()
                .any(|existing| matches!(existing, GatewayCommand::Reconnect))
            {
                pending.push_back(cmd);
            }
        }
        GatewayCommand::UpdatePresence { .. } => {
            pending.retain(|existing| !matches!(existing, GatewayCommand::UpdatePresence { .. }));
            pending.push_back(cmd);
        }
        GatewayCommand::UpdateVoiceState { guild_id, .. } => {
            let gid = *guild_id;
            pending.retain(|existing| {
                !matches!(
                    existing,
                    GatewayCommand::UpdateVoiceState { guild_id, .. } if *guild_id == gid
                )
            });
            pending.push_back(cmd);
        }
        GatewayCommand::RequestGuildMembers { guild_id, .. } => {
            let gid = *guild_id;
            pending.retain(|existing| {
                !matches!(
                    existing,
                    GatewayCommand::RequestGuildMembers { guild_id, .. } if *guild_id == gid
                )
            });
            pending.push_back(cmd);
        }
        GatewayCommand::SubscribeGuild { guild_id, .. } => {
            let gid = *guild_id;
            pending.retain(|existing| {
                !matches!(
                    existing,
                    GatewayCommand::SubscribeGuild { guild_id, .. } if *guild_id == gid
                )
            });
            pending.push_back(cmd);
        }
    }
}

fn apply_backoff_outcome(
    outcome: std::result::Result<Disposition, Error>,
    attempt: &mut u32,
    session: &mut Session,
    events: &mpsc::UnboundedSender<Event>,
) -> Option<Duration> {
    match outcome {
        Ok(Disposition::Fatal(reason)) => {
            error!(%reason, "gateway fatal");
            let _ = events.send(Event::Status(ConnectionStatus::Closed(reason)));
            None
        }
        Ok(Disposition::Resume(reason)) => {
            warn!(%reason, "resuming session");
            let _ = events.send(Event::Status(ConnectionStatus::Resuming));
            *attempt = attempt.saturating_add(1);
            if *attempt >= 3 {
                session.session_id = None;
                session.seq = None;
                session.resume_url = None;
            }
            let delay_ms = if *attempt <= 1 {
                500 + rand::random::<u64>() % 1500
            } else {
                let backoff = (250u64 << (*attempt).min(5)).min(30_000);
                backoff + rand::random::<u64>() % 1000
            };
            Some(Duration::from_millis(delay_ms))
        }
        Ok(Disposition::Reconnect(reason)) => {
            warn!(%reason, "reconnecting");
            session.session_id = None;
            session.seq = None;
            session.resume_url = None;
            *attempt = attempt.saturating_add(1);
            let _ = events.send(Event::Status(ConnectionStatus::Reconnecting {
                attempt: *attempt,
                reason,
            }));
            let backoff = (250u64 << (*attempt).min(5)).min(30_000);
            Some(Duration::from_millis(
                backoff + rand::random::<u64>() % 1000,
            ))
        }
        Err(e) => {
            *attempt = attempt.saturating_add(1);
            if *attempt >= 3 {
                session.session_id = None;
                session.seq = None;
                session.resume_url = None;
            }
            let reason = e.to_string();
            warn!(%reason, "gateway session error");
            let _ = events.send(Event::Status(ConnectionStatus::Reconnecting {
                attempt: *attempt,
                reason,
            }));
            let backoff = (250u64 << (*attempt).min(5)).min(30_000);
            Some(Duration::from_millis(backoff))
        }
    }
}

async fn sleep_or_shutdown(
    delay: Duration,
    cmd_rx: &mut mpsc::UnboundedReceiver<GatewayCommand>,
    pending: &mut VecDeque<GatewayCommand>,
    presence: &mut PresenceState,
) -> bool {
    let sleep = tokio::time::sleep(delay);
    tokio::pin!(sleep);
    loop {
        tokio::select! {
            biased;
            cmd = cmd_rx.recv() => {
                match cmd {
                    None | Some(GatewayCommand::Shutdown) => return true,
                    Some(other) => {
                        if let GatewayCommand::UpdatePresence { status, activity } = &other {
                            presence.apply(status, activity);
                        }
                        coalesce_push(pending, other);
                    }
                }
            }
            _ = &mut sleep => return false,
        }
    }
}

async fn run(
    cfg: GatewayConfig,
    events: mpsc::UnboundedSender<Event>,
    mut cmd_rx: mpsc::UnboundedReceiver<GatewayCommand>,
) {
    let mut session = Session::default();
    let mut attempt: u32 = 0;
    let mut presence = PresenceState {
        status: cfg.status.clone(),
        activity: None,
    };
    // Commands that arrived while no socket was up. They are replayed as soon as
    // the next session is identified, so a mute or a join is never lost to a
    // reconnect.
    let mut pending: VecDeque<GatewayCommand> = VecDeque::new();

    loop {
        let _ = events.send(Event::Status(if attempt == 0 {
            ConnectionStatus::Connecting
        } else {
            ConnectionStatus::Reconnecting {
                attempt,
                reason: "backoff".into(),
            }
        }));

        // Everything queued during the backoff is handled before the socket is
        // opened, so a shutdown does not wait for a connect timeout.
        while let Ok(command) = cmd_rx.try_recv() {
            if matches!(command, GatewayCommand::Shutdown) {
                let _ = events.send(Event::Status(ConnectionStatus::Closed("shutdown".into())));
                return;
            }
            if let GatewayCommand::UpdatePresence { status, activity } = &command {
                presence.apply(status, activity);
            }
            coalesce_push(&mut pending, command);
        }

        let outcome = run_session(
            &cfg,
            &events,
            &mut cmd_rx,
            &mut pending,
            &mut session,
            &mut presence,
            &mut attempt,
        )
        .await;

        let Some(delay) = apply_backoff_outcome(outcome, &mut attempt, &mut session, &events)
        else {
            return;
        };

        if sleep_or_shutdown(delay, &mut cmd_rx, &mut pending, &mut presence).await {
            let _ = events.send(Event::Status(ConnectionStatus::Closed("shutdown".into())));
            return;
        }
    }
}

/// Take a command that was queued while the socket was down before waiting for
/// a fresh one. Dropping or cancelling the returned future loses nothing,
/// because a queued command is popped synchronously and `recv` itself is
/// cancel-safe.
async fn next_command(
    pending: &mut VecDeque<GatewayCommand>,
    cmd_rx: &mut mpsc::UnboundedReceiver<GatewayCommand>,
) -> Option<GatewayCommand> {
    match pending.pop_front() {
        Some(command) => Some(command),
        None => cmd_rx.recv().await,
    }
}

async fn run_session(
    cfg: &GatewayConfig,
    events: &mpsc::UnboundedSender<Event>,
    cmd_rx: &mut mpsc::UnboundedReceiver<GatewayCommand>,
    pending: &mut VecDeque<GatewayCommand>,
    session: &mut Session,
    presence: &mut PresenceState,
    attempt: &mut u32,
) -> Result<Disposition> {
    let base = match (&session.resume_url, &cfg.url) {
        (Some(url), _) if session.session_id.is_some() => url.clone(),
        (_, Some(url)) => url.clone(),
        _ => return Err(Error::Other("gateway url is not known".into())),
    };
    let url = format!("{base}/?v=10&encoding=json");
    debug!(%url, "opening gateway socket");

    let connect_fut = tokio::time::timeout(
        Duration::from_secs(15),
        tokio_tungstenite::connect_async(&url),
    );
    tokio::pin!(connect_fut);
    let ws = loop {
        tokio::select! {
            biased;
            cmd = cmd_rx.recv() => {
                match cmd {
                    None | Some(GatewayCommand::Shutdown) => {
                        return Ok(Disposition::Fatal("shutdown".into()));
                    }
                    Some(other) => {
                        if let GatewayCommand::UpdatePresence { status, activity } = &other {
                            presence.apply(status, activity);
                        }
                        coalesce_push(pending, other);
                    }
                }
            }
            res = &mut connect_fut => {
                let (ws, _resp) = res
                    .map_err(|_| Error::Timeout("gateway connect"))?
                    .map_err(|e| Error::Ws(e.to_string()))?;
                break ws;
            }
        }
    };
    let (mut write, mut read) = ws.split();

    // --- wait for Hello -------------------------------------------------
    let heartbeat_interval = {
        let mut interval = None;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        let deadline_sleep = tokio::time::sleep_until(deadline);
        tokio::pin!(deadline_sleep);
        while interval.is_none() {
            tokio::select! {
                biased;
                cmd = cmd_rx.recv() => {
                    match cmd {
                        None | Some(GatewayCommand::Shutdown) => {
                            let _ = write.send(WsMsg::Close(None)).await;
                            return Ok(Disposition::Fatal("shutdown".into()));
                        }
                        Some(other) => {
                            if let GatewayCommand::UpdatePresence { status, activity } = &other {
                                presence.apply(status, activity);
                            }
                            coalesce_push(pending, other);
                        }
                    }
                }
                _ = &mut deadline_sleep => {
                    return Err(Error::Timeout("gateway hello"));
                }
                next = read.next() => {
                    let Some(frame) = next else {
                        return Err(Error::GatewayClosed("socket closed before hello".into()));
                    };
                    let frame = frame.map_err(|e| Error::Ws(e.to_string()))?;
                    let Some(text) = frame_str(&frame) else {
                        continue;
                    };
                    let env: GatewayEnvelope<'_> = serde_json::from_str(&text)?;
                    match env.op {
                        10 => {
                            let hello = env
                                .d
                                .and_then(|raw| serde_json::from_str::<HelloPayload>(raw.get()).ok())
                                .map(|h| h.heartbeat_interval)
                                .unwrap_or(41_250);
                            interval = Some(hello);
                        }
                        7 => return Ok(Disposition::Reconnect("server asked to reconnect".into())),
                        9 => return Ok(Disposition::Reconnect("invalid session".into())),
                        _ => {}
                    }
                }
            }
        }
        interval.unwrap()
    };

    // --- identify or resume ---------------------------------------------
    let can_resume = session.session_id.is_some() && session.seq.is_some();
    if can_resume {
        let _ = events.send(Event::Status(ConnectionStatus::Resuming));
        let payload = json!({
            "op": 6,
            "d": {
                "token": cfg.token,
                "session_id": session.session_id,
                "seq": session.seq,
            }
        });
        if let Err(e) = write.send(WsMsg::Text(payload.to_string())).await {
            return Ok(Disposition::Resume(format!("resume send failed: {e}")));
        }
    } else {
        let _ = events.send(Event::Status(ConnectionStatus::Identifying));
        let payload = json!({
            "op": 2,
            "d": {
                "token": cfg.token,
                "intents": cfg.intents,
                "capabilities": 30717,
                "properties": {
                    "os": "Windows",
                    "browser": "Chrome",
                    "device": "",
                    "system_locale": "en-US",
                    "browser_user_agent": "Mozilla/5.0 (Windows NT 10.0; Win64; x64) \
                                           AppleWebKit/537.36 (KHTML, like Gecko) \
                                           discord/1.0.9180 Chrome/128.0.6613.186 \
                                           Electron/32.2.7 Safari/537.36",
                    "browser_version": "32.2.7",
                    "os_version": "10",
                    "release_channel": "stable",
                    "client_version": "1.0.9180",
                    "client_build_number": 335_520
                },
                "presence": {
                    "status": presence.status,
                    "since": 0,
                    "activities": presence.activities_json(),
                    "afk": false
                },
                "compress": false,
            }
        });
        if let Err(e) = write.send(WsMsg::Text(payload.to_string())).await {
            return Ok(Disposition::Resume(format!("identify send failed: {e}")));
        }
    }

    // --- schedule jittered first heartbeat without blocking select! ---
    let jitter = (rand::random::<f64>() * heartbeat_interval as f64) as u64;
    let first_hb = tokio::time::Instant::now() + Duration::from_millis(jitter.max(50));
    let mut ticker = tokio::time::interval_at(first_hb, Duration::from_millis(heartbeat_interval));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut awaiting_ack = false;

    loop {
        tokio::select! {
            biased;

            cmd = next_command(pending, cmd_rx) => {
                match cmd {
                    None | Some(GatewayCommand::Shutdown) => {
                        let _ = write.send(WsMsg::Close(None)).await;
                        return Ok(Disposition::Fatal("shutdown".into()));
                    }
                    Some(GatewayCommand::Reconnect) => {
                        return Ok(Disposition::Reconnect("manual reconnect".into()));
                    }
                    Some(cmd @ GatewayCommand::UpdateVoiceState { .. }) => {
                        let GatewayCommand::UpdateVoiceState { guild_id, channel_id, self_mute, self_deaf } = &cmd else {
                            unreachable!();
                        };
                        let payload = build_voice_state_payload(*guild_id, *channel_id, *self_mute, *self_deaf);
                        if let Err(e) = write.send(WsMsg::Text(payload.to_string())).await {
                            pending.push_front(cmd);
                            return Ok(Disposition::Resume(format!("voice state send failed: {e}")));
                        }
                    }
                    Some(cmd @ GatewayCommand::RequestGuildMembers { .. }) => {
                        let GatewayCommand::RequestGuildMembers { guild_id, query, limit } = &cmd else {
                            unreachable!();
                        };
                        let payload = build_request_members_payload(*guild_id, query, *limit);
                        if let Err(e) = write.send(WsMsg::Text(payload.to_string())).await {
                            pending.push_front(cmd);
                            return Ok(Disposition::Resume(format!("request members send failed: {e}")));
                        }
                    }
                    Some(cmd @ GatewayCommand::SubscribeGuild { .. }) => {
                        let GatewayCommand::SubscribeGuild { guild_id, channel_id } = &cmd else {
                            unreachable!();
                        };
                        let payload = build_subscribe_guild_payload(*guild_id, *channel_id);
                        if let Err(e) = write.send(WsMsg::Text(payload.to_string())).await {
                            pending.push_front(cmd);
                            return Ok(Disposition::Resume(format!("subscribe guild send failed: {e}")));
                        }
                    }
                    Some(cmd @ GatewayCommand::UpdatePresence { .. }) => {
                        let GatewayCommand::UpdatePresence { status, activity } = &cmd else {
                            unreachable!();
                        };
                        presence.apply(status, activity);
                        let activities = presence.activities_json();
                        let payload = json!({
                            "op": 3,
                            "d": {
                                "status": presence.status,
                                "since": 0,
                                "activities": activities,
                                "afk": false
                            }
                        });
                        if let Err(e) = write.send(WsMsg::Text(payload.to_string())).await {
                            pending.push_front(cmd);
                            return Ok(Disposition::Resume(format!("presence send failed: {e}")));
                        }
                    }
                }
            }

            _ = ticker.tick() => {
                if awaiting_ack {
                    return Ok(Disposition::Resume("heartbeat was not acknowledged".into()));
                }
                let payload = json!({ "op": 1, "d": session.seq });
                if let Err(e) = write.send(WsMsg::Text(payload.to_string())).await {
                    return Ok(Disposition::Resume(format!("heartbeat send failed: {e}")));
                }
                awaiting_ack = true;
            }

            frame = read.next() => {
                let Some(frame) = frame else {
                    return Ok(Disposition::Resume("socket closed".into()));
                };
                let frame = match frame {
                    Ok(f) => f,
                    Err(e) => return Ok(Disposition::Resume(e.to_string())),
                };
                let Some(text) = frame_str(&frame) else {
                    if let WsMsg::Close(close) = frame {
                        let code = close.as_ref().map(|c| u16::from(c.code));
                        let reason = close
                            .as_ref()
                            .map(|c| c.reason.to_string())
                            .unwrap_or_default();
                        return Ok(classify_close_code(code, &reason));
                    }
                    continue;
                };
                let env: GatewayEnvelope<'_> = match serde_json::from_str(&text) {
                    Ok(v) => v,
                    Err(e) => {
                        warn!(%e, "malformed gateway payload");
                        continue;
                    }
                };
                if let Some(seq) = env.s {
                    session.seq = Some(seq);
                }
                match env.op {
                    0 => {
                        let name = env.t.unwrap_or("");
                        if name == "READY" {
                            if let Some(raw_d) = env.d {
                                match serde_json::from_str::<models::ReadyData>(raw_d.get()) {
                                    Ok(ready) => {
                                        session.session_id = Some(ready.session_id.clone());
                                        session.resume_url = ready.resume_gateway_url.clone();
                                        *attempt = 0;
                                        let _ = events.send(Event::Status(ConnectionStatus::Ready));
                                        let _ = events.send(Event::Ready(ready));
                                        continue;
                                    }
                                    Err(e) => {
                                        warn!(event = name, %e, "failed to parse READY payload");
                                        continue;
                                    }
                                }
                            }
                        }
                        if name == "RESUMED" {
                            *attempt = 0;
                            let _ = events.send(Event::Status(ConnectionStatus::Ready));
                            let data = env
                                .d
                                .and_then(|raw| serde_json::from_str::<Value>(raw.get()).ok())
                                .unwrap_or(Value::Null);
                            let _ = events.send(Event::Raw {
                                name: name.to_string(),
                                data,
                            });
                            continue;
                        }
                        if let Some(ev) = translate(name, env.d) {
                            let _ = events.send(ev);
                        }
                    }
                    1 => {
                        // Server-requested heartbeat.
                        let payload = json!({ "op": 1, "d": session.seq });
                        if let Err(e) = write.send(WsMsg::Text(payload.to_string())).await {
                            return Ok(Disposition::Resume(format!("heartbeat reply failed: {e}")));
                        }
                    }
                    7 => return Ok(Disposition::Reconnect("server requested reconnect".into())),
                    9 => {
                        let resumable = env
                            .d
                            .and_then(|raw| serde_json::from_str::<bool>(raw.get()).ok())
                            .unwrap_or(false);
                        return Ok(if resumable {
                            Disposition::Resume("invalid session, resumable".into())
                        } else {
                            session.session_id = None;
                            Disposition::Reconnect("invalid session".into())
                        });
                    }
                    11 => awaiting_ack = false,
                    op => debug!(op, "unhandled gateway op"),
                }
            }
        }
    }
}

fn classify_close_code(code: Option<u16>, reason: &str) -> Disposition {
    let detail = if reason.is_empty() {
        format!("close code {code:?}")
    } else {
        format!("close code {code:?}: {reason}")
    };
    match code {
        Some(4004 | 4010 | 4011 | 4012 | 4013 | 4014) => Disposition::Fatal(detail),
        Some(4007 | 4009) => Disposition::Reconnect(detail),
        _ => Disposition::Resume(detail),
    }
}

fn frame_str(frame: &WsMsg) -> Option<Cow<'_, str>> {
    match frame {
        WsMsg::Text(t) => Some(Cow::Borrowed(t.as_str())),
        WsMsg::Binary(b) => Some(String::from_utf8_lossy(b)),
        _ => None,
    }
}

fn build_voice_state_payload(
    guild_id: Option<Id>,
    channel_id: Option<Id>,
    self_mute: bool,
    self_deaf: bool,
) -> Value {
    json!({
        "op": 4,
        "d": {
            "guild_id": guild_id.map(|g| g.to_string()),
            "channel_id": channel_id.map(|c| c.to_string()),
            "self_mute": self_mute,
            "self_deaf": self_deaf,
            "self_video": false,
        }
    })
}

fn build_request_members_payload(guild_id: Id, query: &str, limit: u16) -> Value {
    json!({
        "op": 8,
        "d": {
            "guild_id": guild_id.to_string(),
            "query": query,
            "limit": limit.clamp(1, 100),
            "presences": true,
        }
    })
}

fn build_subscribe_guild_payload(guild_id: Id, channel_id: Id) -> Value {
    json!({
        "op": 14,
        "d": {
            "guild_id": guild_id.to_string(),
            "channels": {
                channel_id.to_string(): [[0, 99]]
            }
        }
    })
}

#[derive(Deserialize)]
struct GuildRoleEventPayload {
    guild_id: Id,
    role: models::Role,
}

#[derive(Deserialize)]
struct GuildRoleDeletePayload {
    guild_id: Id,
    role_id: Id,
}

#[derive(Deserialize)]
struct ThreadDeletePayload {
    id: Id,
    #[serde(default)]
    guild_id: Option<Id>,
    #[serde(default)]
    parent_id: Option<Id>,
}

#[derive(Deserialize)]
struct GuildMembersChunkPayload {
    guild_id: Id,
    #[serde(default)]
    members: Vec<models::GuildMember>,
    #[serde(default)]
    presences: Vec<models::PresenceUpdate>,
}

fn parse_member_list_update(raw: &str) -> Option<models::GuildMembersChunk> {
    let val: Value = serde_json::from_str(raw).ok()?;
    let guild_id: Id = serde_json::from_value(val.get("guild_id")?.clone()).ok()?;
    let ops = val.get("ops")?.as_array()?;
    let mut members = Vec::new();
    let mut presences = Vec::new();

    for op in ops {
        if let Some(items) = op.get("items").and_then(|v| v.as_array()) {
            for item in items {
                if let Some(member_val) = item.get("member") {
                    if let Ok(member) =
                        serde_json::from_value::<models::GuildMember>(member_val.clone())
                    {
                        members.push(member);
                    }
                    if let Some(presence_val) = member_val.get("presence") {
                        if let Ok(presence) =
                            serde_json::from_value::<models::PresenceUpdate>(presence_val.clone())
                        {
                            presences.push(presence);
                        }
                    }
                }
            }
        }
        if let Some(item) = op.get("item") {
            if let Some(member_val) = item.get("member") {
                if let Ok(member) =
                    serde_json::from_value::<models::GuildMember>(member_val.clone())
                {
                    members.push(member);
                }
                if let Some(presence_val) = member_val.get("presence") {
                    if let Ok(presence) =
                        serde_json::from_value::<models::PresenceUpdate>(presence_val.clone())
                    {
                        presences.push(presence);
                    }
                }
            }
        }
    }

    if members.is_empty() && presences.is_empty() {
        return None;
    }
    Some(models::GuildMembersChunk {
        guild_id,
        members,
        presences,
    })
}

fn translate(name: &str, raw_d: Option<&RawValue>) -> Option<Event> {
    let raw = raw_d.map(RawValue::get).unwrap_or("null");

    macro_rules! de {
        ($ty:ty) => {
            match serde_json::from_str::<$ty>(raw) {
                Ok(v) => v,
                Err(e) => {
                    warn!(event = name, %e, "failed to parse gateway payload");
                    return None;
                }
            }
        };
    }

    Some(match name {
        "GUILD_CREATE" => Event::GuildCreate(de!(models::Guild)),
        "GUILD_DELETE" => Event::GuildDelete(de!(IdOnly).id),
        "GUILD_MEMBERS_CHUNK" => {
            let chunk = de!(GuildMembersChunkPayload);
            Event::GuildMembersChunk(models::GuildMembersChunk {
                guild_id: chunk.guild_id,
                members: chunk.members,
                presences: chunk.presences,
            })
        }
        "GUILD_MEMBER_LIST_UPDATE" => {
            let chunk = parse_member_list_update(raw)?;
            Event::GuildMembersChunk(chunk)
        }
        "GUILD_ROLE_CREATE" => {
            let p = de!(GuildRoleEventPayload);
            Event::GuildRoleCreate {
                guild_id: p.guild_id,
                role: p.role,
            }
        }
        "GUILD_ROLE_UPDATE" => {
            let p = de!(GuildRoleEventPayload);
            Event::GuildRoleUpdate {
                guild_id: p.guild_id,
                role: p.role,
            }
        }
        "GUILD_ROLE_DELETE" => {
            let p = de!(GuildRoleDeletePayload);
            Event::GuildRoleDelete {
                guild_id: p.guild_id,
                role_id: p.role_id,
            }
        }
        "CHANNEL_CREATE" => Event::ChannelCreate(de!(models::Channel)),
        "CHANNEL_UPDATE" => Event::ChannelUpdate(de!(models::Channel)),
        "CHANNEL_DELETE" => Event::ChannelDelete(de!(IdOnly).id),
        "THREAD_CREATE" => Event::ThreadCreate(de!(models::Channel)),
        "THREAD_UPDATE" => Event::ThreadUpdate(de!(models::Channel)),
        "THREAD_DELETE" => {
            let p = de!(ThreadDeletePayload);
            Event::ThreadDelete {
                id: p.id,
                guild_id: p.guild_id,
                parent_id: p.parent_id,
            }
        }
        "RELATIONSHIP_ADD" => Event::RelationshipAdd(de!(models::Relationship)),
        "RELATIONSHIP_REMOVE" => Event::RelationshipRemove { id: de!(IdOnly).id },
        "MESSAGE_CREATE" => Event::MessageCreate(de!(models::Message)),
        "MESSAGE_UPDATE" => Event::MessageUpdate(de!(models::PartialMessage)),
        "MESSAGE_DELETE" => {
            let p = de!(MessageDeletePayload);
            Event::MessageDelete {
                id: p.id,
                channel_id: p.channel_id,
            }
        }
        "MESSAGE_REACTION_ADD" => Event::MessageReactionAdd(de!(models::ReactionEvent)),
        "MESSAGE_REACTION_REMOVE" => Event::MessageReactionRemove(de!(models::ReactionEvent)),
        "PRESENCE_UPDATE" => Event::PresenceUpdate(de!(models::PresenceUpdate)),
        "TYPING_START" => Event::TypingStart(de!(models::TypingStart)),
        "VOICE_STATE_UPDATE" => Event::VoiceStateUpdate(de!(models::VoiceState)),
        "VOICE_SERVER_UPDATE" => Event::VoiceServerUpdate(de!(models::VoiceServerUpdate)),
        _ => Event::Raw {
            name: name.to_string(),
            data: serde_json::from_str::<Value>(raw).unwrap_or(Value::Null),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn presence(status: &str) -> GatewayCommand {
        GatewayCommand::UpdatePresence {
            status: status.into(),
            activity: None,
        }
    }

    fn label(command: &GatewayCommand) -> &'static str {
        match command {
            GatewayCommand::UpdatePresence { .. } => "presence",
            GatewayCommand::UpdateVoiceState { .. } => "voice",
            GatewayCommand::RequestGuildMembers { .. } => "members",
            GatewayCommand::SubscribeGuild { .. } => "subscribe",
            GatewayCommand::Reconnect => "reconnect",
            GatewayCommand::Shutdown => "shutdown",
        }
    }

    #[tokio::test]
    async fn queued_commands_survive_a_reconnect() {
        // A command that arrived during the backoff must be handed to the next
        // session instead of being drained and dropped.
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut pending = VecDeque::new();
        pending.push_back(presence("idle"));
        tx.send(presence("dnd")).unwrap();

        let first = next_command(&mut pending, &mut rx).await.unwrap();
        let second = next_command(&mut pending, &mut rx).await.unwrap();

        assert_eq!(label(&first), "presence");
        match first {
            GatewayCommand::UpdatePresence { status, .. } => assert_eq!(status, "idle"),
            _ => unreachable!(),
        }
        match second {
            GatewayCommand::UpdatePresence { status, .. } => assert_eq!(status, "dnd"),
            _ => unreachable!(),
        }
        assert!(pending.is_empty(), "the backlog must be consumed in order");
    }

    #[tokio::test]
    async fn a_queued_command_wins_over_the_channel() {
        // The backlog is a strict priority queue: a mute that happened while the
        // socket was down must be replayed before anything that arrives later.
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut pending = VecDeque::new();
        pending.push_back(GatewayCommand::Reconnect);
        tx.send(presence("dnd")).unwrap();

        let first = next_command(&mut pending, &mut rx).await.unwrap();
        assert_eq!(label(&first), "reconnect");
        assert!(pending.is_empty());

        // The channel keeps its own command for the next turn.
        let second = next_command(&mut pending, &mut rx).await.unwrap();
        assert_eq!(label(&second), "presence");
    }

    #[tokio::test]
    async fn an_empty_backlog_waits_for_the_channel() {
        let (_tx, mut rx) = mpsc::unbounded_channel::<GatewayCommand>();
        let mut pending = VecDeque::new();
        let waited = tokio::time::timeout(
            Duration::from_millis(5),
            next_command(&mut pending, &mut rx),
        )
        .await;
        assert!(waited.is_err(), "nothing queued means nothing returns yet");
    }

    #[test]
    fn classifies_gateway_close_codes() {
        assert!(matches!(
            classify_close_code(Some(4004), "bad token"),
            Disposition::Fatal(_)
        ));
        assert!(matches!(
            classify_close_code(Some(4014), "disallowed intent"),
            Disposition::Fatal(_)
        ));
        assert!(matches!(
            classify_close_code(Some(4007), "invalid seq"),
            Disposition::Reconnect(_)
        ));
        assert!(matches!(
            classify_close_code(Some(4009), "timed out"),
            Disposition::Reconnect(_)
        ));
        assert!(matches!(
            classify_close_code(Some(1001), "going away"),
            Disposition::Resume(_)
        ));
        assert!(matches!(
            classify_close_code(None, ""),
            Disposition::Resume(_)
        ));
    }

    #[test]
    fn translates_raw_value_envelopes_without_value_tree() {
        let envelope_json = r#"{"op":0,"s":17,"t":"MESSAGE_UPDATE","d":{"id":"10","channel_id":"20","embeds":[{"title":"link preview"}]}}"#;
        let env: GatewayEnvelope<'_> = serde_json::from_str(envelope_json).unwrap();
        assert_eq!(env.op, 0);
        assert_eq!(env.s, Some(17));
        assert_eq!(env.t, Some("MESSAGE_UPDATE"));
        match translate("MESSAGE_UPDATE", env.d) {
            Some(Event::MessageUpdate(u)) => {
                assert_eq!(u.id, Id(10));
                assert_eq!(u.channel_id, Id(20));
                assert!(u.content.is_none());
                assert_eq!(u.embeds.unwrap().len(), 1);
            }
            other => panic!("unexpected: {other:?}"),
        }

        let presence_raw =
            RawValue::from_string(r#"{"user":{"id":"42"},"guild_id":"99","status":"dnd"}"#.into())
                .unwrap();
        match translate("PRESENCE_UPDATE", Some(&presence_raw)) {
            Some(Event::PresenceUpdate(p)) => {
                assert_eq!(p.user.id, Id(42));
                assert_eq!(p.status, "dnd");
            }
            other => panic!("unexpected: {other:?}"),
        }

        let guild_del = RawValue::from_string(r#"{"id":"555"}"#.into()).unwrap();
        assert!(matches!(
            translate("GUILD_DELETE", Some(&guild_del)),
            Some(Event::GuildDelete(Id(555)))
        ));

        let msg_del = RawValue::from_string(r#"{"id":"11","channel_id":"22"}"#.into()).unwrap();
        assert!(matches!(
            translate("MESSAGE_DELETE", Some(&msg_del)),
            Some(Event::MessageDelete {
                id: Id(11),
                channel_id: Id(22)
            })
        ));

        let custom = RawValue::from_string(r#"{"foo":"bar"}"#.into()).unwrap();
        match translate("UNKNOWN_EVENT", Some(&custom)) {
            Some(Event::Raw { name, data }) => {
                assert_eq!(name, "UNKNOWN_EVENT");
                assert_eq!(data["foo"], "bar");
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn coalesces_queued_commands_cleanly() {
        let mut pending = VecDeque::new();
        coalesce_push(
            &mut pending,
            GatewayCommand::UpdatePresence {
                status: "idle".into(),
                activity: None,
            },
        );
        coalesce_push(
            &mut pending,
            GatewayCommand::UpdateVoiceState {
                guild_id: Some(Id(1)),
                channel_id: Some(Id(10)),
                self_mute: false,
                self_deaf: false,
            },
        );
        coalesce_push(
            &mut pending,
            GatewayCommand::UpdateVoiceState {
                guild_id: Some(Id(2)),
                channel_id: Some(Id(20)),
                self_mute: false,
                self_deaf: false,
            },
        );
        coalesce_push(
            &mut pending,
            GatewayCommand::UpdatePresence {
                status: "dnd".into(),
                activity: Some("Rust".into()),
            },
        );
        coalesce_push(
            &mut pending,
            GatewayCommand::UpdateVoiceState {
                guild_id: Some(Id(1)),
                channel_id: Some(Id(10)),
                self_mute: true,
                self_deaf: false,
            },
        );
        coalesce_push(
            &mut pending,
            GatewayCommand::SubscribeGuild {
                guild_id: Id(1),
                channel_id: Id(10),
            },
        );
        coalesce_push(
            &mut pending,
            GatewayCommand::SubscribeGuild {
                guild_id: Id(1),
                channel_id: Id(11),
            },
        );
        coalesce_push(&mut pending, GatewayCommand::Reconnect);
        coalesce_push(&mut pending, GatewayCommand::Reconnect);

        assert_eq!(pending.len(), 5);
        assert!(matches!(
            &pending[0],
            GatewayCommand::UpdateVoiceState {
                guild_id: Some(Id(2)),
                ..
            }
        ));
        assert!(matches!(
            &pending[1],
            GatewayCommand::UpdatePresence { status, activity: Some(act) }
                if status == "dnd" && act == "Rust"
        ));
        assert!(matches!(
            &pending[2],
            GatewayCommand::UpdateVoiceState {
                guild_id: Some(Id(1)),
                self_mute: true,
                ..
            }
        ));
        assert!(matches!(
            &pending[3],
            GatewayCommand::SubscribeGuild {
                guild_id: Id(1),
                channel_id: Id(11),
            }
        ));
        assert!(matches!(&pending[4], GatewayCommand::Reconnect));
    }

    #[test]
    fn translates_lazy_member_list_and_dm_voice_payloads() {
        let dm_voice = build_voice_state_payload(None, Some(Id(555)), false, true);
        assert_eq!(dm_voice["op"], 4);
        assert!(dm_voice["d"]["guild_id"].is_null());
        assert_eq!(dm_voice["d"]["channel_id"], "555");

        let sub = build_subscribe_guild_payload(Id(10), Id(20));
        assert_eq!(sub["op"], 14);
        assert_eq!(sub["d"]["guild_id"], "10");
        assert_eq!(sub["d"]["channels"]["20"][0][1], 99);

        let list_raw = RawValue::from_string(
            r#"{
                "guild_id": "10",
                "ops": [{
                    "op": "SYNC",
                    "items": [
                        {"group": {"id": "online", "count": 1}},
                        {"member": {
                            "user": {"id": "42", "username": "alice"},
                            "roles": ["7"],
                            "presence": {"user": {"id": "42"}, "status": "idle"}
                        }}
                    ]
                }]
            }"#
            .into(),
        )
        .unwrap();
        match translate("GUILD_MEMBER_LIST_UPDATE", Some(&list_raw)) {
            Some(Event::GuildMembersChunk(chunk)) => {
                assert_eq!(chunk.guild_id, Id(10));
                assert_eq!(chunk.members.len(), 1);
                assert_eq!(chunk.members[0].user.as_ref().unwrap().username, "alice");
                assert_eq!(chunk.presences.len(), 1);
                assert_eq!(chunk.presences[0].status, "idle");
            }
            other => panic!("expected GuildMembersChunk, got {other:?}"),
        }

        let chunk_raw = RawValue::from_string(
            r#"{"guild_id":"10","members":[{"user":{"id":"99","username":"bob"}}],"presences":[]}"#
                .into(),
        )
        .unwrap();
        match translate("GUILD_MEMBERS_CHUNK", Some(&chunk_raw)) {
            Some(Event::GuildMembersChunk(chunk)) => {
                assert_eq!(chunk.members.len(), 1);
                assert_eq!(chunk.members[0].user.as_ref().unwrap().id, Id(99));
            }
            other => panic!("expected GuildMembersChunk, got {other:?}"),
        }
    }

    #[test]
    fn resume_disposition_retains_attempt_and_prevents_storm() {
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut attempt = 0;
        let mut session = Session {
            session_id: Some("sess-1".into()),
            seq: Some(42),
            resume_url: Some("wss://resume.example".into()),
        };

        // First resume preserves session_id/seq and increments attempt to 1.
        let d1 = apply_backoff_outcome(
            Ok(Disposition::Resume("heartbeat missed".into())),
            &mut attempt,
            &mut session,
            &tx,
        )
        .unwrap();
        assert_eq!(attempt, 1);
        assert_eq!(session.session_id.as_deref(), Some("sess-1"));
        assert_eq!(session.seq, Some(42));
        assert!(d1 >= Duration::from_millis(500));

        // Second consecutive resume without Ready/Resumed increments attempt to 2.
        let _d2 = apply_backoff_outcome(
            Ok(Disposition::Resume("closed immediately".into())),
            &mut attempt,
            &mut session,
            &tx,
        )
        .unwrap();
        assert_eq!(attempt, 2);
        assert_eq!(session.session_id.as_deref(), Some("sess-1"));

        // Third consecutive resume without Ready/Resumed clears stale session and grows backoff.
        let d3 = apply_backoff_outcome(
            Ok(Disposition::Resume("closed immediately".into())),
            &mut attempt,
            &mut session,
            &tx,
        )
        .unwrap();
        assert_eq!(attempt, 3);
        assert!(session.session_id.is_none());
        assert!(session.seq.is_none());
        assert!(d3 >= Duration::from_millis(250 << 3));
    }

    #[tokio::test]
    async fn shutdown_during_backoff_exits_immediately() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut pending = VecDeque::new();
        let mut presence = PresenceState {
            status: "online".into(),
            activity: None,
        };

        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            let _ = tx.send(GatewayCommand::Shutdown);
        });

        let started = tokio::time::Instant::now();
        let shutdown = sleep_or_shutdown(
            Duration::from_secs(10),
            &mut rx,
            &mut pending,
            &mut presence,
        )
        .await;
        assert!(shutdown);
        assert!(started.elapsed() < Duration::from_millis(500));
    }

    #[tokio::test]
    async fn presence_persists_across_reconnect_and_heartbeat_miss_resumes() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            // Connection 1: Hello -> Identify -> Ready -> UpdatePresence -> wait for heartbeat miss -> drop
            let (stream1, _) = listener.accept().await.unwrap();
            let mut ws1 = tokio_tungstenite::accept_async(stream1).await.unwrap();
            ws1.send(WsMsg::Text(
                json!({"op": 10, "d": {"heartbeat_interval": 80}}).to_string(),
            ))
            .await
            .unwrap();

            let identify_raw = ws1.next().await.unwrap().unwrap();
            let identify: Value = serde_json::from_str(identify_raw.to_text().unwrap()).unwrap();
            assert_eq!(identify["op"], 2);
            assert_eq!(identify["d"]["presence"]["status"], "online");

            ws1.send(WsMsg::Text(
                json!({
                    "op": 0,
                    "s": 42,
                    "t": "READY",
                    "d": {
                        "session_id": "sess-xyz",
                        "user": {"id": "1", "username": "tester"},
                        "guilds": []
                    }
                })
                .to_string(),
            ))
            .await
            .unwrap();

            // Expect UpdatePresence (op 3)
            let mut got_presence = false;
            while let Some(Ok(msg)) = ws1.next().await {
                if let WsMsg::Text(t) = msg {
                    let v: Value = serde_json::from_str(&t).unwrap();
                    if v["op"] == 3 {
                        assert_eq!(v["d"]["status"], "dnd");
                        assert_eq!(v["d"]["activities"][0]["name"], "Coding");
                        got_presence = true;
                        break;
                    }
                }
            }
            assert!(got_presence, "expected op 3 presence update");
            // Intentionally ignore op 1 heartbeats so client hits awaiting_ack miss and returns Disposition::Resume.
            // Keep ws1 alive until client closes/moves on.
            let _ws1_hold = ws1;

            // Connection 2: should send op 6 Resume (preserving session_id/seq after heartbeat miss),
            // then we send op 7 Reconnect so connection 3 sends Identify with persisted presence!
            let (stream2, _) = listener.accept().await.unwrap();
            let mut ws2 = tokio_tungstenite::accept_async(stream2).await.unwrap();
            ws2.send(WsMsg::Text(
                json!({"op": 10, "d": {"heartbeat_interval": 5000}}).to_string(),
            ))
            .await
            .unwrap();
            let resume_raw = ws2.next().await.unwrap().unwrap();
            let resume: Value = serde_json::from_str(resume_raw.to_text().unwrap()).unwrap();
            assert_eq!(resume["op"], 6, "heartbeat miss must trigger Resume");
            assert_eq!(resume["d"]["session_id"], "sess-xyz");
            assert_eq!(resume["d"]["seq"], 42);

            // Force full reconnect to verify Identify carries updated presence.
            ws2.send(WsMsg::Text(json!({"op": 7, "d": null}).to_string()))
                .await
                .unwrap();

            // Connection 3: Identify must carry "dnd" + "Coding" instead of reverting to "online"!
            let (stream3, _) = listener.accept().await.unwrap();
            let mut ws3 = tokio_tungstenite::accept_async(stream3).await.unwrap();
            ws3.send(WsMsg::Text(
                json!({"op": 10, "d": {"heartbeat_interval": 5000}}).to_string(),
            ))
            .await
            .unwrap();
            let reidentify_raw = ws3.next().await.unwrap().unwrap();
            let reidentify: Value =
                serde_json::from_str(reidentify_raw.to_text().unwrap()).unwrap();
            assert_eq!(reidentify["op"], 2);
            assert_eq!(reidentify["d"]["presence"]["status"], "dnd");
            assert_eq!(
                reidentify["d"]["presence"]["activities"][0]["name"],
                "Coding"
            );
        });

        let mut cfg = GatewayConfig::new("test-token");
        cfg.url = Some(format!("ws://{addr}"));
        let mut handle = spawn(cfg);

        // Wait for Ready, then send UpdatePresence
        while let Some(ev) = handle.events.recv().await {
            if matches!(ev, Event::Ready(_)) {
                handle
                    .commands
                    .send(GatewayCommand::UpdatePresence {
                        status: "dnd".into(),
                        activity: Some("Coding".into()),
                    })
                    .unwrap();
                break;
            }
        }

        tokio::time::timeout(Duration::from_secs(10), server)
            .await
            .expect("mock gateway server timed out")
            .unwrap();

        handle.shutdown().await;
    }
}
