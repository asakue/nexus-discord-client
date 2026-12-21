//! Voice gateway signalling (v8) with DAVE end-to-end encryption (MLS) and UDP
//! address discovery.
//!
//! The handshake returns a live UDP socket bound to the address Discord
//! registered for us. That exact socket must be used for RTP, because Discord
//! sends inbound voice packets to the port we announced in `Select Protocol`.

use crate::error::{Error, Result};
use crate::ids::Id;
use davey::{DaveSession, MediaType, ProposalsOperationType};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::net::UdpSocket;
use std::num::NonZeroU16;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio_tungstenite::tungstenite::Message as WsMsg;
use tracing::{debug, info, warn};

/// Voice Gateway binary opcodes for DAVE (MLS).
pub const OP_DAVE_PREPARE_TRANSITION: u64 = 21;
pub const OP_DAVE_EXECUTE_TRANSITION: u64 = 22;
pub const OP_DAVE_READY_FOR_TRANSITION: u64 = 23;
pub const OP_DAVE_PREPARE_EPOCH: u64 = 24;
pub const OP_DAVE_EXTERNAL_SENDER: u8 = 25;
pub const OP_DAVE_KEY_PACKAGE: u8 = 26;
pub const OP_DAVE_PROPOSALS: u8 = 27;
pub const OP_DAVE_COMMIT_WELCOME: u8 = 28;
pub const OP_DAVE_ANNOUNCE_COMMIT_TRANSITION: u8 = 29;
pub const OP_DAVE_WELCOME: u8 = 30;
pub const OP_DAVE_INVALID_COMMIT_WELCOME: u64 = 31;

/// Everything the voice gateway needs to know from the main gateway.
#[derive(Debug, Clone)]
pub struct VoiceCredentials {
    /// Guild id, or `None` for DM/group voice calls.
    pub guild_id: Option<Id>,
    /// Voice channel id (used as the DAVE MLS group id, and as `server_id` for DM calls).
    pub channel_id: Id,
    pub user_id: Id,
    pub session_id: String,
    pub token: String,
    /// Voice server host from `VOICE_SERVER_UPDATE`.
    pub endpoint: String,
    /// Our self_mute / self_deaf flags for the identify payload.
    pub self_mute: bool,
    pub self_deaf: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceEncryptionMode {
    AeadXChaCha20Poly1305Rtpsize,
    Xsalsa20Poly1305,
    Xsalsa20Poly1305Suffix,
    Xsalsa20Poly1305Lite,
    Plain,
}

impl VoiceEncryptionMode {
    fn as_str(self) -> &'static str {
        match self {
            VoiceEncryptionMode::AeadXChaCha20Poly1305Rtpsize => "aead_xchacha20_poly1305_rtpsize",
            VoiceEncryptionMode::Xsalsa20Poly1305 => "xsalsa20_poly1305",
            VoiceEncryptionMode::Xsalsa20Poly1305Suffix => "xsalsa20_poly1305_suffix",
            VoiceEncryptionMode::Xsalsa20Poly1305Lite => "xsalsa20_poly1305_lite",
            VoiceEncryptionMode::Plain => "plain",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "aead_xchacha20_poly1305_rtpsize" => VoiceEncryptionMode::AeadXChaCha20Poly1305Rtpsize,
            "xsalsa20_poly1305" => VoiceEncryptionMode::Xsalsa20Poly1305,
            "xsalsa20_poly1305_suffix" => VoiceEncryptionMode::Xsalsa20Poly1305Suffix,
            "xsalsa20_poly1305_lite" => VoiceEncryptionMode::Xsalsa20Poly1305Lite,
            "plain" => VoiceEncryptionMode::Plain,
            _ => return None,
        })
    }
}

/// Outbound actions produced by handling a voice gateway DAVE event.
enum DaveAction {
    None,
    SendBinary(Vec<u8>),
    SendJson(Value),
    SendMany(Vec<DaveAction>),
}

/// Shared DAVE E2EE + speaking state bridged between the voice gateway task
/// and the audio worker thread.
pub struct DaveContext {
    user_id: u64,
    channel_id: u64,
    protocol_version: u16,
    session: Option<DaveSession>,
    recognized_users: HashSet<u64>,
    ssrc_to_user: HashMap<u32, u64>,
    speaking_users: HashSet<u64>,
    pending_transitions: HashMap<u16, u16>,
    downgraded_passthrough: bool,
}

impl DaveContext {
    pub fn new(user_id: u64, channel_id: u64, protocol_version: u16) -> Self {
        let mut ctx = Self {
            user_id,
            channel_id,
            protocol_version: 0,
            session: None,
            recognized_users: HashSet::new(),
            ssrc_to_user: HashMap::new(),
            speaking_users: HashSet::new(),
            pending_transitions: HashMap::new(),
            downgraded_passthrough: protocol_version == 0,
        };
        ctx.recognized_users.insert(user_id);
        if protocol_version > 0 {
            ctx.init_session(protocol_version);
        }
        ctx
    }

    pub fn protocol_version(&self) -> u16 {
        self.protocol_version
    }

    pub fn is_e2ee_active(&self) -> bool {
        self.protocol_version > 0
            && !self.downgraded_passthrough
            && self.session.as_ref().is_some_and(|s| s.is_ready())
    }

    pub fn privacy_code(&self) -> Option<String> {
        self.session
            .as_ref()
            .and_then(|s| s.voice_privacy_code().map(str::to_string))
    }

    pub fn speaking_users(&self) -> Vec<u64> {
        self.speaking_users.iter().copied().collect()
    }

