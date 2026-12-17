//! UDP transport: sends and receives encrypted RTP packets for one voice session.

use crate::rtp::{RtpHeader, VoiceCrypto};
use crate::{AudioError, Result};
use nexus_core::voice::{VoiceEncryptionMode, VoiceSession};
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, Default)]
pub struct TransportStats {
    pub sent: u64,
    pub send_errors: u64,
    pub received: u64,
    pub decrypt_errors: u64,
    pub bytes_in: u64,
    pub bytes_out: u64,
    pub last_send: Option<Instant>,
}

pub struct VoiceTransport {
    socket: Arc<UdpSocket>,
    target: SocketAddr,
    ssrc: u32,
    crypto: VoiceCrypto,
    seq: u16,
    timestamp: u32,
    audio_level_ext: bool,
    stats: TransportStats,
}

fn crypto_mode(mode: VoiceEncryptionMode) -> crate::rtp::CryptoMode {
    match mode {
        VoiceEncryptionMode::AeadXChaCha20Poly1305Rtpsize => {
            crate::rtp::CryptoMode::AeadXChaCha20Poly1305Rtpsize
        }
        VoiceEncryptionMode::Xsalsa20Poly1305 => crate::rtp::CryptoMode::Normal,
        VoiceEncryptionMode::Xsalsa20Poly1305Lite => crate::rtp::CryptoMode::Lite,
        VoiceEncryptionMode::Xsalsa20Poly1305Suffix => crate::rtp::CryptoMode::Suffix,
        VoiceEncryptionMode::Plain => crate::rtp::CryptoMode::Plain,
    }
}

impl VoiceTransport {
    pub fn new(session: VoiceSession, audio_level_ext: bool) -> Result<Self> {
        let target = (session.server_ip.as_str(), session.server_port)
            .to_socket_addrs()
            .map_err(|e| AudioError::Transport(format!("voice server address: {e}")))?
            .next()
            .ok_or_else(|| AudioError::Transport("voice server did not resolve".into()))?;
        session
            .socket
            .set_read_timeout(Some(Duration::from_millis(20)))?;
        session.socket.set_nonblocking(false)?;
        Ok(VoiceTransport {
            socket: session.socket.clone(),
            target,
            ssrc: session.ssrc,
            crypto: VoiceCrypto::new(&session.secret_key, crypto_mode(session.mode)),
            seq: 0,
            timestamp: 0,
            audio_level_ext,
            stats: TransportStats::default(),
        })
    }

    pub fn stats(&self) -> TransportStats {
        self.stats
    }

    pub fn ssrc(&self) -> u32 {
        self.ssrc
    }

    /// Send one encoded frame. `samples` advances the RTP timestamp.
    pub fn send(&mut self, payload: &[u8], samples: u32, audio_level: Option<u8>) -> Result<()> {
        let level = if self.audio_level_ext {
            audio_level
        } else {
            None
        };
        let packet = self
            .crypto
            .encrypt(self.seq, self.timestamp, self.ssrc, level, payload)?;
        match self.socket.send_to(&packet, self.target) {
            Ok(n) => {
                self.stats.sent += 1;
                self.stats.bytes_out += n as u64;
                self.stats.last_send = Some(Instant::now());
            }
            Err(e) => {
                self.stats.send_errors += 1;
                return Err(AudioError::Transport(format!("rtp send: {e}")));
            }
        }
        self.seq = self.seq.wrapping_add(1);
        self.timestamp = self.timestamp.wrapping_add(samples);
        Ok(())
    }

    /// Blocking receive with the socket's read timeout. Returns
    /// `(sequence, timestamp, payload)` for a valid packet of our own SSRC.
    pub fn recv(&mut self) -> Result<Option<(u16, u32, Vec<u8>)>> {
        let mut buf = [0u8; 2048];
        let (len, _from) = match self.socket.recv_from(&mut buf) {
            Ok(v) => v,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                return Ok(None)
            }
            Err(e) => return Err(AudioError::Transport(format!("rtp recv: {e}"))),
        };
        self.stats.received += 1;
        self.stats.bytes_in += len as u64;
        let Some(header) = RtpHeader::parse(&buf[..len]) else {
            return Ok(None);
        };
        if header.ssrc == self.ssrc {
            // Our own packet echoed back by the server.
            return Ok(None);
        }
        match self.crypto.decrypt(&buf[..len]) {
            Ok(payload) => Ok(Some((header.sequence, header.timestamp, payload))),
            Err(_) => {
                self.stats.decrypt_errors += 1;
                Ok(None)
            }
        }
    }

    pub fn socket(&self) -> Arc<UdpSocket> {
        self.socket.clone()
    }

    pub fn target(&self) -> SocketAddr {
        self.target
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rtp::CryptoMode;

    /// End-to-end: two sockets, real encryption, real RTP framing.
    #[test]
    fn sends_and_receives_through_rtp() {
        let key = [9u8; 32];
        let listener = UdpSocket::bind("127.0.0.1:0").unwrap();
        let listener_addr = listener.local_addr().unwrap();
        let sender_sock = Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap());
        sender_sock
            .set_read_timeout(Some(Duration::from_millis(50)))
            .unwrap();

        let mut crypto = VoiceCrypto::new(&key, CryptoMode::Normal);
        let packet = crypto
            .encrypt(7, 960, 1111, Some(20), b"frame-payload")
            .unwrap();
        sender_sock.send_to(&packet, listener_addr).unwrap();

        let mut buf = [0u8; 512];
        let (n, _) = listener.recv_from(&mut buf).unwrap();
        let header = RtpHeader::parse(&buf[..n]).unwrap();
        assert_eq!(header.sequence, 7);
        let receiver_crypto = VoiceCrypto::new(&key, CryptoMode::Normal);
        assert_eq!(
            receiver_crypto.decrypt(&buf[..n]).unwrap(),
            b"frame-payload"
        );
    }
}
