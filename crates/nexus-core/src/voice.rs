//! Voice gateway signalling (v4) plus UDP address discovery.
//!
//! The handshake returns a live UDP socket bound to the address Discord
//! registered for us. That exact socket must be used for RTP, because Discord
//! sends inbound voice packets to the port we announced in `Select Protocol`.

use crate::error::{Error, Result};
use crate::ids::Id;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::net::UdpSocket;
use std::sync::Arc;
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message as WsMsg;
use tracing::{debug, info, warn};

/// Everything the voice gateway needs to know from the main gateway.
#[derive(Debug, Clone)]
pub struct VoiceCredentials {
    pub guild_id: Id,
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
    pub _gateway: Option<VoiceGatewayGuard>,
}

impl std::fmt::Debug for VoiceSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VoiceSession")
            .field("ssrc", &self.ssrc)
            .field("mode", &self.mode)
            .field("server_ip", &self.server_ip)
            .field("server_port", &self.server_port)
            .finish_non_exhaustive()
    }
}

/// Run the voice handshake and return a ready-to-use session.
pub async fn connect(creds: VoiceCredentials) -> Result<VoiceSession> {
    let host = creds.endpoint.trim_end_matches('/').to_string();
    let url = format!("wss://{host}/?v=4");
    debug!(%url, "opening voice socket");

    let (ws, _) = tokio_tungstenite::connect_async(&url)
        .await
        .map_err(|e| Error::Voice(format!("voice websocket: {e}")))?;
    let (mut write, mut read) = ws.split();

    let mut heartbeat_interval = 41_250u64;
    let mut ssrc: Option<u32> = None;
    let mut server_ip = String::new();
    let mut server_port = 0u16;
    let mut socket: Option<Arc<UdpSocket>> = None;
    let mut secret_key: Option<[u8; 32]> = None;
    let mut mode: Option<VoiceEncryptionMode> = None;
    let mut selected_addr: Option<String> = None;

    // Hello.
    let hello = next_json(&mut read, Duration::from_secs(10)).await?;
    if hello.get("op").and_then(|o| o.as_u64()) == Some(8) {
        heartbeat_interval = hello
            .pointer("/d/heartbeat_interval")
            .and_then(|v| v.as_u64())
            .unwrap_or(41_250);
    }

    // Identify.
    let identify = json!({
        "op": 0,
        "d": {
            "server_id": creds.guild_id.to_string(),
            "user_id": creds.user_id.to_string(),
            "session_id": creds.session_id,
            "token": creds.token,
            "video": false,
            "streams": [],
        }
    });
    write.send(WsMsg::Text(identify.to_string())).await?;

    let mut ticker = tokio::time::interval(Duration::from_millis(heartbeat_interval.max(1000)));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    ticker.tick().await;
    let mut ack_pending = false;
    let mut hb_nonce: u64 = 1;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);

    while secret_key.is_none() {
        tokio::select! {
            _ = ticker.tick() => {
                if ack_pending {
                    return Err(Error::Voice("voice heartbeat was not acknowledged".into()));
                }
                let nonce = hb_nonce;
                hb_nonce = hb_nonce.wrapping_add(1);
                write.send(WsMsg::Text(json!({ "op": 3, "d": nonce }).to_string())).await?;
                ack_pending = true;
            }
            frame = read.next() => {
                if tokio::time::Instant::now() > deadline {
                    return Err(Error::Timeout("voice handshake"));
                }
                let Some(frame) = frame else {
                    return Err(Error::Voice("voice socket closed during handshake".into()));
                };
                let frame = frame.map_err(|e| Error::Voice(e.to_string()))?;
                let text = match &frame {
                    WsMsg::Text(t) => t.as_str().to_string(),
                    WsMsg::Binary(b) => String::from_utf8_lossy(b).to_string(),
                    WsMsg::Close(_) => return Err(Error::Voice("voice socket closed".into())),
                    _ => continue,
                };
                let value: Value = serde_json::from_str(&text)?;
                let op = value.get("op").and_then(|o| o.as_u64()).unwrap_or(255);
                let d = value.get("d").cloned().unwrap_or(Value::Null);

                match op {
                    2 => {
                        ssrc = d.get("ssrc").and_then(|v| v.as_u64()).map(|v| v as u32);
                        server_ip = d
                            .get("ip")
                            .and_then(|v| v.as_str())
                            .unwrap_or_default()
                            .to_string();
                        server_port = d.get("port").and_then(|v| v.as_u64()).unwrap_or(0) as u16;

                        let available: Vec<String> = d
                            .get("modes")
                            .and_then(|v| v.as_array())
                            .map(|modes| {
                                modes.iter().filter_map(|m| m.as_str().map(str::to_string)).collect()
                            })
                            .unwrap_or_default();
                        let chosen = [
                            VoiceEncryptionMode::AeadXChaCha20Poly1305Rtpsize,
                            VoiceEncryptionMode::Xsalsa20Poly1305,
                            VoiceEncryptionMode::Xsalsa20Poly1305Suffix,
                            VoiceEncryptionMode::Xsalsa20Poly1305Lite,
                        ]
                        .into_iter()
                        .find(|m| available.iter().any(|a| a == m.as_str()))
                        .ok_or_else(|| {
                            Error::Voice(format!(
                                "no supported encryption mode offered: {available:?}"
                            ))
                        })?;
                        mode = Some(chosen);

                        let ip = resolve_voice_ip(&server_ip)?;
                        let udp = UdpSocket::bind("0.0.0.0:0")?;
                        udp.set_read_timeout(Some(Duration::from_secs(5)))?;
                        udp.set_write_timeout(Some(Duration::from_secs(5)))?;
                        let external = discover_external_addr(&udp, &ip, server_port, ssrc.unwrap_or(0))?;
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

                        selected_addr = Some(external);
                        socket = Some(Arc::new(udp));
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
                    }
                    6 => ack_pending = false,
                    9 | 13 => return Err(Error::Voice("voice session was invalidated".into())),
                    other => debug!(op = other, "unhandled voice op"),
                }
            }
        }
    }

    let _ = selected_addr;
    let socket =
        socket.ok_or_else(|| Error::Voice("no UDP socket for the voice session".into()))?;
    let ssrc = ssrc.ok_or_else(|| Error::Voice("voice ready had no ssrc".into()))?;

    // Announce that we are about to speak.
    let _ = write
        .send(WsMsg::Text(
            json!({ "op": 5, "d": { "speaking": 1, "delay": 0, "ssrc": ssrc } }).to_string(),
        ))
        .await;

    // Keep the voice gateway socket alive with heartbeats for the call duration.
    let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let mut ack_pending = false;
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
                    if write
                        .send(WsMsg::Text(json!({ "op": 3, "d": d }).to_string()))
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
                                if val.get("op").and_then(|o| o.as_u64()) == Some(6) {
                                    ack_pending = false;
                                }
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
        secret_key: secret_key.unwrap(),
        mode: mode.unwrap_or(VoiceEncryptionMode::AeadXChaCha20Poly1305Rtpsize),
        server_ip,
        server_port,
        _gateway: Some(VoiceGatewayGuard {
            stop: Some(stop_tx),
        }),
    })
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
            WsMsg::Text(t) => t.as_str().to_string(),
            WsMsg::Binary(b) => String::from_utf8_lossy(b).to_string(),
            _ => continue,
        };
        return Ok(serde_json::from_str(&text)?);
    }
}

/// Discord sometimes hands out a bare host (no scheme). Resolve it to an IP.
fn resolve_voice_ip(host: &str) -> Result<String> {
    if host.parse::<std::net::IpAddr>().is_ok() {
        return Ok(host.to_string());
    }
    use std::net::ToSocketAddrs;
    (host, 0u16)
        .to_socket_addrs()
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
fn discover_external_addr(socket: &UdpSocket, ip: &str, port: u16, ssrc: u32) -> Result<String> {
    let mut packet = [0u8; 74];
    packet[0..2].copy_from_slice(&1u16.to_be_bytes());
    packet[2..4].copy_from_slice(&70u16.to_be_bytes());
    packet[4..8].copy_from_slice(&ssrc.to_be_bytes());

    let target = format!("{ip}:{port}");
    socket
        .send_to(&packet, &target)
        .map_err(|e| Error::Voice(format!("ip discovery send: {e}")))?;

    let mut buf = [0u8; 128];
    let (len, _) = socket
        .recv_from(&mut buf)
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
}