    pub fn on_clients_connect(&mut self, user_ids: impl IntoIterator<Item = u64>) {
        for uid in user_ids {
            self.recognized_users.insert(uid);
        }
    }

    pub fn on_client_disconnect(&mut self, user_id: u64) {
        self.recognized_users.remove(&user_id);
        self.speaking_users.remove(&user_id);
        self.ssrc_to_user.retain(|_, uid| *uid != user_id);
    }

    pub fn on_speaking(&mut self, user_id: u64, ssrc: u32, speaking_flags: u64) {
        self.recognized_users.insert(user_id);
        if ssrc != 0 {
            self.ssrc_to_user.insert(ssrc, user_id);
        }
        if speaking_flags != 0 {
            self.speaking_users.insert(user_id);
        } else {
            self.speaking_users.remove(&user_id);
        }
    }

    /// Encrypt an outbound Opus frame when DAVE E2EE is active, or pass it
    /// through unchanged when the channel is using protocol version 0.
    pub fn encrypt_opus(&mut self, packet: &[u8]) -> Vec<u8> {
        if self.protocol_version == 0 || self.downgraded_passthrough {
            return packet.to_vec();
        }
        let Some(session) = self.session.as_mut() else {
            return packet.to_vec();
        };
        if !session.can_encrypt() {
            return packet.to_vec();
        }
        match session.encrypt_opus(packet) {
            Ok(out) => out.into_owned(),
            Err(e) => {
                debug!(%e, "dave encrypt passthrough");
                packet.to_vec()
            }
        }
    }

    /// Decrypt an inbound Opus frame after RTP decryption. Returns `None` only
    /// if E2EE is strictly active and decryption fails without passthrough.
    pub fn decrypt_opus(&mut self, ssrc: u32, payload: &[u8]) -> Option<Vec<u8>> {
        if self.protocol_version == 0 || self.downgraded_passthrough {
            return Some(payload.to_vec());
        }
        let Some(session) = self.session.as_mut() else {
            return Some(payload.to_vec());
        };
        let Some(&user_id) = self.ssrc_to_user.get(&ssrc) else {
            return Some(payload.to_vec());
        };
        if !session.is_ready() || session.can_passthrough(user_id) {
            return Some(payload.to_vec());
        }
        match session.decrypt(user_id, MediaType::AUDIO, payload) {
            Ok(plain) => Some(plain),
            Err(e) => {
                debug!(%e, user_id, ssrc, "dave decrypt failed");
                None
            }
        }
    }

    fn init_session(&mut self, protocol_version: u16) {
        if protocol_version == 0 {
            self.session = None;
            self.protocol_version = 0;
            self.downgraded_passthrough = true;
            return;
        }
        let Some(ver) = NonZeroU16::new(protocol_version) else {
            return;
        };
        let res = match self.session.as_mut() {
            Some(existing) => existing
                .reinit(ver, self.user_id, self.channel_id, None)
                .map_err(|e| e.to_string()),
            None => DaveSession::new(ver, self.user_id, self.channel_id, None)
                .map(|s| self.session = Some(s))
                .map_err(|e| e.to_string()),
        };
        match res {
            Ok(()) => {
                self.protocol_version = protocol_version;
                self.downgraded_passthrough = false;
                if let Some(session) = self.session.as_mut() {
                    session.set_passthrough_mode(true, Some(10));
                }
            }
            Err(e) => {
                warn!(%e, protocol_version, "failed to initialize DAVE session");
                self.session = None;
                self.protocol_version = 0;
                self.downgraded_passthrough = true;
            }
        }
    }

    fn create_key_package_frame(&mut self) -> Option<Vec<u8>> {
        let session = self.session.as_mut()?;
        match session.create_key_package() {
            Ok(pkg) => Some(encode_dave_binary(OP_DAVE_KEY_PACKAGE, &pkg)),
            Err(e) => {
                warn!(%e, "dave create_key_package failed");
                None
            }
        }
    }

    fn recover_invalid_transition(&mut self, transition_id: u16) -> DaveAction {
        let mut actions = vec![DaveAction::SendJson(json!({
            "op": OP_DAVE_INVALID_COMMIT_WELCOME,
            "d": { "transition_id": transition_id }
        }))];
        let ver = if self.protocol_version > 0 {
            self.protocol_version
        } else {
            davey::DAVE_PROTOCOL_VERSION
        };
        self.init_session(ver);
        if let Some(pkg) = self.create_key_package_frame() {
            actions.push(DaveAction::SendBinary(pkg));
        }
        DaveAction::SendMany(actions)
    }

    fn recognized_list(&self) -> Vec<u64> {
        self.recognized_users.iter().copied().collect()
    }

    fn handle_session_description(&mut self, dave_protocol_version: u16) -> DaveAction {
        if dave_protocol_version > 0 {
            self.init_session(dave_protocol_version);
            if let Some(pkg) = self.create_key_package_frame() {
                return DaveAction::SendBinary(pkg);
            }
        } else {
            self.init_session(0);
        }
        DaveAction::None
    }

