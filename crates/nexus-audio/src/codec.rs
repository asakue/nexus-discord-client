//! Audio codecs. Discord voice uses 48 kHz Opus at 20 ms frames.

use crate::{AudioError, Result};

pub const SAMPLE_RATE: u32 = 48_000;
pub const FRAME_MS: u32 = 20;
pub const FRAME_SAMPLES: usize = (SAMPLE_RATE as usize * FRAME_MS as usize) / 1000; // 960

pub trait AudioCodec: Send {
    fn name(&self) -> &'static str;
    /// Mono f32 PCM at 48 kHz -> one Opus packet.
    fn encode(&mut self, pcm: &[f32]) -> Result<Vec<u8>>;
    /// One Opus packet -> mono f32 PCM at 48 kHz, appended to `out`.
    fn decode(&mut self, packet: &[u8], out: &mut Vec<f32>) -> Result<()>;
    /// Conceal one missing 20 ms frame (PLC), appended to `out`.
    fn decode_lost(&mut self, out: &mut Vec<f32>) -> Result<()> {
        out.resize(out.len() + FRAME_SAMPLES, 0.0);
        Ok(())
    }
}

#[inline]
pub fn f32_to_i16(pcm: &[f32]) -> Vec<i16> {
    pcm.iter()
        .map(|s| (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16)
        .collect()
}

#[inline]
pub fn i16_to_f32(pcm: &[i16]) -> Vec<f32> {
    pcm.iter().map(|s| *s as f32 / i16::MAX as f32).collect()
}

/// Fallback codec: raw little-endian i16. Used for loopback tests and for
/// running the whole pipeline without libopus installed.
#[derive(Default)]
pub struct PcmCodec;

impl AudioCodec for PcmCodec {
    fn name(&self) -> &'static str {
        "pcm-s16le"
    }

    fn encode(&mut self, pcm: &[f32]) -> Result<Vec<u8>> {
        let samples = f32_to_i16(pcm);
        let mut out = Vec::with_capacity(samples.len() * 2);
        for s in samples {
            out.extend_from_slice(&s.to_le_bytes());
        }
        Ok(out)
    }

    fn decode(&mut self, packet: &[u8], out: &mut Vec<f32>) -> Result<()> {
        if !packet.len().is_multiple_of(2) {
            return Err(AudioError::Codec("odd length pcm packet".into()));
        }
        out.reserve(packet.len() / 2);
        for chunk in packet.as_chunks::<2>().0 {
            let s = i16::from_le_bytes([chunk[0], chunk[1]]);
            out.push(s as f32 / i16::MAX as f32);
        }
        Ok(())
    }
}

#[cfg(feature = "opus")]
pub mod opus_backend {
    use super::*;
    use opus1::{Application, Bitrate, Channels, InbandFec, OpusDecoder, OpusEncoder, SampleRate};
    use std::num::NonZeroU32;

    pub struct OpusCodec {
        encoder: Box<OpusEncoder>,
        decoder: Box<OpusDecoder>,
        decode_buf: Vec<f32>,
        packet: Vec<u8>,
    }

    impl OpusCodec {
        pub fn new(bitrate_kbps: u32) -> Result<Self> {
            let mut encoder = Box::new(
                OpusEncoder::new(SampleRate::Hz48000, Channels::Mono, Application::Voip)
                    .map_err(|e| AudioError::Codec(format!("opus encoder: {e}")))?,
            );
            let bps = bitrate_kbps.saturating_mul(1000).clamp(6_000, 510_000);
            if let Some(nz) = NonZeroU32::new(bps) {
                encoder.set_bitrate(Bitrate::BitsPerSecond(nz));
            }
            encoder.set_inband_fec(InbandFec::On);
            let _ = encoder.set_packet_loss_perc(10);
            encoder.set_dtx(true);

            let decoder = Box::new(
                OpusDecoder::new(SampleRate::Hz48000, Channels::Mono)
                    .map_err(|e| AudioError::Codec(format!("opus decoder: {e}")))?,
            );
            Ok(OpusCodec {
                encoder,
                decoder,
                decode_buf: vec![0.0; FRAME_SAMPLES * 2],
                packet: vec![0; 1500],
            })
        }
    }

