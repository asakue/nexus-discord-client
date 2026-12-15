//! The audio engine: capture -> DSP -> codec -> RTP on the way out, and
//! RTP -> jitter buffer -> codec -> resample -> speakers on the way in.

use crate::capture::{self, CaptureShared, Microphone};
use crate::codec::{self, AudioCodec, FRAME_SAMPLES};
use crate::dsp::resample::Resampler;
use crate::dsp::{DspConfig, FrameStats, VoiceProcessor};
use crate::jitter::JitterBuffer;
use crate::playback::{self, Player};
use crate::rtp::VoiceCrypto;
use crate::transport::{TransportStats, VoiceTransport};
use crate::{AudioError, Result};
use nexus_core::voice::{VoiceEncryptionMode, VoiceSession};
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tracing::{info, warn};

#[derive(Debug, Clone)]
pub struct EngineConfig {
    pub input_device: Option<String>,
    pub output_device: Option<String>,
    pub dsp: DspConfig,
    pub volume: f32,
    pub muted: bool,
    pub deafened: bool,
    pub push_to_talk: bool,
    /// Jitter buffer depth in 20 ms packets.
    pub jitter_target: usize,
    /// Send Discord's audio-level RTP extension (used for speaking rings).
    pub audio_level_ext: bool,
}

impl Default for EngineConfig {
    fn default() -> Self {
        EngineConfig {
            input_device: None,
            output_device: None,
            dsp: DspConfig::default(),
            volume: 1.0,
            muted: false,
            deafened: false,
            push_to_talk: false,
            jitter_target: 2,
            audio_level_ext: true,
        }
    }
}

/// One received RTP packet, already decrypted.
type Inbound = (u16, u32, Vec<u8>);

/// Background thread that owns the receive half of the voice socket.
pub struct Receiver {
    rx: mpsc::Receiver<Inbound>,
    stop: Arc<AtomicBool>,
    packets: Arc<AtomicU64>,
    handle: Option<JoinHandle<()>>,
}

impl Receiver {
    fn spawn(socket: std::net::UdpSocket, key: [u8; 32], mode: VoiceEncryptionMode, own_ssrc: u32) -> Self {
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let packets = Arc::new(AtomicU64::new(0));
        let stop_flag = stop.clone();
        let counter = packets.clone();
        let socket = Arc::new(socket);
        let crypto = VoiceCrypto::new(
            &key,
            match mode {
                VoiceEncryptionMode::Xsalsa20Poly1305 => crate::rtp::CryptoMode::Normal,
                VoiceEncryptionMode::Xsalsa20Poly1305Lite => crate::rtp::CryptoMode::Lite,
                VoiceEncryptionMode::Xsalsa20Poly1305Suffix => crate::rtp::CryptoMode::Suffix,
                VoiceEncryptionMode::Plain => crate::rtp::CryptoMode::Plain,
            },
        );
        let _ = socket.set_read_timeout(Some(Duration::from_millis(20)));

        let handle = std::thread::Builder::new()
            .name("nexus-voice-rx".into())
            .spawn(move || {
                let mut buf = [0u8; 2048];
                while !stop_flag.load(Ordering::Relaxed) {
                    match socket.recv_from(&mut buf) {
                        Ok((len, _)) => {
                            let Some(header) = crate::rtp::RtpHeader::parse(&buf[..len]) else {
                                continue;
                            };
                            if header.ssrc == own_ssrc {
                                continue;
                            }
                            if let Ok(payload) = crypto.decrypt(&buf[..len]) {
                                counter.fetch_add(1, Ordering::Relaxed);
                                if tx.send((header.sequence, header.timestamp, payload)).is_err() {
                                    break;
                                }
                            }
                        }
                        Err(e)
                            if matches!(
                                e.kind(),
                                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                            ) => {}
                        Err(e) => {
                            warn!(%e, "voice receive socket failed");
                            break;
                        }
                    }
                }
            })
            .ok();

        Receiver {
            rx,
            stop,
            packets,
            handle,
        }
    }

