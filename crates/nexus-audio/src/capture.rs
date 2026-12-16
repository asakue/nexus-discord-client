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
#[derive(Default)]
pub struct CaptureShared {
    ring: Mutex<VecDeque<f32>>,
    peak_bits: AtomicU32,
    overruns: AtomicU64,
    captured: AtomicU64,
    paused: AtomicBool,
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
        out.reserve(n);
        for _ in 0..n {
            if let Some(s) = ring.pop_front() {
                out.push(s);
            }
        }
        n
    }

    pub fn buffered(&self) -> usize {
        self.ring.lock().len()
    }

    fn push_frame(&self, samples: &[f32]) {
        if self.paused.load(Ordering::Relaxed) {
            return;
        }
        let mut peak = 0f32;
        let mut ring = self.ring.lock();
        // Keep at most ~2 seconds so a stalled consumer cannot grow memory.
        const MAX: usize = 96_000;
        for s in samples {
            peak = peak.max(s.abs());
            if ring.len() >= MAX {
                ring.pop_front();
                self.overruns.fetch_add(1, Ordering::Relaxed);
            }
            ring.push_back(*s);
        }
        self.captured
            .fetch_add(samples.len() as u64, Ordering::Relaxed);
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
                    move |data: &[f32], _| shared.push_frame(&downmix(data, channels)),
                    err_fn,
                    None,
                )
            }
            cpal::SampleFormat::I16 => {
                let shared = shared.clone();
                device.build_input_stream(
                    &config,
                    move |data: &[i16], _| {
                        let f: Vec<f32> = data.iter().map(|s| *s as f32 / 32768.0).collect();
                        shared.push_frame(&downmix(&f, channels));
                    },
                    err_fn,
                    None,
                )
            }
            cpal::SampleFormat::U16 => {
                let shared = shared.clone();
                device.build_input_stream(
                    &config,
                    move |data: &[u16], _| {
                        let f: Vec<f32> = data
                            .iter()
                            .map(|s| (*s as f32 - 32768.0) / 32768.0)
                            .collect();
                        shared.push_frame(&downmix(&f, channels));
                    },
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

/// Average all channels down to mono.
fn downmix(data: &[f32], channels: u16) -> Vec<f32> {
    if channels <= 1 {
        return data.to_vec();
    }
    let ch = channels as usize;
    let mut out = Vec::with_capacity(data.len() / ch);
    for frame in data.chunks_exact(ch) {
        out.push(frame.iter().sum::<f32>() / ch as f32);
    }
    out
}