    impl AudioCodec for OpusCodec {
        fn name(&self) -> &'static str {
            "opus"
        }

        fn encode(&mut self, pcm: &[f32]) -> Result<Vec<u8>> {
            let len = self
                .encoder
                .encode(pcm, pcm.len(), &mut self.packet)
                .map_err(|e| AudioError::Codec(format!("opus encode: {e}")))?;
            Ok(self.packet[..len].to_vec())
        }

        fn decode(&mut self, packet: &[u8], out: &mut Vec<f32>) -> Result<()> {
            let max_frames = self.decode_buf.len().max(FRAME_SAMPLES);
            if self.decode_buf.len() < max_frames {
                self.decode_buf.resize(max_frames, 0.0);
            }
            let len = self
                .decoder
                .decode(packet, FRAME_SAMPLES, &mut self.decode_buf)
                .map_err(|e| AudioError::Codec(format!("opus decode: {e}")))?;
            out.extend_from_slice(&self.decode_buf[..len]);
            Ok(())
        }

        fn decode_lost(&mut self, out: &mut Vec<f32>) -> Result<()> {
            let len = self
                .decoder
                .decode(&[], FRAME_SAMPLES, &mut self.decode_buf)
                .map_err(|e| AudioError::Codec(format!("opus plc: {e}")))?;
            out.extend_from_slice(&self.decode_buf[..len]);
            Ok(())
        }
    }
}

/// Build the codec selected at compile time.
pub fn default_codec() -> Box<dyn AudioCodec> {
    #[cfg(feature = "opus")]
    {
        match opus_backend::OpusCodec::new(64) {
            Ok(c) => return Box::new(c),
            Err(e) => tracing::warn!(%e, "falling back to the pcm codec"),
        }
    }
    Box::new(PcmCodec)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pcm_codec_roundtrip_and_loss() {
        let mut codec = PcmCodec;
        let frame: Vec<f32> = (0..FRAME_SAMPLES)
            .map(|i| 0.3 * (std::f32::consts::TAU * 440.0 * i as f32 / SAMPLE_RATE as f32).sin())
            .collect();
        let pkt = codec.encode(&frame).unwrap();
        let mut out = Vec::new();
        codec.decode(&pkt, &mut out).unwrap();
        assert_eq!(out.len(), FRAME_SAMPLES);
        codec.decode_lost(&mut out).unwrap();
        assert_eq!(out.len(), FRAME_SAMPLES * 2);
    }

    #[cfg(feature = "opus")]
    #[test]
    fn opus_codec_roundtrip_and_plc() {
        let mut codec = opus_backend::OpusCodec::new(64).expect("opus init");
        assert_eq!(codec.name(), "opus");
        let tone: Vec<f32> = (0..FRAME_SAMPLES)
            .map(|i| 0.4 * (std::f32::consts::TAU * 440.0 * i as f32 / SAMPLE_RATE as f32).sin())
            .collect();
        let mut decoded = Vec::new();
        // Warm up encoder across several 20 ms frames so VoIP analysis settles.
        for _ in 0..4 {
            let pkt = codec.encode(&tone).expect("opus encode");
            assert!(!pkt.is_empty());
            decoded.clear();
            codec.decode(&pkt, &mut decoded).expect("opus decode");
            assert_eq!(decoded.len(), FRAME_SAMPLES);
        }
        let rms = (decoded.iter().map(|s| s * s).sum::<f32>() / decoded.len() as f32).sqrt();
        assert!(
            rms > 0.05,
            "expected audible decoded Opus tone, rms = {rms}"
        );
        decoded.clear();
        codec.decode_lost(&mut decoded).expect("opus plc");
        assert_eq!(decoded.len(), FRAME_SAMPLES);
    }
}