    fn handle_prepare_transition(
        &mut self,
        transition_id: u16,
        protocol_version: u16,
    ) -> DaveAction {
        self.pending_transitions
            .insert(transition_id, protocol_version);
        if protocol_version == 0 {
            if let Some(session) = self.session.as_mut() {
                session.set_passthrough_mode(true, Some(120));
                let _ = session.prepare_transition(transition_id, 0);
            }
            if transition_id == 0 {
                self.downgraded_passthrough = true;
                self.protocol_version = 0;
                return DaveAction::None;
            }
            return DaveAction::SendJson(json!({
                "op": OP_DAVE_READY_FOR_TRANSITION,
                "d": { "transition_id": transition_id }
            }));
        }
        if let Some(session) = self.session.as_mut() {
            let _ = session.prepare_transition(transition_id, protocol_version);
        }
        if transition_id == 0 {
            self.protocol_version = protocol_version;
            self.downgraded_passthrough = false;
            return DaveAction::None;
        }
        DaveAction::SendJson(json!({
            "op": OP_DAVE_READY_FOR_TRANSITION,
            "d": { "transition_id": transition_id }
        }))
    }

    fn handle_execute_transition(&mut self, transition_id: u16) {
        let target_ver = self.pending_transitions.remove(&transition_id);
        if let Some(session) = self.session.as_mut() {
            let _ = session.execute_transition(transition_id);
        }
        if let Some(ver) = target_ver {
            self.protocol_version = ver;
            self.downgraded_passthrough = ver == 0;
        }
    }

    fn handle_prepare_epoch(&mut self, epoch: u64, protocol_version: u16) -> DaveAction {
        if epoch == 1 {
            self.init_session(protocol_version);
            if protocol_version > 0 {
                if let Some(pkg) = self.create_key_package_frame() {
                    return DaveAction::SendBinary(pkg);
                }
            }
        }
        DaveAction::None
    }

    fn handle_binary(&mut self, op: u8, payload: &[u8]) -> DaveAction {
        match op {
            OP_DAVE_EXTERNAL_SENDER => {
                if self.session.is_none() {
                    self.init_session(davey::DAVE_PROTOCOL_VERSION);
                }
                if let Some(session) = self.session.as_mut() {
                    if let Err(e) = session.set_external_sender(payload) {
                        warn!(%e, "dave set_external_sender failed");
                        return DaveAction::None;
                    }
                    if let Some(pkg) = self.create_key_package_frame() {
                        return DaveAction::SendBinary(pkg);
                    }
                }
                DaveAction::None
            }
            OP_DAVE_PROPOSALS => {
                if payload.is_empty() {
                    return DaveAction::None;
                }
                let op_type = match payload[0] {
                    0 => ProposalsOperationType::APPEND,
                    1 => ProposalsOperationType::REVOKE,
                    other => {
                        warn!(other, "unknown dave proposal operation type");
                        return DaveAction::None;
                    }
                };
                let recognized = self.recognized_list();
                let Some(session) = self.session.as_mut() else {
                    return DaveAction::None;
                };
                match session.process_proposals(op_type, &payload[1..], Some(&recognized)) {
                    Ok(Some(cw)) => {
                        let mut body = Vec::with_capacity(
                            cw.commit.len() + cw.welcome.as_ref().map_or(0, Vec::len),
                        );
                        body.extend_from_slice(&cw.commit);
                        if let Some(welcome) = cw.welcome {
                            body.extend_from_slice(&welcome);
                        }
                        DaveAction::SendBinary(encode_dave_binary(OP_DAVE_COMMIT_WELCOME, &body))
                    }
                    Ok(None) => DaveAction::None,
                    Err(e) => {
                        warn!(%e, "dave process_proposals failed");
                        DaveAction::None
                    }
                }
            }
            OP_DAVE_ANNOUNCE_COMMIT_TRANSITION => {
                if payload.len() < 2 {
                    return DaveAction::None;
                }
                let transition_id = u16::from_be_bytes([payload[0], payload[1]]);
                let commit = &payload[2..];
                let protocol_version = self.protocol_version;
                let Some(session) = self.session.as_mut() else {
                    return DaveAction::None;
                };
                match session.process_commit(commit) {
                    Ok(true) => self.handle_prepare_transition(transition_id, protocol_version),
                    Ok(false) => DaveAction::None,
                    Err(e) => {
                        warn!(%e, transition_id, "dave process_commit failed");
                        self.recover_invalid_transition(transition_id)
                    }
                }
            }
            OP_DAVE_WELCOME => {
                if payload.len() < 2 {
                    return DaveAction::None;
                }
                let transition_id = u16::from_be_bytes([payload[0], payload[1]]);
                let welcome = &payload[2..];
                let recognized = self.recognized_list();
                let protocol_version = self.protocol_version;
                let Some(session) = self.session.as_mut() else {
                    return DaveAction::None;
                };
                match session.process_welcome(welcome, Some(&recognized)) {
                    Ok(()) => self.handle_prepare_transition(transition_id, protocol_version),
                    Err(e) => {
                        warn!(%e, transition_id, "dave process_welcome failed");
                        self.recover_invalid_transition(transition_id)
                    }
                }
            }
            other => {
                debug!(op = other, len = payload.len(), "unhandled voice binary op");
                DaveAction::None
            }
        }
    }
}

/// Parse a Voice Gateway v8 server->client binary message: `[seq_be_u16, op_u8, body...]`.
pub fn parse_dave_binary(frame: &[u8]) -> Option<(u16, u8, &[u8])> {
    if frame.len() < 3 {
        return None;
    }
    let seq = u16::from_be_bytes([frame[0], frame[1]]);
    let op = frame[2];
    Some((seq, op, &frame[3..]))
}

/// Encode a Voice Gateway v8 client->server binary message: `[op_u8, body...]`.
pub fn encode_dave_binary(op: u8, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(1 + body.len());
    out.push(op);
    out.extend_from_slice(body);
    out
}

