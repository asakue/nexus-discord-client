//! Speaker output through CPAL with a mixing queue fed by the decoder.

pub use crate::capture::DeviceInfo;
use crate::dsp::resample::Resampler;
use crate::{AudioError, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use parking_lot::Mutex;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;

pub fn output_devices() -> Vec<DeviceInfo> {
    crate::ensure_wasapi_mta();
    let host = cpal::default_host();
    let default_name = host
        .default_output_device()
        .and_then(|d| d.name().ok())
        .unwrap_or_default();
    match host.output_devices() {
        Ok(devices) => devices
            .filter_map(|d| d.name().ok())
            .map(|name| DeviceInfo {
                is_default: name == default_name,
                name,
            })
            .collect(),
        Err(_) => Vec::new(),
    }
}

pub struct PlaybackShared {
    queue: Mutex<VecDeque<f32>>,
    volume_bits: AtomicU32,
    underruns: AtomicU64,
    played: AtomicU64,
    peak_bits: AtomicU32,
}

impl Default for PlaybackShared {
    fn default() -> Self {
        PlaybackShared {
            queue: Mutex::new(VecDeque::with_capacity(8192)),
            volume_bits: AtomicU32::new(1.0f32.to_bits()),
            underruns: AtomicU64::new(0),
            played: AtomicU64::new(0),
            peak_bits: AtomicU32::new(0),
        }
    }
}

impl PlaybackShared {
    pub fn set_volume(&self, volume: f32) {
        self.volume_bits
            .store(volume.clamp(0.0, 2.0).to_bits(), Ordering::Relaxed);
    }

    pub fn volume(&self) -> f32 {
        f32::from_bits(self.volume_bits.load(Ordering::Relaxed))
    }

    pub fn underruns(&self) -> u64 {
        self.underruns.load(Ordering::Relaxed)
    }

    pub fn played(&self) -> u64 {
        self.played.load(Ordering::Relaxed)
    }

    pub fn queued(&self) -> usize {
        self.queue.lock().len()
    }

    pub fn push(&self, samples: &[f32]) {
        const MAX: usize = 96_000; // 2 s at 48 kHz
        if samples.is_empty() {
            return;
        }
        let mut q = self.queue.lock();
        if samples.len() >= MAX {
            q.clear();
            q.extend(samples[samples.len() - MAX..].iter().copied());
            return;
        }
        let total = q.len() + samples.len();
        if total > MAX {
            q.drain(..total - MAX);
        }
        q.extend(samples.iter().copied());
    }

    pub fn clear(&self) {
        self.queue.lock().clear();
    }

    /// Called from the audio callback: fill `out` from the queue.
    fn fill(&self, out: &mut [f32], channels: u16) {
        let vol = self.volume();
        let mut q = self.queue.lock();
        let ch = channels.max(1) as usize;
        let frames = out.len() / ch;
        let avail = frames.min(q.len());
        let mut peak = 0f32;

        if avail == 0 && frames > 0 {
            self.underruns.fetch_add(1, Ordering::Relaxed);
        }

        if avail > 0 {
            let (front, back) = q.as_slices();
            let front_n = avail.min(front.len());
            let mut idx = 0usize;
            for &raw in &front[..front_n] {
                let s = raw * vol;
                peak = peak.max(s.abs());
                for c in 0..ch {
                    out[idx * ch + c] = s;
                }
                idx += 1;
            }
            let back_n = avail - front_n;
            if back_n > 0 {
                for &raw in &back[..back_n] {
                    let s = raw * vol;
                    peak = peak.max(s.abs());
                    for c in 0..ch {
                        out[idx * ch + c] = s;
                    }
                    idx += 1;
                }
            }
            q.drain(..avail);
        }

        if avail < frames {
            out[avail * ch..frames * ch].fill(0.0);
        }

        self.played.fetch_add(frames as u64, Ordering::Relaxed);
        self.peak_bits.store(peak.to_bits(), Ordering::Relaxed);
    }

    fn fill_i16(&self, data: &mut [i16], channels: u16, scratch: &mut Vec<f32>) {
        if scratch.len() != data.len() {
            scratch.resize(data.len(), 0.0);
        }
        self.fill(scratch, channels);
        for (d, s) in data.iter_mut().zip(scratch.iter()) {
            *d = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
        }
    }

    pub fn peak(&self) -> f32 {
        f32::from_bits(self.peak_bits.load(Ordering::Relaxed))
    }
}

pub struct Player {
    pub name: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub shared: Arc<PlaybackShared>,
    /// Resamples decoded 48 kHz voice to the device rate.
    resampler: Resampler,
    scratch: Vec<f32>,
    /// Held so the stream stays alive; dropping it stops output.
    #[allow(dead_code)]
    stream: cpal::Stream,
}

impl Player {
    pub fn open(device_name: Option<&str>) -> Result<Self> {
        crate::ensure_wasapi_mta();
        let host = cpal::default_host();
        let device = match device_name {
            Some(name) if !name.is_empty() => host
                .output_devices()
                .map_err(|e| AudioError::Device(e.to_string()))?
                .find(|d| d.name().map(|n| n == name).unwrap_or(false))
                .or_else(|| host.default_output_device())
                .ok_or_else(|| AudioError::Device(format!("output device {name} not found")))?,
            _ => host
                .default_output_device()
                .ok_or_else(|| AudioError::Device("no default output device".into()))?,
        };

        let name = device.name().unwrap_or_else(|_| "speakers".into());
        let supported = device
            .default_output_config()
            .map_err(|e| AudioError::Device(format!("default output config: {e}")))?;
        let sample_format = supported.sample_format();
        let config: cpal::StreamConfig = supported.into();
        let channels = config.channels;
        let sample_rate = config.sample_rate.0;
        let shared = Arc::new(PlaybackShared::default());
        shared.set_volume(1.0);

        let err_fn = |e| tracing::warn!(error = %e, "playback stream error");

        let stream = match sample_format {
            cpal::SampleFormat::F32 => {
                let shared = shared.clone();
                device.build_output_stream(
                    &config,
                    move |data: &mut [f32], _| shared.fill(data, channels),
                    err_fn,
                    None,
                )
            }
            cpal::SampleFormat::I16 => {
                let shared = shared.clone();
                let mut scratch = vec![0f32; 4096];
                device.build_output_stream(
                    &config,
                    move |data: &mut [i16], _| shared.fill_i16(data, channels, &mut scratch),
                    err_fn,
                    None,
                )
            }
            other => {
                return Err(AudioError::Device(format!(
                    "unsupported output sample format {other:?}"
                )))
            }
        }
        .map_err(|e| AudioError::Device(format!("build output stream: {e}")))?;

        stream
            .play()
            .map_err(|e| AudioError::Device(format!("start playback: {e}")))?;

        Ok(Player {
            name,
            sample_rate,
            channels,
            shared,
            resampler: Resampler::new(48_000, sample_rate),
            scratch: Vec::with_capacity(4096),
            stream,
        })
    }

    pub fn shared(&self) -> Arc<PlaybackShared> {
        self.shared.clone()
    }

    /// Push decoded 48 kHz mono PCM; it is resampled to the device rate.
    pub fn push_pcm(&mut self, pcm: &[f32]) {
        self.scratch.clear();
        self.resampler.process(pcm, &mut self.scratch);
        self.shared.push(&self.scratch);
    }

    pub fn set_volume(&self, volume: f32) {
        self.shared.set_volume(volume);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_mixes_and_clamps() {
        let shared = PlaybackShared::default();
        shared.set_volume(1.0);
        shared.push(&[0.5, -0.5, 0.25]);
        let mut out = vec![0f32; 6]; // stereo, 3 frames
        shared.fill(&mut out, 2);
        assert_eq!(out, vec![0.5, 0.5, -0.5, -0.5, 0.25, 0.25]);
        assert_eq!(shared.underruns(), 0);

        // Empty queue must produce silence and count one underrun.
        let mut out = vec![1f32; 4];
        shared.fill(&mut out, 2);
        assert_eq!(out, vec![0.0; 4]);
        assert_eq!(shared.underruns(), 1);
    }

    #[test]
    fn volume_scales_output() {
        let shared = PlaybackShared::default();
        shared.set_volume(0.5);
        shared.push(&[1.0, 1.0]);
        let mut out = vec![0f32; 2];
        shared.fill(&mut out, 1);
        assert!((out[0] - 0.5).abs() < 1e-6);
    }

    #[test]
    fn volume_zero_mutes_output() {
        let shared = PlaybackShared::default();
        shared.set_volume(0.0);
        shared.push(&[1.0, -0.75]);
        let mut out = vec![1f32; 2];
        shared.fill(&mut out, 1);
        assert_eq!(out, vec![0.0, 0.0]);
    }

    #[test]
    fn bulk_push_caps_and_fills_across_wraparound() {
        let shared = PlaybackShared::default();
        let initial = vec![0.25f32; 8000];
        shared.push(&initial);
        let mut out = vec![0f32; 4000];
        shared.fill(&mut out, 1);
        assert_eq!(shared.queued(), 4000);

        // Push enough to wrap around and also hit MAX cap (96_000).
        let more = vec![0.5f32; 95_000];
        shared.push(&more);
        assert_eq!(shared.queued(), 96_000);

        // First 1000 samples should still be 0.25, rest 0.5.
        let mut head = vec![0f32; 1005];
        shared.fill(&mut head, 1);
        assert!(head[..1000].iter().all(|&s| (s - 0.25).abs() < 1e-6));
        assert!(head[1000..].iter().all(|&s| (s - 0.5).abs() < 1e-6));
    }

    #[test]
    fn fill_i16_reuses_scratch_without_reallocation() {
        let shared = PlaybackShared::default();
        shared.push(&[0.5, -0.5, 1.5, -1.5]);
        let mut scratch = vec![0f32; 4096];
        let initial_ptr = scratch.as_ptr();
        let initial_cap = scratch.capacity();

        let mut i16_out = vec![0i16; 8];
        shared.fill_i16(&mut i16_out, 2, &mut scratch);
        assert_eq!(scratch.as_ptr(), initial_ptr);
        assert_eq!(scratch.capacity(), initial_cap);
        assert_eq!(i16_out[0], 16383);
        assert_eq!(i16_out[1], 16383);
        assert_eq!(i16_out[2], -16383);
        assert_eq!(i16_out[4], 32767);
        assert_eq!(i16_out[6], -32767);

        // Partial fill + underrun tail
        shared.push(&[0.25]);
        let mut partial = vec![99i16; 4];
        shared.fill_i16(&mut partial, 2, &mut scratch);
        assert_eq!(partial[0], 8191);
        assert_eq!(partial[1], 8191);
        assert_eq!(partial[2], 0);
        assert_eq!(partial[3], 0);
        assert_eq!(shared.underruns(), 0);
    }
}
