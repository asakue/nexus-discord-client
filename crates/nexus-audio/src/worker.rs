//! Dedicated background audio worker thread.
//!
//! Keeps 20 ms voice framing, DSP, encoding/decoding, and CPAL device I/O off
//! the UI thread so frame hiccups or modal dialogs never stall voice packets.

use crate::capture::DeviceInfo;
use crate::dsp::{DspConfig, FrameStats};
use crate::engine::{AudioEngine, EngineConfig};
use crate::jitter::JitterStats;
use crate::transport::TransportStats;
use nexus_core::voice::VoiceSession;
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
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
    pub devices_loaded: bool,
    pub devices_gen: u64,
    pub voice_ping_ms: u32,
    pub dave_active: bool,
    pub dave_protocol_version: u16,
    pub dave_privacy_code: Option<String>,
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
            codec_name: "opus",
            is_running: false,
            in_voice: false,
            volume: 1.0,
            eq_curve: Vec::new(),
            devices_loaded: false,
            devices_gen: 0,
            voice_ping_ms: 0,
            dave_active: false,
            dave_protocol_version: 0,
            dave_privacy_code: None,
        }
    }
}

#[derive(Default)]
struct DeviceCache {
    inputs: Vec<DeviceInfo>,
    outputs: Vec<DeviceInfo>,
    loaded: bool,
    gen: u64,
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
    RefreshDevices,
    Shutdown,
}