    pub fn packets(&self) -> u64 {
        self.packets.load(Ordering::Relaxed)
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

/// What one `tick()` did, for the UI.
#[derive(Debug, Clone, Copy, Default)]
pub struct TickReport {
    pub frames_sent: usize,
    pub frames_played: usize,
    pub input: FrameStats,
    pub rx_level_db: f32,
}

pub struct AudioEngine {
    pub config: EngineConfig,
    mic: Option<Microphone>,
    player: Option<Player>,
    processor: VoiceProcessor,
    upsampler: Resampler,
    codec: Box<dyn AudioCodec>,
    sender: Option<VoiceTransport>,
    receiver: Option<Receiver>,
    jitter: JitterBuffer,
    fifo: Vec<f32>,
    last_stats: FrameStats,
    rx_level_db: f32,
    frames_sent: u64,
    ptt_active: bool,
    level_history: Arc<Mutex<Vec<f32>>>,
}

impl AudioEngine {
    pub fn new(config: EngineConfig) -> Self {
        let processor = VoiceProcessor::new(48_000, config.dsp.clone());
        AudioEngine {
            upsampler: Resampler::new(48_000, 48_000),
            processor,
            codec: codec::default_codec(),
            mic: None,
            player: None,
            sender: None,
            receiver: None,
            jitter: JitterBuffer::new(config.jitter_target),
            fifo: Vec::with_capacity(FRAME_SAMPLES * 4),
            last_stats: FrameStats::default(),
            rx_level_db: -100.0,
            frames_sent: 0,
            ptt_active: false,
            config,
            level_history: Arc::new(Mutex::new(vec![-100.0; 96])),
        }
    }

    pub fn codec_name(&self) -> &'static str {
        self.codec.name()
    }

    pub fn input_devices() -> Vec<capture::DeviceInfo> {
        capture::input_devices()
    }

    pub fn output_devices() -> Vec<playback::DeviceInfo> {
        playback::output_devices()
    }

    /// Open the microphone and speakers. Idempotent.
    pub fn start(&mut self) -> Result<()> {
        if self.mic.is_none() {
            let mic = Microphone::open(self.config.input_device.as_deref())?;
            info!(device = %mic.name, rate = mic.sample_rate, channels = mic.channels, "microphone opened");
            self.upsampler = Resampler::new(mic.sample_rate, 48_000);
            self.mic = Some(mic);
        }
        if self.player.is_none() {
            let player = Player::open(self.config.output_device.as_deref())?;
            info!(device = %player.name, rate = player.sample_rate, "speakers opened");
            player.set_volume(self.config.volume);
            self.player = Some(player);
        }
        Ok(())
    }

    pub fn stop(&mut self) {
        self.mic = None;
        self.player = None;
    }

    pub fn is_running(&self) -> bool {
        self.mic.is_some() && self.player.is_some()
    }

    pub fn mic_name(&self) -> Option<&str> {
        self.mic.as_ref().map(|m| m.name.as_str())
    }

    pub fn speaker_name(&self) -> Option<&str> {
        self.player.as_ref().map(|p| p.name.as_str())
    }

    /// Switch input device at runtime.
    pub fn select_input(&mut self, name: Option<String>) -> Result<()> {
        self.config.input_device = name;
        self.mic = None;
        self.start()
    }

    pub fn select_output(&mut self, name: Option<String>) -> Result<()> {
        self.config.output_device = name;
        self.player = None;
        self.start()
    }

    pub fn set_dsp(&mut self, dsp: DspConfig) {
        self.processor.set_config(dsp.clone());
        self.config.dsp = dsp;
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.config.volume = volume.clamp(0.0, 2.0);
        if let Some(p) = &self.player {
            p.set_volume(self.config.volume);
        }
    }

    pub fn set_muted(&mut self, muted: bool) {
        self.config.muted = muted;
    }

    pub fn set_deafened(&mut self, deafened: bool) {
        self.config.deafened = deafened;
        if deafened {
            if let Some(p) = &self.player {
                p.shared().clear();
            }
        }
    }

    pub fn set_ptt(&mut self, enabled: bool, active: bool) {
        self.config.push_to_talk = enabled;
        self.ptt_active = active;
    }

    pub fn mic_peak(&self) -> f32 {
        self.mic.as_ref().map(|m| m.shared.peak()).unwrap_or(0.0)
    }

    pub fn mic_shared(&self) -> Option<Arc<CaptureShared>> {
        self.mic.as_ref().map(|m| m.shared())
    }

    pub fn capture_shared(&self) -> Option<&CaptureShared> {
        None
    }

    pub fn level_history(&self) -> Vec<f32> {
        self.level_history.lock().clone()
    }

    /// Attach a negotiated voice session.
    pub fn connect_voice(&mut self, session: VoiceSession) -> Result<()> {
        let own_ssrc = session.ssrc;
        let key = session.secret_key;
        let mode = session.mode;
        let socket = session.socket.as_ref().try_clone()?;
        self.sender = Some(VoiceTransport::new(session, self.config.audio_level_ext)?);
        self.receiver = Some(Receiver::spawn(socket, key, mode, own_ssrc));
        self.jitter = JitterBuffer::new(self.config.jitter_target);
        info!(ssrc = own_ssrc, "voice transport attached");
        Ok(())
    }

    pub fn disconnect_voice(&mut self) {
        self.sender = None;
        self.receiver = None;
        self.jitter.clear();
        self.fifo.clear();
    }

    pub fn in_voice(&self) -> bool {
        self.sender.is_some()
    }

    pub fn transport_stats(&self) -> TransportStats {
        self.sender.as_ref().map(|s| s.stats()).unwrap_or_default()
    }

    pub fn jitter_stats(&self) -> crate::jitter::JitterStats {
        self.jitter.stats()
    }

    pub fn rtp_packets_in(&self) -> u64 {
        self.receiver.as_ref().map(|r| r.packets()).unwrap_or(0)
    }

    pub fn frames_sent(&self) -> u64 {
        self.frames_sent
    }

    /// Read-only access to the DSP chain (used to draw the EQ curve).
    pub fn processor(&self) -> &VoiceProcessor {
        &self.processor
    }

    pub fn last_stats(&self) -> FrameStats {
        self.last_stats
    }

    pub fn rx_level_db(&self) -> f32 {
        self.rx_level_db
    }

    /// Call from the UI thread a few dozen times per second. It does whatever
    /// work is due and returns immediately.
    /// Drain the capture ring without running the DSP chain.
    ///
    /// The client only needs the full chain (denoise, gate, AGC, EQ, encoder)
    /// while it is sending voice or drawing a level meter. Idle screens keep the
    /// ring empty here instead of paying for a filter pass every frame.
    pub fn drain_idle(&mut self) {
        if let Some(mic) = &self.mic {
            let mut raw = Vec::new();
            mic.shared.drain_into(96_000, &mut raw);
            if !raw.is_empty() {
                let peak = raw.iter().fold(0.0f32, |acc, s| acc.max(s.abs()));
                self.last_stats.input_db = 20.0 * peak.max(1e-6).log10();
                self.last_stats.peak = peak;
            }
        }
        self.fifo.clear();
    }

    pub fn tick(&mut self) -> TickReport {
        let mut report = TickReport::default();

        // ---- capture ----------------------------------------------------
        if let Some(mic) = &self.mic {
            let mut raw = Vec::with_capacity(FRAME_SAMPLES * 2);
            let want = (FRAME_SAMPLES * 8).min(96_000);
            mic.shared.drain_into(want, &mut raw);
            if !raw.is_empty() {
                if mic.sample_rate == 48_000 {
                    self.fifo.extend_from_slice(&raw);
                } else {
                    self.upsampler.process(&raw, &mut self.fifo);
                }
            }
        }

        let gate_open = !self.config.muted
            && (!self.config.push_to_talk || self.ptt_active)
            && self.sender.is_some();

        while self.fifo.len() >= FRAME_SAMPLES {
            let mut frame: Vec<f32> = self.fifo.drain(..FRAME_SAMPLES).collect();
            let stats = self.processor.process(&mut frame);
            self.last_stats = stats;
            if gate_open {
                match self.codec.encode(&frame) {
                    Ok(packet) => {
                        if let Some(sender) = &mut self.sender {
                            let level = ((stats.input_db.clamp(-80.0, 0.0) + 80.0) / 80.0 * 127.0) as u8;
                            if let Err(e) = sender.send(&packet, FRAME_SAMPLES as u32, Some(level)) {
                                warn!(%e, "failed to send a voice frame");
                            } else {
                                self.frames_sent += 1;
                                report.frames_sent += 1;
                            }
                        }
                    }
                    Err(e) => warn!(%e, "codec encode failed"),
                }
            }
        }

        // Keep the last ~2 s of the microphone level for the UI graph.
        {
            let mut hist = self.level_history.lock();
            hist.push(self.last_stats.input_db);
            if hist.len() > 96 {
                hist.remove(0);
            }
        }

        // ---- playback ---------------------------------------------------
        let mut inbound: Vec<Inbound> = Vec::new();
        if let Some(rx) = &self.receiver {
            while let Ok(packet) = rx.rx.try_recv() {
                inbound.push(packet);
            }
        }
        for (seq, _ts, payload) in inbound {
            self.jitter.push(seq, payload);
        }

        let mut decoded: Vec<f32> = Vec::new();
        let mut played = 0usize;
        while let Some((_seq, payload)) = self.jitter.pop() {
            let before = decoded.len();
            if self.codec.decode(&payload, &mut decoded).is_ok() && decoded.len() > before {
                played += 1;
            }
        }
        if !decoded.is_empty() {
            let rms = (decoded.iter().map(|s| s * s).sum::<f32>() / decoded.len() as f32).sqrt();
            self.rx_level_db = 20.0 * rms.max(1e-9).log10();
            if !self.config.deafened {
                if let Some(player) = &mut self.player {
                    player.push_pcm(&decoded);
                }
            }
        }
        report.frames_played = played;
        report.input = self.last_stats;
        report.rx_level_db = self.rx_level_db;
        report
    }

    /// Encode and transmit a raw PCM frame (used by the loopback self-test).
    pub fn send_pcm(&mut self, pcm: &[f32]) -> Result<()> {
        let packet = self.codec.encode(pcm)?;
        match &mut self.sender {
            Some(sender) => sender.send(&packet, pcm.len() as u32, None),
            None => Err(AudioError::Transport("not connected to voice".into())),
        }
    }
}

/// Wait until `deadline` has passed, used by the headless loopback test.
pub fn wait_until(deadline: Instant) {
    let now = Instant::now();
    if deadline > now {
        std::thread::sleep(deadline - now);
    }
}