/// Build the Voice Gateway v8 Identify payload.
pub fn build_identify_payload(creds: &VoiceCredentials) -> Value {
    let server_id = creds.guild_id.unwrap_or(creds.channel_id);
    json!({
        "op": 0,
        "d": {
            "server_id": server_id.to_string(),
            "user_id": creds.user_id.to_string(),
            "session_id": creds.session_id,
            "token": creds.token,
            "video": false,
            "streams": [],
            "max_dave_protocol_version": davey::DAVE_PROTOCOL_VERSION,
        }
    })
}

/// Build the Voice Gateway v8 Heartbeat payload.
pub fn build_heartbeat_payload(nonce: u64, seq_ack: i64) -> Value {
    json!({
        "op": 3,
        "d": {
            "t": nonce,
            "seq_ack": seq_ack,
        }
    })
}

fn parse_user_id(v: Option<&Value>) -> Option<u64> {
    v.and_then(|val| {
        val.as_str()
            .and_then(|s| s.parse::<u64>().ok())
            .or_else(|| val.as_u64())
    })
}

fn handle_common_voice_json(
    op: u64,
    d: &Value,
    dave: &Arc<Mutex<DaveContext>>,
) -> Option<DaveAction> {
    match op {
        5 => {
            if let Some(uid) = parse_user_id(d.get("user_id")) {
                let ssrc = d.get("ssrc").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                let speaking = d
                    .get("speaking")
                    .and_then(|v| v.as_u64().or_else(|| v.as_bool().map(u64::from)))
                    .unwrap_or(0);
                dave.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .on_speaking(uid, ssrc, speaking);
            }
            Some(DaveAction::None)
        }
        11 => {
            let ids: Vec<u64> = d
                .get("user_ids")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|item| parse_user_id(Some(item)))
                        .collect()
                })
                .unwrap_or_default();
            dave.lock()
                .unwrap_or_else(|e| e.into_inner())
                .on_clients_connect(ids);
            Some(DaveAction::None)
        }
        13 => {
            if let Some(uid) = parse_user_id(d.get("user_id")) {
                dave.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .on_client_disconnect(uid);
            }
            Some(DaveAction::None)
        }
        OP_DAVE_PREPARE_TRANSITION => {
            let tid = d.get("transition_id").and_then(|v| v.as_u64()).unwrap_or(0) as u16;
            let ver = d
                .get("protocol_version")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u16;
            Some(
                dave.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .handle_prepare_transition(tid, ver),
            )
        }
        OP_DAVE_EXECUTE_TRANSITION => {
            let tid = d.get("transition_id").and_then(|v| v.as_u64()).unwrap_or(0) as u16;
            dave.lock()
                .unwrap_or_else(|e| e.into_inner())
                .handle_execute_transition(tid);
            Some(DaveAction::None)
        }
        OP_DAVE_PREPARE_EPOCH => {
            let epoch = d.get("epoch").and_then(|v| v.as_u64()).unwrap_or(0);
            let ver = d
                .get("protocol_version")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u16;
            Some(
                dave.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .handle_prepare_epoch(epoch, ver),
            )
        }
        9 => {
            debug!("voice gateway resumed");
            Some(DaveAction::None)
        }
        _ => None,
    }
}

async fn send_dave_action<W>(write: &mut W, action: DaveAction)
where
    W: futures_util::Sink<WsMsg, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
{
    match action {
        DaveAction::None => {}
        DaveAction::SendBinary(bytes) => {
            let _ = write.send(WsMsg::Binary(bytes)).await;
        }
        DaveAction::SendJson(val) => {
            let _ = write.send(WsMsg::Text(val.to_string())).await;
        }
        DaveAction::SendMany(list) => {
            for item in list {
                Box::pin(send_dave_action(write, item)).await;
            }
        }
    }
}

/// Keeps the Voice Gateway WebSocket alive and heartbeating until dropped.
pub struct VoiceGatewayGuard {
    stop: Option<tokio::sync::oneshot::Sender<()>>,
}

impl VoiceGatewayGuard {
    pub fn close(&mut self) {
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(());
        }
    }
}

impl Drop for VoiceGatewayGuard {
    fn drop(&mut self) {
        self.close();
    }
}

/// Everything the audio engine needs to start sending and receiving RTP.
pub struct VoiceSession {
    pub socket: Arc<UdpSocket>,
    pub ssrc: u32,
    pub secret_key: [u8; 32],
    pub mode: VoiceEncryptionMode,
    pub server_ip: String,
    pub server_port: u16,
    pub ping_ms: Arc<AtomicU32>,
    pub dave: Arc<Mutex<DaveContext>>,
    pub dave_protocol_version: u16,
    pub _gateway: Option<VoiceGatewayGuard>,
}

impl std::fmt::Debug for VoiceSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VoiceSession")
            .field("ssrc", &self.ssrc)
            .field("mode", &self.mode)
            .field("server_ip", &self.server_ip)
            .field("server_port", &self.server_port)
            .field("dave_protocol_version", &self.dave_protocol_version)
            .finish_non_exhaustive()
    }
}