/// Handle to the dedicated background audio worker thread.
pub struct AudioHandle {
    tx: Sender<AudioCmd>,
    snapshot: Arc<Mutex<AudioSnapshot>>,
    devices: Arc<Mutex<DeviceCache>>,
    in_voice: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl AudioHandle {
    pub fn spawn(config: EngineConfig) -> Self {
        let (tx, rx) = mpsc::channel::<AudioCmd>();
        let snapshot = Arc::new(Mutex::new(AudioSnapshot {
            volume: config.volume,
            eq_curve: Vec::with_capacity(96),
            ..Default::default()
        }));
        let devices = Arc::new(Mutex::new(DeviceCache::default()));
        let in_voice = Arc::new(AtomicBool::new(false));

        let snap_ref = snapshot.clone();
        let devices_ref = devices.clone();
        let in_voice_ref = in_voice.clone();

        let thread = std::thread::Builder::new()
            .name("nexus-audio".into())
            .stack_size(4 * 1024 * 1024)
            .spawn(move || {
                crate::init_thread_mta();
                crate::ensure_wasapi_mta();
                let mut engine = AudioEngine::new(config);
                if let Err(e) = engine.start() {
                    tracing::warn!(%e, "audio devices are not available yet");
                }
                let mut monitor = false;
                let mut eq_dirty = true;
                let mut cached_curve = Vec::with_capacity(96);
                compute_eq_curve_into(&engine, &mut cached_curve);
                let mut last_retry = Instant::now();
                let mut next_tick = Instant::now();
                let mut pending_cmd: Option<AudioCmd> = None;

                loop {
                    let mut quit = false;
                    let mut refresh_devices = false;

                    let handle_cmd =
                        |cmd: AudioCmd,
                         engine: &mut AudioEngine,
                         monitor: &mut bool,
                         eq_dirty: &mut bool,
                         quit: &mut bool,
                         refresh_devices: &mut bool| {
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
                                    *eq_dirty = true;
                                }
                                AudioCmd::SetVolume(vol) => engine.set_volume(vol),
                                AudioCmd::SetMuted(muted) => engine.set_muted(muted),
                                AudioCmd::SetDeafened(deafened) => engine.set_deafened(deafened),
                                AudioCmd::SetPtt(enabled, active) => {
                                    engine.set_ptt(enabled, active)
                                }
                                AudioCmd::SetMonitor(active) => *monitor = active,
                                AudioCmd::ConnectVoice(session) => {
                                    if let Err(e) = engine.connect_voice(*session) {
                                        tracing::warn!(%e, "voice transport connect failed");
                                    }
                                    in_voice_ref.store(engine.in_voice(), Ordering::Release);
                                }
                                AudioCmd::DisconnectVoice => {
                                    engine.disconnect_voice();
                                    in_voice_ref.store(false, Ordering::Release);
                                }
                                AudioCmd::RefreshDevices => *refresh_devices = true,
                                AudioCmd::Shutdown => *quit = true,
                            }
                        };

                    if let Some(cmd) = pending_cmd.take() {
                        handle_cmd(
                            cmd,
                            &mut engine,
                            &mut monitor,
                            &mut eq_dirty,
                            &mut quit,
                            &mut refresh_devices,
                        );
                    }
                    while !quit {
                        match rx.try_recv() {
                            Ok(cmd) => handle_cmd(
                                cmd,
                                &mut engine,
                                &mut monitor,
                                &mut eq_dirty,
                                &mut quit,
                                &mut refresh_devices,
                            ),
                            Err(_) => break,
                        }
                    }
                    if quit {
                        break;
                    }

                    if refresh_devices {
                        let inputs = AudioEngine::input_devices();
                        let outputs = AudioEngine::output_devices();
                        let new_gen = {
                            let mut cache = devices_ref.lock();
                            cache.inputs = inputs;
                            cache.outputs = outputs;
                            cache.loaded = true;
                            cache.gen = cache.gen.wrapping_add(1);
                            cache.gen
                        };
                        let mut s = snap_ref.lock();
                        s.devices_loaded = true;
                        s.devices_gen = new_gen;
                    }

                    let now = Instant::now();
                    let active = engine.in_voice() || monitor;
                    if now >= next_tick {
                        if !engine.is_running() && last_retry.elapsed() > Duration::from_secs(5) {
                            last_retry = now;
                            if let Err(e) = engine.start() {
                                tracing::debug!(%e, "audio devices still unavailable");
                            }
                        }

                        if active {
                            engine.tick();
                        } else {
                            engine.drain_idle();
                        }

                        if eq_dirty {
                            compute_eq_curve_into(&engine, &mut cached_curve);
                        }

                        let in_voice_now = engine.in_voice();
                        in_voice_ref.store(in_voice_now, Ordering::Release);

                        {
                            let mut s = snap_ref.lock();
                            s.last_stats = engine.last_stats();
                            engine.copy_level_history_into(&mut s.level_history);
                            s.rx_level_db = engine.rx_level_db();
                            s.transport_stats = engine.transport_stats();
                            s.jitter_stats = engine.jitter_stats();
                            s.frames_sent = engine.frames_sent();
                            s.rtp_packets_in = engine.rtp_packets_in();
                            let mic_name = engine.mic_name();
                            if s.mic_name.as_deref() != mic_name {
                                s.mic_name = mic_name.map(str::to_string);
                            }
                            let speaker_name = engine.speaker_name();
                            if s.speaker_name.as_deref() != speaker_name {
                                s.speaker_name = speaker_name.map(str::to_string);
                            }
                            s.codec_name = engine.codec_name();
                            s.is_running = engine.is_running();
                            s.in_voice = in_voice_now;
                            s.volume = engine.config.volume;
                            s.voice_ping_ms = engine.voice_ping_ms();
                            let (dave_active, dave_ver, dave_code) = engine.dave_info();
                            s.dave_active = dave_active;
                            s.dave_protocol_version = dave_ver;
                            s.dave_privacy_code = dave_code;
                            if eq_dirty {
                                s.eq_curve.clear();
                                s.eq_curve.extend_from_slice(&cached_curve);
                                eq_dirty = false;
                            }
                        }

                        let step = Duration::from_millis(if active { 10 } else { 80 });
                        next_tick = now + step;
                    } else if eq_dirty {
                        compute_eq_curve_into(&engine, &mut cached_curve);
                        let mut s = snap_ref.lock();
                        s.eq_curve.clear();
                        s.eq_curve.extend_from_slice(&cached_curve);
                        eq_dirty = false;
                    }

                    let max_step = Duration::from_millis(if active { 10 } else { 80 });
                    let wait = next_tick
                        .saturating_duration_since(Instant::now())
                        .min(max_step);
                    match rx.recv_timeout(wait) {
                        Ok(cmd) => pending_cmd = Some(cmd),
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }

                in_voice_ref.store(false, Ordering::Release);
                engine.disconnect_voice();
                engine.stop();
            })
            .ok();

        AudioHandle {
            tx,
            snapshot,
            devices,
            in_voice,
            thread,
        }
    }

