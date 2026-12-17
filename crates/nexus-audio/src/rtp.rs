//! RTP framing and Discord's packet encryption (AEAD XChaCha20-Poly1305 rtpsize and XSalsa20-Poly1305).

use crate::{AudioError, Result};
use chacha20poly1305::aead::{
    Aead as ChaChaAead, AeadInPlace as ChaChaAeadInPlace, KeyInit as ChaChaKeyInit, Payload,
};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use rand::RngCore;
use xsalsa20poly1305::aead::generic_array::GenericArray;
use xsalsa20poly1305::XSalsa20Poly1305;

pub const RTP_HEADER_SIZE: usize = 12;
pub const PAYLOAD_TYPE: u8 = 0x78;

/// Discord's audio-level RTP header extension (`0xBEDE`).
pub const EXT_PROFILE: [u8; 2] = [0xBE, 0xDE];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CryptoMode {
    /// Modern Discord DAVE/non-DAVE transport: AEAD XChaCha20-Poly1305 with unencrypted RTP header AAD.
    AeadXChaCha20Poly1305Rtpsize,
    /// Nonce = 12 byte RTP header + 12 zero bytes.
    Normal,
    /// Nonce = 4 byte little-endian counter appended to the packet.
    Lite,
    /// Nonce = 24 random bytes appended to the packet.
    Suffix,
    /// No encryption (only ever used by local tests).
    Plain,
}

/// Parsed RTP header fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RtpHeader {
    pub has_extension: bool,
    pub sequence: u16,
    pub timestamp: u32,
    pub ssrc: u32,
    /// Length of the header in bytes, including the extension block.
    pub header_len: usize,
}

impl RtpHeader {
    pub fn parse(packet: &[u8]) -> Option<RtpHeader> {
        if packet.len() < RTP_HEADER_SIZE {
            return None;
        }
        if packet[0] >> 6 != 2 {
            return None;
        }
        let has_extension = packet[0] & 0x10 != 0;
        let sequence = u16::from_be_bytes([packet[2], packet[3]]);
        let timestamp = u32::from_be_bytes([packet[4], packet[5], packet[6], packet[7]]);
        let ssrc = u32::from_be_bytes([packet[8], packet[9], packet[10], packet[11]]);
        let mut header_len = RTP_HEADER_SIZE;
        if has_extension {
            if packet.len() < RTP_HEADER_SIZE + 4 {
                return None;
            }
            let words =
                u16::from_be_bytes([packet[RTP_HEADER_SIZE + 2], packet[RTP_HEADER_SIZE + 3]])
                    as usize;
            header_len += 4 + words * 4;
            if packet.len() < header_len {
                return None;
            }
        }
        Some(RtpHeader {
            has_extension,
            sequence,
            timestamp,
            ssrc,
            header_len,
        })
    }
}

/// Write a 12- or 20-byte RTP header into a stack buffer and return its length.
fn write_header(
    buf: &mut [u8; 20],
    seq: u16,
    timestamp: u32,
    ssrc: u32,
    audio_level: Option<u8>,
) -> usize {
    let mut first = 0x80u8; // version 2
    if audio_level.is_some() {
        first |= 0x10; // extension bit
    }
    buf[0] = first;
    buf[1] = PAYLOAD_TYPE;
    buf[2..4].copy_from_slice(&seq.to_be_bytes());
    buf[4..8].copy_from_slice(&timestamp.to_be_bytes());
    buf[8..12].copy_from_slice(&ssrc.to_be_bytes());
    if let Some(level) = audio_level {
        // Profile, then length in 32-bit words.
        buf[12..14].copy_from_slice(&EXT_PROFILE);
        buf[14..16].copy_from_slice(&1u16.to_be_bytes());
        // RFC 6464 one-byte header: ID=1, len=0 (1 byte payload), -dBov in 0..=127.
        buf[16..20].copy_from_slice(&[0x10u8, level.min(127), 0, 0]);
        20
    } else {
        12
    }
}