/// Run the Voice Gateway v8 handshake (with DAVE MLS support) and return a ready session.
pub async fn connect(creds: VoiceCredentials) -> Result<VoiceSession> {
    let host = creds.endpoint.trim_end_matches('/').to_string();
    let url = format!("wss://{host}/?v=8");
    debug!(%url, "opening voice socket v8");

    let (ws, _) = tokio::time::timeout(
        Duration::from_secs(15),
        tokio_tungstenite::connect_async(&url),
    )
    .await
    .map_err(|_| Error::Timeout("voice websocket connect"))?
    .map_err(|e| Error::Voice(format!("voice websocket: {e}")))?;
    let (mut write, mut read) = ws.split();

    let mut heartbeat_interval = 41_250u64;
    let mut seq_ack: i64 = -1;

    // Hello.
    let hello = next_json(&mut read, Duration::from_secs(10)).await?;
    if let Some(seq) = hello.get("seq").and_then(|v| v.as_i64()) {
        seq_ack = seq;
    }
    if hello.get("op").and_then(|o| o.as_u64()) == Some(8) {
        heartbeat_interval = hello
            .pointer("/d/heartbeat_interval")
            .and_then(|v| v.as_u64())
            .unwrap_or(41_250);
    }

    // Identify (v8 + DAVE capability).
    let identify = build_identify_payload(&creds);
    write.send(WsMsg::Text(identify.to_string())).await?;

    let mut ticker = tokio::time::interval(Duration::from_millis(heartbeat_interval.max(1000)));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    ticker.tick().await;

    let dave = Arc::new(Mutex::new(DaveContext::new(
        creds.user_id.0,
        creds.channel_id.0,
        0,
    )));
    let ping_ms = Arc::new(AtomicU32::new(0));

    let (socket, ssrc, secret_key, mode, server_ip, server_port, hb_nonce, dave_ver) =
        drive_handshake(
            &mut write,
            &mut read,
            &mut ticker,
            Duration::from_secs(30),
            &dave,
            &mut seq_ack,
        )
        .await?;

    // Announce speaking state so Discord routes our SSRC cleanly.
    let _ = write
        .send(WsMsg::Text(
            json!({ "op": 5, "d": { "speaking": 1, "delay": 0, "ssrc": ssrc } }).to_string(),
        ))
        .await;

    // Keep the voice gateway socket alive with v8 heartbeats, RTT measurement,
    // and live DAVE MLS key transitions for the call duration.
    let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel();
    let dave_bg = dave.clone();
    let ping_bg = ping_ms.clone();
    tokio::spawn(async move {
        let mut ack_pending = false;
        let mut hb_sent_at: Option<Instant> = None;
        let mut nonce = hb_nonce;
        loop {
            tokio::select! {
                _ = &mut stop_rx => {
                    let _ = write.send(WsMsg::Close(None)).await;
                    break;
                }
                _ = ticker.tick() => {
                    if ack_pending {
                        warn!("voice gateway heartbeat ACK missed");
                        let _ = write.send(WsMsg::Close(None)).await;
                        break;
                    }
                    let d = nonce;
                    nonce = nonce.wrapping_add(1);
                    hb_sent_at = Some(Instant::now());
                    if write
                        .send(WsMsg::Text(build_heartbeat_payload(d, seq_ack).to_string()))
                        .await
                        .is_err()
                    {
                        break;
                    }
                    ack_pending = true;
                }
                frame = read.next() => {
                    let Some(Ok(frame)) = frame else {
                        break;
                    };
                    match frame {
                        WsMsg::Text(t) => {
                            if let Ok(val) = serde_json::from_str::<Value>(t.as_str()) {
                                if let Some(seq) = val.get("seq").and_then(|v| v.as_i64()) {
                                    seq_ack = seq;
                                }
                                let op = val.get("op").and_then(|o| o.as_u64()).unwrap_or(255);
                                let d = val.get("d").unwrap_or(&Value::Null);
                                if op == 6 {
                                    ack_pending = false;
                                    if let Some(sent_at) = hb_sent_at.take() {
                                        let rtt = sent_at.elapsed().as_millis().min(u32::MAX as u128) as u32;
                                        ping_bg.store(rtt.max(1), Ordering::Relaxed);
                                    }
                                } else if let Some(action) = handle_common_voice_json(op, d, &dave_bg) {
                                    send_dave_action(&mut write, action).await;
                                }
                            }
                        }
                        WsMsg::Binary(bytes) => {
                            if let Some((seq, op, payload)) = parse_dave_binary(&bytes) {
                                seq_ack = i64::from(seq);
                                let action = dave_bg
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .handle_binary(op, payload);
                                send_dave_action(&mut write, action).await;
                            }
                        }
                        WsMsg::Close(_) => break,
                        _ => {}
                    }
                }
            }
        }
    });

    Ok(VoiceSession {
        socket,
        ssrc,
        secret_key,
        mode,
        server_ip,
        server_port,
        ping_ms,
        dave,
        dave_protocol_version: dave_ver,
        _gateway: Some(VoiceGatewayGuard {
            stop: Some(stop_tx),
        }),
    })
}