    pub fn snapshot(&self) -> AudioSnapshot {
        self.snapshot.lock().clone()
    }

    pub fn devices(&self) -> (Vec<DeviceInfo>, Vec<DeviceInfo>, bool, u64) {
        let cache = self.devices.lock();
        (
            cache.inputs.clone(),
            cache.outputs.clone(),
            cache.loaded,
            cache.gen,
        )
    }

    pub fn refresh_devices(&self) {
        let _ = self.tx.send(AudioCmd::RefreshDevices);
    }

    pub fn in_voice(&self) -> bool {
        self.in_voice.load(Ordering::Acquire)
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

fn compute_eq_curve_into(engine: &AudioEngine, out: &mut Vec<(f32, f32)>) {
    const N: usize = 96;
    out.clear();
    out.reserve(N);
    let proc = engine.processor();
    for i in 0..N {
        let t = i as f32 / (N - 1) as f32;
        let hz = 20.0 * (20_000.0f32 / 20.0).powf(t);
        let db = proc.eq_response_db(hz).clamp(-18.0, 18.0);
        out.push((hz, db));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_snapshot_contains_exact_contract_fields_and_no_device_vecs() {
        // Exhaustive struct construction ensures AudioSnapshot has no extra fields
        // such as Vec<DeviceInfo>, which would add per-frame clones on snapshot().
        let snap = AudioSnapshot {
            last_stats: FrameStats::default(),
            level_history: Vec::new(),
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
            devices_loaded: false,
            devices_gen: 0,
            voice_ping_ms: 0,
            dave_active: false,
            dave_protocol_version: 0,
            dave_privacy_code: None,
        };
        assert!(!snap.devices_loaded);
        assert_eq!(snap.devices_gen, 0);
        assert_eq!(
            std::mem::size_of::<AudioSnapshot>(),
            std::mem::size_of_val(&snap)
        );
    }

    #[test]
    fn handle_in_voice_and_async_refresh_devices_advance_generation() {
        let handle = AudioHandle::spawn(EngineConfig::default());
        assert!(!handle.in_voice());

        let (_, _, loaded0, gen0) = handle.devices();
        assert!(!loaded0);
        assert_eq!(gen0, 0);

        handle.refresh_devices();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut snap = handle.snapshot();
        while !snap.devices_loaded && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
            snap = handle.snapshot();
        }
        assert!(snap.devices_loaded);
        assert_eq!(snap.devices_gen, 1);

        let (_inputs, _outputs, loaded1, gen1) = handle.devices();
        assert!(loaded1);
        assert_eq!(gen1, 1);

        // Second refresh advances generation counter to 2.
        handle.refresh_devices();
        let deadline2 = Instant::now() + Duration::from_secs(5);
        while snap.devices_gen < 2 && Instant::now() < deadline2 {
            std::thread::sleep(Duration::from_millis(10));
            snap = handle.snapshot();
        }
        assert_eq!(snap.devices_gen, 2);
        let (_inputs2, _outputs2, loaded2, gen2) = handle.devices();
        assert!(loaded2);
        assert_eq!(gen2, 2);
    }
}