/// Build a 12- or 20-byte RTP header.
pub fn build_header(seq: u16, timestamp: u32, ssrc: u32, audio_level: Option<u8>) -> Vec<u8> {
    let mut buf = [0u8; 20];
    let len = write_header(&mut buf, seq, timestamp, ssrc, audio_level);
    buf[..len].to_vec()
}

pub struct VoiceCrypto {
    cipher: XSalsa20Poly1305,
    xchacha: XChaCha20Poly1305,
    mode: CryptoMode,
    /// Rolling counter for `Lite` and `AeadXChaCha20Poly1305Rtpsize` modes.
    counter: u32,
    /// Reusable encryption scratch buffer to avoid per-packet heap allocations.
    scratch: Vec<u8>,
}

impl VoiceCrypto {
    pub fn new(key: &[u8; 32], mode: CryptoMode) -> Self {
        VoiceCrypto {
            cipher: XSalsa20Poly1305::new(GenericArray::from_slice(key)),
            xchacha: XChaCha20Poly1305::new(chacha20poly1305::Key::from_slice(key)),
            mode,
            counter: 0,
            scratch: Vec::with_capacity(1500),
        }
    }

    pub fn mode(&self) -> CryptoMode {
        self.mode
    }

    fn nonce_for_send(&mut self, header: &[u8]) -> ([u8; 24], [u8; 24], usize) {
        let mut nonce = [0u8; 24];
        let mut suffix = [0u8; 24];
        match self.mode {
            CryptoMode::AeadXChaCha20Poly1305Rtpsize => {
                self.counter = self.counter.wrapping_add(1);
                let ctr = self.counter.to_be_bytes();
                nonce[..4].copy_from_slice(&ctr);
                suffix[..4].copy_from_slice(&ctr);
                (nonce, suffix, 4)
            }
            CryptoMode::Normal | CryptoMode::Plain => {
                let n = header.len().min(12);
                nonce[..n].copy_from_slice(&header[..n]);
                (nonce, suffix, 0)
            }
            CryptoMode::Lite => {
                self.counter = self.counter.wrapping_add(1);
                let ctr = self.counter.to_le_bytes();
                nonce[..4].copy_from_slice(&ctr);
                suffix[..4].copy_from_slice(&ctr);
                (nonce, suffix, 4)
            }
            CryptoMode::Suffix => {
                rand::rngs::OsRng.fill_bytes(&mut nonce);
                suffix.copy_from_slice(&nonce);
                (nonce, suffix, 24)
            }
        }
    }

    /// Encrypt one packet payload into `out`, returning `header || ciphertext [|| suffix]`.
    pub fn encrypt_into(
        &mut self,
        seq: u16,
        timestamp: u32,
        ssrc: u32,
        audio_level: Option<u8>,
        payload: &[u8],
        out: &mut Vec<u8>,
    ) -> Result<()> {
        out.clear();
        let mut hdr_buf = [0u8; 20];
        let hdr_len = write_header(&mut hdr_buf, seq, timestamp, ssrc, audio_level);
        let header = &hdr_buf[..hdr_len];

        if self.mode == CryptoMode::Plain {
            out.reserve(hdr_len + payload.len());
            out.extend_from_slice(header);
            out.extend_from_slice(payload);
            return Ok(());
        }

        let (nonce, suffix, suffix_len) = self.nonce_for_send(header);

        if self.mode == CryptoMode::AeadXChaCha20Poly1305Rtpsize {
            // In `rtpsize` mode, AAD is the 12-byte RTP header plus the 4-byte
            // extension preamble (if present), while extension data words are encrypted
            // before the codec payload.
            let aad_len = if audio_level.is_some() {
                RTP_HEADER_SIZE + 4
            } else {
                RTP_HEADER_SIZE
            };
            let (aad, ext_data) = header.split_at(aad_len);
            self.scratch.clear();
            self.scratch.extend_from_slice(ext_data);
            self.scratch.extend_from_slice(payload);
            self.xchacha
                .encrypt_in_place(XNonce::from_slice(&nonce), aad, &mut self.scratch)
                .map_err(|_| AudioError::Crypto("aead encrypt failed".into()))?;
            out.reserve(aad.len() + self.scratch.len() + suffix_len);
            out.extend_from_slice(aad);
            out.extend_from_slice(&self.scratch);
            out.extend_from_slice(&suffix[..suffix_len]);
            return Ok(());
        }

        self.scratch.clear();
        self.scratch.extend_from_slice(payload);
        self.cipher
            .encrypt_in_place(GenericArray::from_slice(&nonce), b"", &mut self.scratch)
            .map_err(|_| AudioError::Crypto("encrypt failed".into()))?;
        out.reserve(hdr_len + self.scratch.len() + suffix_len);
        out.extend_from_slice(header);
        out.extend_from_slice(&self.scratch);
        out.extend_from_slice(&suffix[..suffix_len]);
        Ok(())
    }

