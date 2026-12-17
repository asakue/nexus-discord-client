//! Dedicated background audio worker thread.
//!
//! Keeps 20 ms voice framing, DSP, encoding/decoding, and CPAL device I/O off
//! the UI thread so frame hiccups or modal dialogs never stall voice packets.

use crate::dsp::{DspConfig, FrameStats};
use crate::engine::{AudioEngine, EngineConfig};
use crate::jitter::JitterStats;
use crate::transport::TransportStats;
use nexus_core::voice::VoiceSession;
use parking_lot::Mutex;
use std::sync::mpsc::{self, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Read-only snapshot published by the audio thread for the UI.
#[derive(Debug, Clone)]
pub struct AudioSnapshot {
    pub last_stats: FrameStats,
    pub level_history: Vec<f32>,
    pub rx_level_db: f32,
    pub transport_stats: TransportStats,
    pub jitter_stats: JitterStats,
    pub frames_sent: u64,
    pub rtp_packets_in: u64,
    pub mic_name: Option<String>,
    pub speaker_name: Option<String>,
    pub codec_name: &'static str,
    pub is_running: bool,
    pub in_voice: bool,
    pub volume: f32,
    pub eq_curve: Vec<(f32, f32)>,
}

impl Default for AudioSnapshot {
    fn default() -> Self {
        AudioSnapshot {
            last_stats: FrameStats::default(),
            level_history: vec![-100.0; 96],
            rx_level_db: -100.0,
            transport_stats: TransportStats::default(),
            jitter_stats: JitterStats::default(),
            frames_sent: 0,
            rtp_packets_in: 0,
            mic_name: None,
            speaker_name: None,
            codec_name: "pcm-s16le",
            is_running: false,
            in_voice: false,
            volume: 1.0,
            eq_curve: Vec::new(),
        }
    }
}

enum AudioCmd {
    SelectInput(Option<String>),
    SelectOutput(Option<String>),
    SetDsp(DspConfig),
    SetVolume(f32),
    SetMuted(bool),
    SetDeafened(bool),
    SetPtt(bool, bool),
    SetMonitor(bool),
    ConnectVoice(Box<VoiceSession>),
    DisconnectVoice,
    Shutdown,
}

/// Handle to the dedicated background audio worker thread.
pub struct AudioHandle {
    tx: Sender<AudioCmd>,
    snapshot: Arc<Mutex<AudioSnapshot>>,
    thread: Option<JoinHandle<()>>,
}

impl AudioHandle {
    pub fn spawn(config: EngineConfig) -> Self {
        let (tx, rx) = mpsc::channel::<AudioCmd>();
        let snapshot = Arc::new(Mutex::new(AudioSnapshot {
            volume: config.volume,
            ..Default::default()
        }));
        let snap_ref = snapshot.clone();

        let thread = std::thread::Builder::new()
            .name("nexus-audio".into())
            .spawn(move || {
                let mut engine = AudioEngine::new(config);
                if let Err(e) = engine.start() {
                    tracing::warn!(%e, "audio devices are not available yet");
                }
                let mut monitor = false;
                let mut eq_dirty = true;
                let mut cached_curve = compute_eq_curve(&engine);
                let mut last_retry = Instant::now();

                loop {
                    let mut quit = false;
                    while let Ok(cmd) = rx.try_recv() {
                        match cmd {
                            AudioCmd::SelectInput(name) => {
                                if let Err(e) = engine.select_input(name) {
                                    tracing::warn!(%e, "could not switch input device");
                                }
                            }
                            AudioCmd::SelectOutput(name) => {
                                if let Err(e) = engine.select_output(name) {
                                    tracing::warn!(%e, "could not switch output device");
                                }
                            }
                            AudioCmd::SetDsp(dsp) => {
                                engine.set_dsp(dsp);
                                eq_dirty = true;
                            }
                            AudioCmd::SetVolume(vol) => engine.set_volume(vol),
                            AudioCmd::SetMuted(muted) => engine.set_muted(muted),
                            AudioCmd::SetDeafened(deafened) => engine.set_deafened(deafened),
                            AudioCmd::SetPtt(enabled, active) => engine.set_ptt(enabled, active),
                            AudioCmd::SetMonitor(active) => monitor = active,
                            AudioCmd::ConnectVoice(session) => {
                                if let Err(e) = engine.connect_voice(*session) {
                                    tracing::warn!(%e, "voice transport connect failed");
                                }
                            }
                            AudioCmd::DisconnectVoice => engine.disconnect_voice(),
                            AudioCmd::Shutdown => {
                                quit = true;
                                break;
                            }
                        }
                    }
                    if quit {
                        break;
                    }

                    if !engine.is_running() && last_retry.elapsed() > Duration::from_secs(5) {
                        last_retry = Instant::now();
                        if let Err(e) = engine.start() {
                            tracing::debug!(%e, "audio devices still unavailable");
                        }
                    }

                    let active = engine.in_voice() || monitor;
                    if active {
                        engine.tick();
                    } else {
                        engine.drain_idle();
                    }

                    if eq_dirty {
                        cached_curve = compute_eq_curve(&engine);
                        eq_dirty = false;
                    }

                    {
                        let mut s = snap_ref.lock();
                        s.last_stats = engine.last_stats();
                        s.level_history = engine.level_history();
                        s.rx_level_db = engine.rx_level_db();
                        s.transport_stats = engine.transport_stats();
                        s.jitter_stats = engine.jitter_stats();
                        s.frames_sent = engine.frames_sent();
                        s.rtp_packets_in = engine.rtp_packets_in();
                        s.mic_name = engine.mic_name().map(str::to_string);
                        s.speaker_name = engine.speaker_name().map(str::to_string);
                        s.codec_name = engine.codec_name();
                        s.is_running = engine.is_running();
                        s.in_voice = engine.in_voice();
                        s.volume = engine.config.volume;
                        s.eq_curve = cached_curve.clone();
                    }

                    let sleep_ms = if active { 10 } else { 80 };
                    std::thread::sleep(Duration::from_millis(sleep_ms));
                }

                engine.disconnect_voice();
                engine.stop();
            })
            .ok();

        AudioHandle {
            tx,
            snapshot,
            thread,
        }
    }

    pub fn snapshot(&self) -> AudioSnapshot {
        self.snapshot.lock().clone()
    }

    pub fn select_input(&self, name: Option<String>) {
        let _ = self.tx.send(AudioCmd::SelectInput(name));
    }

    pub fn select_output(&self, name: Option<String>) {
        let _ = self.tx.send(AudioCmd::SelectOutput(name));
    }

    pub fn set_dsp(&self, dsp: DspConfig) {
        let _ = self.tx.send(AudioCmd::SetDsp(dsp));
    }

    pub fn set_volume(&self, volume: f32) {
        let _ = self.tx.send(AudioCmd::SetVolume(volume));
    }

    pub fn set_muted(&self, muted: bool) {
        let _ = self.tx.send(AudioCmd::SetMuted(muted));
    }

    pub fn set_deafened(&self, deafened: bool) {
        let _ = self.tx.send(AudioCmd::SetDeafened(deafened));
    }

    pub fn set_ptt(&self, enabled: bool, active: bool) {
        let _ = self.tx.send(AudioCmd::SetPtt(enabled, active));
    }

    pub fn set_monitor(&self, monitor: bool) {
        let _ = self.tx.send(AudioCmd::SetMonitor(monitor));
    }

    pub fn connect_voice(&self, session: VoiceSession) {
        let _ = self.tx.send(AudioCmd::ConnectVoice(Box::new(session)));
    }

    pub fn disconnect_voice(&self) {
        let _ = self.tx.send(AudioCmd::DisconnectVoice);
    }
}

impl Drop for AudioHandle {
    fn drop(&mut self) {
        let _ = self.tx.send(AudioCmd::Shutdown);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

fn compute_eq_curve(engine: &AudioEngine) -> Vec<(f32, f32)> {
    const N: usize = 96;
    let proc = engine.processor();
    (0..N)
        .map(|i| {
            let t = i as f32 / (N - 1) as f32;
            let hz = 20.0 * (20_000.0f32 / 20.0).powf(t);
            let db = proc.eq_response_db(hz).clamp(-18.0, 18.0);
            (hz, db)
        })
        .collect()
}