async fn drive_handshake<W, R>(
    write: &mut W,
    read: &mut R,
    ticker: &mut tokio::time::Interval,
    handshake_timeout: Duration,
    dave: &Arc<Mutex<DaveContext>>,
    seq_ack: &mut i64,
) -> Result<(
    Arc<UdpSocket>,
    u32,
    [u8; 32],
    VoiceEncryptionMode,
    String,
    u16,
    u64,
    u16,
)>
where
    W: futures_util::Sink<WsMsg, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
    R: StreamExt<Item = std::result::Result<WsMsg, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    let mut ssrc: Option<u32> = None;
    let mut server_ip = String::new();
    let mut server_port = 0u16;
    let mut socket: Option<Arc<UdpSocket>> = None;
    let mut secret_key: Option<[u8; 32]> = None;
    let mut mode: Option<VoiceEncryptionMode> = None;
    let mut dave_protocol_version: u16 = 0;

    let mut ack_pending = false;
    let mut hb_nonce: u64 = 1;
    let deadline = tokio::time::Instant::now() + handshake_timeout;
    let deadline_sleep = tokio::time::sleep_until(deadline);
    tokio::pin!(deadline_sleep);

    while secret_key.is_none() {
        tokio::select! {
            biased;
            _ = &mut deadline_sleep => {
                return Err(Error::Timeout("voice handshake"));
            }
            _ = ticker.tick() => {
                if ack_pending {
                    return Err(Error::Voice("voice heartbeat was not acknowledged".into()));
                }
                let nonce = hb_nonce;
                hb_nonce = hb_nonce.wrapping_add(1);
                write.send(WsMsg::Text(build_heartbeat_payload(nonce, *seq_ack).to_string())).await?;
                ack_pending = true;
            }
            frame = read.next() => {
                let Some(frame) = frame else {
                    return Err(Error::Voice("voice socket closed during handshake".into()));
                };
                let frame = frame.map_err(|e| Error::Voice(e.to_string()))?;
                if let WsMsg::Binary(bytes) = &frame {
                    if let Some((seq, op, payload)) = parse_dave_binary(bytes) {
                        *seq_ack = i64::from(seq);
                        let action = dave
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .handle_binary(op, payload);
                        send_dave_action(write, action).await;
                    }
                    continue;
                }
                let text = match &frame {
                    WsMsg::Text(t) => std::borrow::Cow::Borrowed(t.as_str()),
                    WsMsg::Close(_) => return Err(Error::Voice("voice socket closed".into())),
                    _ => continue,
                };
                let value: Value = serde_json::from_str(&text)?;
                if let Some(seq) = value.get("seq").and_then(|v| v.as_i64()) {
                    *seq_ack = seq;
                }
                let op = value.get("op").and_then(|o| o.as_u64()).unwrap_or(255);
                let d = value.get("d").unwrap_or(&Value::Null);

                match op {
                    2 => {
                        ssrc = d.get("ssrc").and_then(|v| v.as_u64()).map(|v| v as u32);
                        server_ip = d
                            .get("ip")
                            .and_then(|v| v.as_str())
                            .unwrap_or_default()
                            .to_string();
                        server_port = d.get("port").and_then(|v| v.as_u64()).unwrap_or(0) as u16;

                        let available: Vec<&str> = d
                            .get("modes")
                            .and_then(|v| v.as_array())
                            .map(|modes| modes.iter().filter_map(|m| m.as_str()).collect())
                            .unwrap_or_default();
                        let chosen = [
                            VoiceEncryptionMode::AeadXChaCha20Poly1305Rtpsize,
                            VoiceEncryptionMode::Xsalsa20Poly1305,
                            VoiceEncryptionMode::Xsalsa20Poly1305Suffix,
                            VoiceEncryptionMode::Xsalsa20Poly1305Lite,
                        ]
                        .into_iter()
                        .find(|m| available.contains(&m.as_str()))
                        .ok_or_else(|| {
                            Error::Voice(format!(
                                "no supported encryption mode offered: {available:?}"
                            ))
                        })?;
                        mode = Some(chosen);

                        let ip = resolve_voice_ip(&server_ip).await?;
                        let udp = tokio::net::UdpSocket::bind("0.0.0.0:0").await?;
                        let external =
                            discover_external_addr(&udp, &ip, server_port, ssrc.unwrap_or(0))
                                .await?;
                        info!(addr = %external, "voice UDP address discovered");

                        write.send(WsMsg::Text(json!({
                            "op": 1,
                            "d": {
                                "protocol": "udp",
                                "data": {
                                    "address": external.rsplit_once(':').map(|(h, _)| h).unwrap_or("0.0.0.0"),
                                    "port": external.rsplit_once(':').and_then(|(_, p)| p.parse::<u16>().ok()).unwrap_or(0),
                                    "mode": chosen.as_str(),
                                }
                            }
                        }).to_string())).await?;

                        let std_udp = udp.into_std()?;
                        std_udp.set_nonblocking(false)?;
                        std_udp.set_read_timeout(Some(Duration::from_secs(5)))?;
                        std_udp.set_write_timeout(Some(Duration::from_secs(5)))?;

                        socket = Some(Arc::new(std_udp));
                    }
                    4 => {
                        let key: Vec<u8> = d
                            .get("secret_key")
                            .and_then(|v| v.as_array())
                            .map(|arr| arr.iter().filter_map(|x| x.as_u64().map(|x| x as u8)).collect())
                            .unwrap_or_default();
                        if key.len() != 32 {
                            return Err(Error::Voice(format!(
                                "unexpected secret key length {}",
                                key.len()
                            )));
                        }
                        let mut k = [0u8; 32];
                        k.copy_from_slice(&key);
                        secret_key = Some(k);
                        if let Some(m) = d.get("mode").and_then(|v| v.as_str()) {
                            if let Some(parsed) = VoiceEncryptionMode::parse(m) {
                                mode = Some(parsed);
                            }
                        }
                        dave_protocol_version = d
                            .get("dave_protocol_version")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0) as u16;
                        let action = dave
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .handle_session_description(dave_protocol_version);
                        send_dave_action(write, action).await;
                    }
                    6 => ack_pending = false,
                    other => {
                        if let Some(action) = handle_common_voice_json(other, d, dave) {
                            send_dave_action(write, action).await;
                        } else {
                            debug!(op = other, "unhandled voice op");
                        }
                    }
                }
            }
        }
    }

    let socket =
        socket.ok_or_else(|| Error::Voice("no UDP socket for the voice session".into()))?;
    let ssrc = ssrc.ok_or_else(|| Error::Voice("voice ready had no ssrc".into()))?;
    Ok((
        socket,
        ssrc,
        secret_key.ok_or_else(|| Error::Voice("missing secret key".into()))?,
        mode.unwrap_or(VoiceEncryptionMode::AeadXChaCha20Poly1305Rtpsize),
        server_ip,
        server_port,
        hb_nonce,
        dave_protocol_version,
    ))
}