    /// Encrypt one packet payload. Returns `header || ciphertext [|| suffix]`.
    pub fn encrypt(
        &mut self,
        seq: u16,
        timestamp: u32,
        ssrc: u32,
        audio_level: Option<u8>,
        payload: &[u8],
    ) -> Result<Vec<u8>> {
        let mut out = Vec::with_capacity(20 + payload.len() + 16 + 24);
        self.encrypt_into(seq, timestamp, ssrc, audio_level, payload, &mut out)?;
        Ok(out)
    }

    /// Decrypt a whole received RTP packet, returning the codec payload.
    pub fn decrypt(&self, packet: &[u8]) -> Result<Vec<u8>> {
        let header = RtpHeader::parse(packet)
            .ok_or_else(|| AudioError::Crypto("malformed rtp packet".into()))?;
        if self.mode == CryptoMode::Plain {
            return Ok(packet[header.header_len..].to_vec());
        }
        if self.mode == CryptoMode::AeadXChaCha20Poly1305Rtpsize {
            let aad_len = if header.has_extension {
                RTP_HEADER_SIZE + 4
            } else {
                RTP_HEADER_SIZE
            };
            if packet.len() < aad_len + 4 {
                return Err(AudioError::Crypto("truncated rtpsize packet".into()));
            }
            let aad = &packet[..aad_len];
            let body = &packet[aad_len..];
            let (ct, suffix) = body.split_at(body.len() - 4);
            let mut nonce = [0u8; 24];
            nonce[..4].copy_from_slice(suffix);
            let plain = self
                .xchacha
                .decrypt(XNonce::from_slice(&nonce), Payload { msg: ct, aad })
                .map_err(|_| AudioError::Crypto("aead decrypt failed".into()))?;
            let ext_data_len = header.header_len - aad_len;
            if plain.len() < ext_data_len {
                return Err(AudioError::Crypto("truncated decrypted extension".into()));
            }
            return Ok(plain[ext_data_len..].to_vec());
        }

        let body = &packet[header.header_len..];
        let mut nonce = [0u8; 24];
        let ciphertext: &[u8] = match self.mode {
            CryptoMode::AeadXChaCha20Poly1305Rtpsize => unreachable!(),
            CryptoMode::Normal | CryptoMode::Plain => {
                nonce[..12].copy_from_slice(&packet[..12]);
                body
            }
            CryptoMode::Lite => {
                if body.len() < 4 {
                    return Err(AudioError::Crypto("truncated lite packet".into()));
                }
                let (ct, suffix) = body.split_at(body.len() - 4);
                nonce[..4].copy_from_slice(suffix);
                ct
            }
            CryptoMode::Suffix => {
                if body.len() < 24 {
                    return Err(AudioError::Crypto("truncated suffix packet".into()));
                }
                let (ct, suffix) = body.split_at(body.len() - 24);
                nonce.copy_from_slice(suffix);
                ct
            }
        };
        self.cipher
            .decrypt(GenericArray::from_slice(&nonce), ciphertext)
            .map_err(|_| AudioError::Crypto("decrypt failed".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip(mode: CryptoMode) {
        let key = [7u8; 32];
        let mut sender = VoiceCrypto::new(&key, mode);
        let receiver = VoiceCrypto::new(&key, mode);
        let payload = b"opus-packet-bytes".to_vec();
        for seq in 0..5u16 {
            let packet = sender
                .encrypt(seq, 960 * seq as u32, 0x1122_3344, Some(12), &payload)
                .unwrap();
            let header = RtpHeader::parse(&packet).expect("valid header");
            assert_eq!(header.sequence, seq);
            assert_eq!(header.ssrc, 0x1122_3344);
            let out = receiver.decrypt(&packet).unwrap();
            assert_eq!(out, payload, "mode {mode:?} must roundtrip");
        }
    }

    #[test]
    fn crypto_roundtrips_all_modes() {
        roundtrip(CryptoMode::AeadXChaCha20Poly1305Rtpsize);
        roundtrip(CryptoMode::Normal);
        roundtrip(CryptoMode::Lite);
        roundtrip(CryptoMode::Suffix);
        roundtrip(CryptoMode::Plain);
    }

    #[test]
    fn aead_rtpsize_authenticates_header_and_handles_no_extension() {
        let key = [5u8; 32];
        let mut sender = VoiceCrypto::new(&key, CryptoMode::AeadXChaCha20Poly1305Rtpsize);
        let receiver = VoiceCrypto::new(&key, CryptoMode::AeadXChaCha20Poly1305Rtpsize);
        let mut packet = sender
            .encrypt(12, 4800, 0x9988_7766, None, b"voice-frame")
            .unwrap();
        assert_eq!(receiver.decrypt(&packet).unwrap(), b"voice-frame");
        // Tampering with RTP sequence number (part of AAD) must fail AEAD verification.
        packet[2] ^= 0x01;
        assert!(receiver.decrypt(&packet).is_err());
    }

    #[test]
    fn header_has_expected_shape() {
        let h = build_header(1, 2, 3, None);
        assert_eq!(h.len(), 12);
        assert_eq!(h[0], 0x80);
        assert_eq!(h[1], PAYLOAD_TYPE);
        let h = build_header(1, 2, 3, Some(10));
        assert_eq!(h.len(), 20);
        assert_eq!(h[0] & 0x10, 0x10);
        assert_eq!(&h[12..14], &EXT_PROFILE);
    }

    #[test]
    fn tampered_packet_fails() {
        let key = [1u8; 32];
        let mut sender = VoiceCrypto::new(&key, CryptoMode::Normal);
        let receiver = VoiceCrypto::new(&key, CryptoMode::Normal);
        let mut packet = sender.encrypt(1, 960, 42, None, b"hello voice").unwrap();
        let last = packet.len() - 1;
        packet[last] ^= 0xFF;
        assert!(receiver.decrypt(&packet).is_err(), "poly1305 tag must fail");
    }

    #[test]
    fn encrypt_into_reuses_buffers_across_packets() {
        let key = [3u8; 32];
        for mode in [
            CryptoMode::AeadXChaCha20Poly1305Rtpsize,
            CryptoMode::Normal,
            CryptoMode::Lite,
            CryptoMode::Suffix,
            CryptoMode::Plain,
        ] {
            let mut sender = VoiceCrypto::new(&key, mode);
            let receiver = VoiceCrypto::new(&key, mode);
            let mut out = Vec::with_capacity(512);
            let out_ptr = out.as_ptr();
            let scratch_ptr = sender.scratch.as_ptr();
            for seq in 0..10u16 {
                sender
                    .encrypt_into(
                        seq,
                        seq as u32 * 960,
                        0x1234,
                        Some(8),
                        b"voice-frame",
                        &mut out,
                    )
                    .unwrap();
                assert_eq!(out.as_ptr(), out_ptr);
                assert_eq!(sender.scratch.as_ptr(), scratch_ptr);
                assert_eq!(receiver.decrypt(&out).unwrap(), b"voice-frame");
            }
        }
    }
}
