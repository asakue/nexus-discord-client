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
    use audiopus::{coder, Application, Channels, SampleRate};

    pub struct OpusCodec {
        encoder: coder::Encoder,
        decoder: coder::Decoder,
        scratch: Vec<i16>,
        packet: Vec<u8>,
    }

    impl OpusCodec {
        pub fn new(bitrate_kbps: i32) -> Result<Self> {
            let mut encoder =
                coder::Encoder::new(SampleRate::Hz48000, Channels::Mono, Application::Voip)
                    .map_err(|e| AudioError::Codec(format!("opus encoder: {e}")))?;
            encoder
                .set_bitrate(audiopus::Bitrate::BitsPerSecond(bitrate_kbps * 1000))
                .map_err(|e| AudioError::Codec(format!("opus bitrate: {e}")))?;
            let _ = encoder.set_inband_fec(true);
            let decoder = coder::Decoder::new(SampleRate::Hz48000, Channels::Mono)
                .map_err(|e| AudioError::Codec(format!("opus decoder: {e}")))?;
            Ok(OpusCodec {
                encoder,
                decoder,
                scratch: vec![0; FRAME_SAMPLES],
                packet: vec![0; 1500],
            })
        }
    }

    impl AudioCodec for OpusCodec {
        fn name(&self) -> &'static str {
            "opus"
        }

        fn encode(&mut self, pcm: &[f32]) -> Result<Vec<u8>> {
            if self.scratch.len() < pcm.len() {
                self.scratch.resize(pcm.len(), 0);
            }
            for (dst, src) in self.scratch.iter_mut().zip(pcm.iter()) {
                *dst = (src.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
            }
            let len = self
                .encoder
                .encode(&self.scratch[..pcm.len()], &mut self.packet)
                .map_err(|e| AudioError::Codec(format!("opus encode: {e}")))?;
            Ok(self.packet[..len].to_vec())
        }

        fn decode(&mut self, packet: &[u8], out: &mut Vec<f32>) -> Result<()> {
            let len = self
                .decoder
                .decode(Some(packet), &mut self.scratch, false)
                .map_err(|e| AudioError::Codec(format!("opus decode: {e}")))?;
            out.extend(
                self.scratch[..len]
                    .iter()
                    .map(|s| *s as f32 / i16::MAX as f32),
            );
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