async fn next_json(
    read: &mut (impl StreamExt<Item = std::result::Result<WsMsg, tokio_tungstenite::tungstenite::Error>>
              + Unpin),
    timeout: Duration,
) -> Result<Value> {
    loop {
        let frame = tokio::time::timeout(timeout, read.next())
            .await
            .map_err(|_| Error::Timeout("voice hello"))?
            .ok_or_else(|| Error::Voice("voice socket closed".into()))?
            .map_err(|e| Error::Voice(e.to_string()))?;
        let text = match &frame {
            WsMsg::Text(t) => std::borrow::Cow::Borrowed(t.as_str()),
            WsMsg::Binary(b) => String::from_utf8_lossy(b),
            _ => continue,
        };
        return Ok(serde_json::from_str(&text)?);
    }
}

/// Discord sometimes hands out a bare host (no scheme). Resolve it to an IP.
async fn resolve_voice_ip(host: &str) -> Result<String> {
    if host.parse::<std::net::IpAddr>().is_ok() {
        return Ok(host.to_string());
    }
    tokio::net::lookup_host((host, 0u16))
        .await
        .map_err(|e| Error::Voice(format!("dns for {host}: {e}")))?
        .find(|a| a.is_ipv4())
        .map(|a| a.ip().to_string())
        .ok_or_else(|| Error::Voice(format!("no IPv4 address for {host}")))
}

fn parse_ip_discovery(buf: &[u8]) -> Result<String> {
    if buf.len() < 74 {
        return Err(Error::Voice("short ip discovery response".into()));
    }
    let ip_slice = &buf[8..72];
    let end = ip_slice
        .iter()
        .position(|&b| b == 0)
        .unwrap_or(ip_slice.len());
    let address = std::str::from_utf8(&ip_slice[..end])
        .map_err(|_| Error::Voice("invalid ip discovery address".into()))?
        .to_string();
    let port = u16::from_be_bytes([buf[72], buf[73]]);
    if address.is_empty() || port == 0 {
        warn!("ip discovery returned an empty address or zero port");
        return Err(Error::Voice("empty external address".into()));
    }
    Ok(format!("{address}:{port}"))
}

/// Send Discord's 74-byte IP-discovery packet and parse the answer.
async fn discover_external_addr(
    socket: &tokio::net::UdpSocket,
    ip: &str,
    port: u16,
    ssrc: u32,
) -> Result<String> {
    discover_external_addr_with_timeout(socket, ip, port, ssrc, Duration::from_secs(5)).await
}

