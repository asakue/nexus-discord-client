//! Microphone capture through CPAL (WASAPI on Windows).

use crate::{AudioError, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use parking_lot::Mutex;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct DeviceInfo {
    pub name: String,
    pub is_default: bool,
}

pub fn input_devices() -> Vec<DeviceInfo> {
    crate::ensure_wasapi_mta();
    let host = cpal::default_host();
    let default_name = host
        .default_input_device()
        .and_then(|d| d.name().ok())
        .unwrap_or_default();
    match host.input_devices() {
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

/// Lock-free-ish shared state between the audio callback and the processor.
pub struct CaptureShared {
    ring: Mutex<VecDeque<f32>>,
    peak_bits: AtomicU32,
    overruns: AtomicU64,
    captured: AtomicU64,
    paused: AtomicBool,
}

impl Default for CaptureShared {
    fn default() -> Self {
        CaptureShared {
            ring: Mutex::new(VecDeque::with_capacity(8192)),
            peak_bits: AtomicU32::new(0),
            overruns: AtomicU64::new(0),
            captured: AtomicU64::new(0),
            paused: AtomicBool::new(false),
        }
    }
}

impl CaptureShared {
    pub fn peak(&self) -> f32 {
        f32::from_bits(self.peak_bits.load(Ordering::Relaxed))
    }

    pub fn overruns(&self) -> u64 {
        self.overruns.load(Ordering::Relaxed)
    }

    pub fn captured(&self) -> u64 {
        self.captured.load(Ordering::Relaxed)
    }

    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Relaxed);
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }

    /// Move up to `max` interleaved-free mono samples into `out`.
    pub fn drain_into(&self, max: usize, out: &mut Vec<f32>) -> usize {
        let mut ring = self.ring.lock();
        let n = max.min(ring.len());
        if n == 0 {
            return 0;
        }
        out.reserve(n);
        let (front, back) = ring.as_slices();
        let from_front = n.min(front.len());
        out.extend_from_slice(&front[..from_front]);
        let rem = n - from_front;
        if rem > 0 {
            out.extend_from_slice(&back[..rem]);
        }
        ring.drain(..n);
        n
    }

    /// Discard the oldest buffered samples so at most `max_keep` remain.
    pub fn discard_excess(&self, max_keep: usize) -> usize {
        let mut ring = self.ring.lock();
        let len = ring.len();
        if len > max_keep {
            let drop = len - max_keep;
            ring.drain(..drop);
            drop
        } else {
            0
        }
    }

    pub fn buffered(&self) -> usize {
        self.ring.lock().len()
    }

    pub fn push_f32(&self, data: &[f32], channels: u16) {
        self.push_interleaved(data, channels, |s| s);
    }

    pub fn push_i16(&self, data: &[i16], channels: u16) {
        self.push_interleaved(data, channels, |s| s as f32 / 32768.0);
    }

    pub fn push_u16(&self, data: &[u16], channels: u16) {
        self.push_interleaved(data, channels, |s| (s as f32 - 32768.0) / 32768.0);
    }

    fn push_interleaved<T: Copy>(&self, data: &[T], channels: u16, to_f32: impl Fn(T) -> f32) {
        if self.paused.load(Ordering::Relaxed) {
            return;
        }
        let ch = channels.max(1) as usize;
        let frames = if ch == 1 { data.len() } else { data.len() / ch };
        if frames == 0 {
            return;
        }

        // Keep at most ~2 seconds so a stalled consumer cannot grow memory.
        const MAX: usize = 96_000;
        let mut peak = 0f32;
        let mut ring = self.ring.lock();

        let skip_frames = if frames >= MAX {
            let dropped = ring.len() + (frames - MAX);
            ring.clear();
            if dropped > 0 {
                self.overruns.fetch_add(dropped as u64, Ordering::Relaxed);
            }
            frames - MAX
        } else {
            let total = ring.len() + frames;
            if total > MAX {
                let drop = total - MAX;
                ring.drain(..drop);
                self.overruns.fetch_add(drop as u64, Ordering::Relaxed);
            }
            0
        };

        if ch == 1 {
            for &raw in &data[skip_frames..] {
                let s = to_f32(raw);
                peak = peak.max(s.abs());
                ring.push_back(s);
            }
        } else {
            let inv_ch = 1.0 / ch as f32;
            for frame in data[skip_frames * ch..].chunks_exact(ch) {
                let mut sum = 0.0f32;
                for &raw in frame {
                    sum += to_f32(raw);
                }
                let s = sum * inv_ch;
                peak = peak.max(s.abs());
                ring.push_back(s);
            }
        }

        self.captured.fetch_add(frames as u64, Ordering::Relaxed);
        self.peak_bits.store(peak.to_bits(), Ordering::Relaxed);
    }
}

pub struct Microphone {
    pub name: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub shared: Arc<CaptureShared>,
    stream: cpal::Stream,
}

impl Microphone {
    pub fn open(device_name: Option<&str>) -> Result<Self> {
        crate::ensure_wasapi_mta();
        let host = cpal::default_host();
        let device = match device_name {
            Some(name) if !name.is_empty() => host
                .input_devices()
                .map_err(|e| AudioError::Device(e.to_string()))?
                .find(|d| d.name().map(|n| n == name).unwrap_or(false))
                .or_else(|| host.default_input_device())
                .ok_or_else(|| AudioError::Device(format!("input device {name} not found")))?,
            _ => host
                .default_input_device()
                .ok_or_else(|| AudioError::Device("no default input device".into()))?,
        };

        let name = device.name().unwrap_or_else(|_| "microphone".into());
        let supported = device
            .default_input_config()
            .map_err(|e| AudioError::Device(format!("default input config: {e}")))?;
        let sample_format = supported.sample_format();
        let config: cpal::StreamConfig = supported.into();
        let channels = config.channels;
        let sample_rate = config.sample_rate.0;
        let shared = Arc::new(CaptureShared::default());

        let err_shared = shared.clone();
        let err_fn = move |e| {
            tracing::warn!(error = %e, "capture stream error");
            err_shared.paused.store(true, Ordering::Relaxed);
        };

        let stream = match sample_format {
            cpal::SampleFormat::F32 => {
                let shared = shared.clone();
                device.build_input_stream(
                    &config,
                    move |data: &[f32], _| shared.push_f32(data, channels),
                    err_fn,
                    None,
                )
            }
            cpal::SampleFormat::I16 => {
                let shared = shared.clone();
                device.build_input_stream(
                    &config,
                    move |data: &[i16], _| shared.push_i16(data, channels),
                    err_fn,
                    None,
                )
            }
            cpal::SampleFormat::U16 => {
                let shared = shared.clone();
                device.build_input_stream(
                    &config,
                    move |data: &[u16], _| shared.push_u16(data, channels),
                    err_fn,
                    None,
                )
            }
            other => {
                return Err(AudioError::Device(format!(
                    "unsupported input sample format {other:?}"
                )))
            }
        }
        .map_err(|e| AudioError::Device(format!("build input stream: {e}")))?;

        stream
            .play()
            .map_err(|e| AudioError::Device(format!("start capture: {e}")))?;

        Ok(Microphone {
            name,
            sample_rate,
            channels,
            shared,
            stream,
        })
    }

    pub fn shared(&self) -> Arc<CaptureShared> {
        self.shared.clone()
    }

    pub fn set_paused(&self, paused: bool) {
        self.shared.set_paused(paused);
    }

    pub fn is_running(&self) -> bool {
        !self.shared.is_paused()
    }

    pub fn stop(&mut self) {
        let _ = self.stream.pause();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_downmixes_and_bulk_drains_across_wraparound() {
        let shared = CaptureShared::default();

        // Stereo f32 downmix: (0.5 + -0.1) / 2 = 0.2, (0.8 + 0.4) / 2 = 0.6
        shared.push_f32(&[0.5, -0.1, 0.8, 0.4], 2);
        // Mono i16: 16384 -> 0.5, -32768 -> -1.0
        shared.push_i16(&[16384, -32768], 1);
        // Stereo u16: (32768, 32768) -> 0.0, (49152, 49152) -> 0.5
        shared.push_u16(&[32768, 32768, 49152, 49152], 2);

        assert_eq!(shared.buffered(), 6);
        assert_eq!(shared.captured(), 6);
        assert_eq!(shared.overruns(), 0);

        let mut out = Vec::new();
        let drained = shared.drain_into(4, &mut out);
        assert_eq!(drained, 4);
        assert!((out[0] - 0.2).abs() < 1e-6);
        assert!((out[1] - 0.6).abs() < 1e-6);
        assert!((out[2] - 0.5).abs() < 1e-6);
        assert!((out[3] - (-1.0)).abs() < 1e-6);

        // Push near capacity to force VecDeque wraparound, then bulk drain.
        let batch = vec![0.25f32; 8190];
        shared.push_f32(&batch, 1);
        assert_eq!(shared.buffered(), 8192);
        out.clear();
        let drained2 = shared.drain_into(8192, &mut out);
        assert_eq!(drained2, 8192);
        assert_eq!(shared.buffered(), 0);
        assert!((out[0] - 0.0).abs() < 1e-6);
        assert!((out[1] - 0.5).abs() < 1e-6);
        assert!((out[8191] - 0.25).abs() < 1e-6);
    }

    #[test]
    fn push_caps_ring_and_tracks_overruns_and_discard_excess() {
        let shared = CaptureShared::default();
        let big = vec![0.1f32; 100_000];
        shared.push_f32(&big, 1);
        assert_eq!(shared.buffered(), 96_000);
        assert_eq!(shared.overruns(), 4_000);

        let dropped = shared.discard_excess(7_680);
        assert_eq!(dropped, 96_000 - 7_680);
        assert_eq!(shared.buffered(), 7_680);
    }
}
