//! Discord gateway (v10) client: identify, heartbeat, resume and dispatch parsing.

use crate::error::{Error, Result};
use crate::ids::Id;
use crate::models::{self, ConnectionStatus, Event};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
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
    /// Op 4: join, move or leave a voice channel. `channel_id = None` leaves.
    UpdateVoiceState {
        guild_id: crate::ids::Id,
        channel_id: Option<crate::ids::Id>,
        self_mute: bool,
        self_deaf: bool,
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

async fn run(
    cfg: GatewayConfig,
    events: mpsc::UnboundedSender<Event>,
    mut cmd_rx: mpsc::UnboundedReceiver<GatewayCommand>,
) {
    let mut session = Session::default();
    let mut attempt: u32 = 0;
    let status = cfg.status.clone();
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
            pending.push_back(command);
        }

        match run_session(
            &cfg,
            &events,
            &mut cmd_rx,
            &mut pending,
            &mut session,
            &status,
        )
        .await
        {
            Ok(Disposition::Fatal(reason)) => {
                error!(%reason, "gateway fatal");
                let _ = events.send(Event::Status(ConnectionStatus::Closed(reason)));
                return;
            }
            Ok(Disposition::Resume(reason)) => {
                warn!(%reason, "resuming session");
                let _ = events.send(Event::Status(ConnectionStatus::Resuming));
                attempt = 0;
                tokio::time::sleep(Duration::from_millis(500 + rand::random::<u64>() % 1500)).await;
            }
            Ok(Disposition::Reconnect(reason)) => {
                warn!(%reason, "reconnecting");
                session.session_id = None;
                session.seq = None;
                session.resume_url = None;
                attempt += 1;
                let _ = events.send(Event::Status(ConnectionStatus::Reconnecting {
                    attempt,
                    reason,
                }));
                let backoff = (250u64 << attempt.min(5)).min(30_000);
                tokio::time::sleep(Duration::from_millis(
                    backoff + rand::random::<u64>() % 1000,
                ))
                .await;
            }
            Err(e) => {
                attempt += 1;
                if attempt >= 3 {
                    session.session_id = None;
                    session.seq = None;
                    session.resume_url = None;
                }
                let reason = e.to_string();
                warn!(%reason, "gateway session error");
                let _ = events.send(Event::Status(ConnectionStatus::Reconnecting {
                    attempt,
                    reason,
                }));
                let backoff = (250u64 << attempt.min(5)).min(30_000);
                tokio::time::sleep(Duration::from_millis(backoff)).await;
            }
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
    status: &str,
) -> Result<Disposition> {
    let base = match (&session.resume_url, &cfg.url) {
        (Some(url), _) if session.session_id.is_some() => url.clone(),
        (_, Some(url)) => url.clone(),
        _ => return Err(Error::Other("gateway url is not known".into())),
    };
    let url = format!("{base}/?v=10&encoding=json");
    debug!(%url, "opening gateway socket");

    let (ws, _resp) = tokio_tungstenite::connect_async(&url)
        .await
        .map_err(|e| Error::Ws(e.to_string()))?;
    let (mut write, mut read) = ws.split();

    // --- wait for Hello -------------------------------------------------
    let heartbeat_interval = {
        let mut interval = None;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        while interval.is_none() {
            let next = tokio::time::timeout_at(deadline, read.next())
                .await
                .map_err(|_| Error::Timeout("gateway hello"))?;
            let Some(frame) = next else {
                return Err(Error::GatewayClosed("socket closed before hello".into()));
            };
            let frame = frame.map_err(|e| Error::Ws(e.to_string()))?;
            let Some(text) = frame_text(&frame) else {
                continue;
            };
            let value: Value = serde_json::from_str(&text)?;
            match value.get("op").and_then(|o| o.as_u64()) {
                Some(10) => {
                    interval = Some(
                        value
                            .pointer("/d/heartbeat_interval")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(41_250),
                    );
                }
                Some(7) => return Ok(Disposition::Reconnect("server asked to reconnect".into())),
                Some(9) => return Ok(Disposition::Reconnect("invalid session".into())),
                _ => {}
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
        write.send(WsMsg::Text(payload.to_string())).await?;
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
                    "status": status,
                    "since": 0,
                    "activities": [],
                    "afk": false
                },
                "compress": false,
            }
        });
        write.send(WsMsg::Text(payload.to_string())).await?;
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
                    Some(GatewayCommand::UpdateVoiceState { guild_id, channel_id, self_mute, self_deaf }) => {
                        let payload = json!({
                            "op": 4,
                            "d": {
                                "guild_id": guild_id.to_string(),
                                "channel_id": channel_id.map(|c| c.to_string()),
                                "self_mute": self_mute,
                                "self_deaf": self_deaf,
                                "self_video": false,
                            }
                        });
                        write.send(WsMsg::Text(payload.to_string())).await?;
                    }
                    Some(GatewayCommand::UpdatePresence { status, activity }) => {
                        let activities: Vec<Value> = activity
                            .map(|name| vec![json!({
                                "name": name,
                                "type": 0,
                                "application_id": Value::Null,
                            })])
                            .unwrap_or_default();
                        let payload = json!({
                            "op": 3,
                            "d": {
                                "status": status,
                                "since": 0,
                                "activities": activities,
                                "afk": false
                            }
                        });
                        write.send(WsMsg::Text(payload.to_string())).await?;
                    }
                }
            }

            _ = ticker.tick() => {
                if awaiting_ack {
                    return Ok(Disposition::Reconnect("heartbeat was not acknowledged".into()));
                }
                let payload = json!({ "op": 1, "d": session.seq });
                write.send(WsMsg::Text(payload.to_string())).await?;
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
                let Some(text) = frame_text(&frame) else {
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
                let value: Value = match serde_json::from_str(&text) {
                    Ok(v) => v,
                    Err(e) => {
                        warn!(%e, "malformed gateway payload");
                        continue;
                    }
                };
                if let Some(seq) = value.get("s").and_then(|s| s.as_u64()) {
                    session.seq = Some(seq);
                }
                let op = value.get("op").and_then(|o| o.as_u64()).unwrap_or(255);
                match op {
                    0 => {
                        let name = value.get("t").and_then(|t| t.as_str()).unwrap_or("").to_string();
                        let data = value.get("d").cloned().unwrap_or(Value::Null);
                        if name == "READY" {
                            if let Ok(ready) = serde_json::from_value::<models::ReadyData>(data.clone()) {
                                session.session_id = Some(ready.session_id.clone());
                                session.resume_url = ready.resume_gateway_url.clone();
                                let _ = events.send(Event::Status(ConnectionStatus::Ready));
                                let _ = events.send(Event::Ready(ready));
                                continue;
                            }
                        }
                        if name == "RESUMED" {
                            let _ = events.send(Event::Status(ConnectionStatus::Ready));
                            let _ = events.send(Event::Raw { name, data });
                            continue;
                        }
                        if let Some(ev) = translate(&name, &data) {
                            let _ = events.send(ev);
                        }
                    }
                    1 => {
                        // Server-requested heartbeat.
                        let payload = json!({ "op": 1, "d": session.seq });
                        write.send(WsMsg::Text(payload.to_string())).await?;
                    }
                    7 => return Ok(Disposition::Reconnect("server requested reconnect".into())),
                    9 => {
                        let resumable = value.get("d").and_then(|d| d.as_bool()).unwrap_or(false);
                        return Ok(if resumable {
                            Disposition::Resume("invalid session, resumable".into())
                        } else {
                            session.session_id = None;
                            Disposition::Reconnect("invalid session".into())
                        });
                    }
                    11 => awaiting_ack = false,
                    _ => debug!(op, "unhandled gateway op"),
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

fn frame_text(frame: &WsMsg) -> Option<String> {
    match frame {
        WsMsg::Text(t) => Some(t.as_str().to_string()),
        WsMsg::Binary(b) => Some(String::from_utf8_lossy(b).to_string()),
        _ => None,
    }
}

fn translate(name: &str, data: &Value) -> Option<Event> {
    let parse = |v: Value| serde_json::from_value::<Value>(v).ok();
    let _ = parse;

    macro_rules! de {
        ($ty:ty) => {
            match serde_json::from_value::<$ty>(data.clone()) {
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
        "GUILD_DELETE" => {
            let id = data
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("0")
                .parse::<Id>()
                .ok()?;
            Event::GuildDelete(id)
        }
        "CHANNEL_CREATE" => Event::ChannelCreate(de!(models::Channel)),
        "CHANNEL_UPDATE" => Event::ChannelUpdate(de!(models::Channel)),
        "CHANNEL_DELETE" => {
            let id = data
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("0")
                .parse::<Id>()
                .ok()?;
            Event::ChannelDelete(id)
        }
        "MESSAGE_CREATE" => Event::MessageCreate(de!(models::Message)),
        "MESSAGE_UPDATE" => Event::MessageUpdate(de!(models::PartialMessage)),
        "MESSAGE_DELETE" => {
            let id = data
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("0")
                .parse::<Id>()
                .ok()?;
            let channel_id = data
                .get("channel_id")
                .and_then(|v| v.as_str())
                .unwrap_or("0")
                .parse::<Id>()
                .ok()?;
            Event::MessageDelete { id, channel_id }
        }
        "MESSAGE_REACTION_ADD" => Event::MessageReactionAdd(de!(models::ReactionEvent)),
        "MESSAGE_REACTION_REMOVE" => Event::MessageReactionRemove(de!(models::ReactionEvent)),
        "PRESENCE_UPDATE" => Event::PresenceUpdate(de!(models::PresenceUpdate)),
        "TYPING_START" => Event::TypingStart(de!(models::TypingStart)),
        "VOICE_STATE_UPDATE" => Event::VoiceStateUpdate(de!(models::VoiceState)),
        "VOICE_SERVER_UPDATE" => Event::VoiceServerUpdate(de!(models::VoiceServerUpdate)),
        _ => Event::Raw {
            name: name.to_string(),
            data: data.clone(),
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
    fn translates_partial_message_update_and_presence() {
        let partial = json!({
            "id": "10",
            "channel_id": "20",
            "embeds": [{"title": "link preview"}]
        });
        match translate("MESSAGE_UPDATE", &partial) {
            Some(Event::MessageUpdate(u)) => {
                assert_eq!(u.id, Id(10));
                assert!(u.content.is_none());
                assert_eq!(u.embeds.unwrap().len(), 1);
            }
            other => panic!("unexpected: {other:?}"),
        }

        let presence = json!({
            "user": {"id": "42"},
            "guild_id": "99",
            "status": "dnd"
        });
        match translate("PRESENCE_UPDATE", &presence) {
            Some(Event::PresenceUpdate(p)) => {
                assert_eq!(p.user.id, Id(42));
                assert_eq!(p.status, "dnd");
            }
            other => panic!("unexpected: {other:?}"),
        }
    }
}