async fn discover_external_addr_with_timeout(
    socket: &tokio::net::UdpSocket,
    ip: &str,
    port: u16,
    ssrc: u32,
    timeout: Duration,
) -> Result<String> {
    let mut packet = [0u8; 74];
    packet[0..2].copy_from_slice(&1u16.to_be_bytes());
    packet[2..4].copy_from_slice(&70u16.to_be_bytes());
    packet[4..8].copy_from_slice(&ssrc.to_be_bytes());

    let target = format!("{ip}:{port}");
    tokio::time::timeout(timeout, socket.send_to(&packet, &target))
        .await
        .map_err(|_| Error::Timeout("ip discovery send"))?
        .map_err(|e| Error::Voice(format!("ip discovery send: {e}")))?;

    let mut buf = [0u8; 128];
    let (len, _) = tokio::time::timeout(timeout, socket.recv_from(&mut buf))
        .await
        .map_err(|_| Error::Timeout("ip discovery recv"))?
        .map_err(|e| Error::Voice(format!("ip discovery recv: {e}")))?;

    parse_ip_discovery(&buf[..len])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_74_byte_ip_discovery_without_port_bleed() {
        let mut pkt = [0u8; 74];
        pkt[0..2].copy_from_slice(&2u16.to_be_bytes());
        pkt[2..4].copy_from_slice(&70u16.to_be_bytes());
        pkt[4..8].copy_from_slice(&42u32.to_be_bytes());
        let ip = b"203.0.113.19";
        pkt[8..8 + ip.len()].copy_from_slice(ip);
        pkt[72..74].copy_from_slice(&50_005u16.to_be_bytes());

        assert_eq!(parse_ip_discovery(&pkt).unwrap(), "203.0.113.19:50005");
    }

    #[test]
    fn v8_identify_and_heartbeat_and_dave_binary_framing() {
        let guild_creds = VoiceCredentials {
            guild_id: Some(Id(10)),
            channel_id: Id(20),
            user_id: Id(30),
            session_id: "sess".into(),
            token: "tok".into(),
            endpoint: "voice.example".into(),
            self_mute: false,
            self_deaf: false,
        };
        let id_payload = build_identify_payload(&guild_creds);
        assert_eq!(id_payload["op"], 0);
        assert_eq!(id_payload["d"]["server_id"], "10");
        assert_eq!(
            id_payload["d"]["max_dave_protocol_version"],
            davey::DAVE_PROTOCOL_VERSION
        );

        let dm_creds = VoiceCredentials {
            guild_id: None,
            ..guild_creds
        };
        assert_eq!(build_identify_payload(&dm_creds)["d"]["server_id"], "20");

        let hb = build_heartbeat_payload(42, 7);
        assert_eq!(hb["op"], 3);
        assert_eq!(hb["d"]["t"], 42);
        assert_eq!(hb["d"]["seq_ack"], 7);

        let bin = encode_dave_binary(OP_DAVE_KEY_PACKAGE, b"hello");
        assert_eq!(bin, vec![OP_DAVE_KEY_PACKAGE, b'h', b'e', b'l', b'l', b'o']);

        let parsed = parse_dave_binary(&[0x01, 0x02, OP_DAVE_EXTERNAL_SENDER, 0xAA, 0xBB]);
        assert_eq!(
            parsed,
            Some((0x0102, OP_DAVE_EXTERNAL_SENDER, &[0xAA, 0xBB][..]))
        );
        assert_eq!(parse_dave_binary(&[0x01, 0x02]), None);
    }

    #[test]
    fn dave_context_handles_passthrough_speaking_and_clients() {
        let dave = Arc::new(Mutex::new(DaveContext::new(1, 100, 0)));
        assert!(!dave.lock().unwrap().is_e2ee_active());
        assert_eq!(
            dave.lock().unwrap().encrypt_opus(b"opus-frame"),
            b"opus-frame"
        );
        assert_eq!(
            dave.lock().unwrap().decrypt_opus(777, b"opus-frame"),
            Some(b"opus-frame".to_vec())
        );

        // op 11 ClientsConnect
        let _ = handle_common_voice_json(11, &json!({ "user_ids": ["42", "99"] }), &dave);
        assert!(dave.lock().unwrap().recognized_users.contains(&42));
        // op 5 Speaking
        let _ = handle_common_voice_json(
            5,
            &json!({ "user_id": "42", "ssrc": 555, "speaking": 1 }),
            &dave,
        );
        assert_eq!(dave.lock().unwrap().speaking_users(), vec![42]);
        // op 13 ClientDisconnect must NOT error and must clean state
        let res = handle_common_voice_json(13, &json!({ "user_id": "42" }), &dave);
        assert!(res.is_some());
        assert!(dave.lock().unwrap().speaking_users().is_empty());
        assert!(!dave.lock().unwrap().ssrc_to_user.contains_key(&555));
        // op 9 Resumed is handled cleanly
        assert!(handle_common_voice_json(9, &Value::Null, &dave).is_some());
    }

    #[test]
    fn dave_v1_session_creates_key_package() {
        let mut ctx = DaveContext::new(1001, 2002, davey::DAVE_PROTOCOL_VERSION);
        assert_eq!(ctx.protocol_version(), davey::DAVE_PROTOCOL_VERSION);
        let pkg = ctx.create_key_package_frame().expect("key package frame");
        assert_eq!(pkg[0], OP_DAVE_KEY_PACKAGE);
        assert!(pkg.len() > 16);
        let _ = davey::Codec::OPUS;
    }

    #[tokio::test]
    async fn resolves_voice_ip_async() {
        assert_eq!(resolve_voice_ip("127.0.0.1").await.unwrap(), "127.0.0.1");
        let resolved = resolve_voice_ip("localhost").await.unwrap();
        assert_eq!(resolved, "127.0.0.1");
    }

    #[tokio::test]
    async fn async_ip_discovery_succeeds_and_times_out_without_blocking() {
        let responder = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let resp_addr = responder.local_addr().unwrap();
        tokio::spawn(async move {
            let mut req = [0u8; 128];
            let (n, peer) = responder.recv_from(&mut req).await.unwrap();
            assert_eq!(n, 74);
            let mut reply = [0u8; 74];
            reply[0..2].copy_from_slice(&2u16.to_be_bytes());
            reply[2..4].copy_from_slice(&70u16.to_be_bytes());
            reply[4..8].copy_from_slice(&req[4..8]);
            let ip = b"198.51.100.7";
            reply[8..8 + ip.len()].copy_from_slice(ip);
            reply[72..74].copy_from_slice(&41_234u16.to_be_bytes());
            responder.send_to(&reply, peer).await.unwrap();
        });

        let client = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let ext = discover_external_addr_with_timeout(
            &client,
            "127.0.0.1",
            resp_addr.port(),
            77,
            Duration::from_secs(1),
        )
        .await
        .unwrap();
        assert_eq!(ext, "198.51.100.7:41234");

        let silent = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let silent_port = silent.local_addr().unwrap().port();
        let probe = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(10)).await;
            let _ = tx.send("tick");
        });

        let res = discover_external_addr_with_timeout(
            &probe,
            "127.0.0.1",
            silent_port,
            88,
            Duration::from_millis(60),
        )
        .await;
        assert!(matches!(res, Err(Error::Timeout("ip discovery recv"))));
        assert_eq!(rx.recv().await, Some("tick"));
    }

    #[tokio::test]
    async fn handshake_deadline_fires_via_select_when_socket_is_silent() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            let _ = ws.next().await;
        });

        let (ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}"))
            .await
            .unwrap();
        let (mut write, mut read) = ws.split();
        let mut ticker = tokio::time::interval(Duration::from_secs(60));
        ticker.tick().await;
        let dave = Arc::new(Mutex::new(DaveContext::new(1, 2, 0)));
        let mut seq_ack = -1;

        let started = tokio::time::Instant::now();
        let res = drive_handshake(
            &mut write,
            &mut read,
            &mut ticker,
            Duration::from_millis(60),
            &dave,
            &mut seq_ack,
        )
        .await;
        assert!(matches!(res, Err(Error::Timeout("voice handshake"))));
        assert!(started.elapsed() < Duration::from_millis(500));
        server.abort();
    }
}
