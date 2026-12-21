//! The audio engine: capture -> DSP -> codec -> RTP on the way out, and
//! RTP -> jitter buffer -> codec -> resample -> speakers on the way in.

use crate::capture::{self, CaptureShared, Microphone};
use crate::codec::{self, AudioCodec, FRAME_SAMPLES};
use crate::dsp::resample::Resampler;
use crate::dsp::{DspConfig, FrameStats, VoiceProcessor};
use crate::jitter::{JitterBuffer, JitterStats};
use crate::playback::{self, Player};
use crate::rtp::VoiceCrypto;
use crate::transport::{TransportStats, VoiceTransport};
use crate::{AudioError, Result};
use nexus_core::voice::{DaveContext, VoiceEncryptionMode, VoiceSession};
use parking_lot::Mutex;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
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
type Inbound = (u32, u16, u32, Vec<u8>);

/// Background thread that owns the receive half of the voice socket.
pub struct Receiver {
    rx: mpsc::Receiver<Inbound>,
    stop: Arc<AtomicBool>,
    packets: Arc<AtomicU64>,
    received: Arc<AtomicU64>,
    decrypt_errors: Arc<AtomicU64>,
    bytes_in: Arc<AtomicU64>,
    handle: Option<JoinHandle<()>>,
}

impl Receiver {
    fn spawn(
        socket: std::net::UdpSocket,
        key: [u8; 32],
        mode: VoiceEncryptionMode,
        own_ssrc: u32,
        dave: Option<Arc<std::sync::Mutex<DaveContext>>>,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let packets = Arc::new(AtomicU64::new(0));
        let received = Arc::new(AtomicU64::new(0));
        let decrypt_errors = Arc::new(AtomicU64::new(0));
        let bytes_in = Arc::new(AtomicU64::new(0));
        let stop_flag = stop.clone();
        let counter = packets.clone();
        let rx_counter = received.clone();
        let err_counter = decrypt_errors.clone();
        let bytes_counter = bytes_in.clone();
        let socket = Arc::new(socket);
        let crypto = VoiceCrypto::new(
            &key,
            match mode {
                VoiceEncryptionMode::AeadXChaCha20Poly1305Rtpsize => {
                    crate::rtp::CryptoMode::AeadXChaCha20Poly1305Rtpsize
                }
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
                            rx_counter.fetch_add(1, Ordering::Relaxed);
                            bytes_counter.fetch_add(len as u64, Ordering::Relaxed);
                            let Some(header) = crate::rtp::RtpHeader::parse(&buf[..len]) else {
                                continue;
                            };
                            if header.ssrc == own_ssrc {
                                continue;
                            }
                            match crypto.decrypt(&buf[..len]) {
                                Ok(payload) => {
                                    let decrypted = match &dave {
                                        Some(ctx) => {
                                            let Some(plain) = ctx
                                                .lock()
                                                .unwrap_or_else(|e| e.into_inner())
                                                .decrypt_opus(header.ssrc, &payload)
                                            else {
                                                err_counter.fetch_add(1, Ordering::Relaxed);
                                                continue;
                                            };
                                            plain
                                        }
                                        None => payload,
                                    };
                                    counter.fetch_add(1, Ordering::Relaxed);
                                    if tx
                                        .send((
                                            header.ssrc,
                                            header.sequence,
                                            header.timestamp,
                                            decrypted,
                                        ))
                                        .is_err()
                                    {
                                        break;
                                    }
                                }
                                Err(_) => {
                                    err_counter.fetch_add(1, Ordering::Relaxed);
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
            received,
            decrypt_errors,
            bytes_in,
            handle,
        }
    }

    pub fn packets(&self) -> u64 {
        self.packets.load(Ordering::Relaxed)
    }

    pub fn received(&self) -> u64 {
        self.received.load(Ordering::Relaxed)
    }

    pub fn decrypt_errors(&self) -> u64 {
        self.decrypt_errors.load(Ordering::Relaxed)
    }

    pub fn bytes_in(&self) -> u64 {
        self.bytes_in.load(Ordering::Relaxed)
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

struct SpeakerStream {
    jitter: JitterBuffer,
    codec: Box<dyn AudioCodec>,
    last_active: Instant,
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
    dave: Option<Arc<std::sync::Mutex<DaveContext>>>,
    ping_ms: Option<Arc<AtomicU32>>,
    speakers: HashMap<u32, SpeakerStream>,
    archived_jitter: JitterStats,
    fifo: Vec<f32>,
    raw_scratch: Vec<f32>,
    frame_scratch: Vec<f32>,
    inbound_scratch: Vec<Inbound>,
    mixed_scratch: Vec<f32>,
    speaker_pcm_scratch: Vec<f32>,
    last_stats: FrameStats,
    rx_level_db: f32,
    frames_sent: u64,
    ptt_active: bool,
    level_history: Arc<Mutex<VecDeque<f32>>>,
}

impl AudioEngine {
    pub fn new(config: EngineConfig) -> Self {
        let processor = VoiceProcessor::new(48_000, config.dsp.clone());
        let mut hist = VecDeque::with_capacity(96);
        hist.resize(96, -100.0);
        AudioEngine {
            upsampler: Resampler::new(48_000, 48_000),
            processor,
            codec: codec::default_codec(),
            mic: None,
            player: None,
            sender: None,
            receiver: None,
            dave: None,
            ping_ms: None,
            speakers: HashMap::new(),
            archived_jitter: JitterStats::default(),
            fifo: Vec::with_capacity(FRAME_SAMPLES * 4),
            raw_scratch: Vec::with_capacity(FRAME_SAMPLES * 8),
            frame_scratch: vec![0.0; FRAME_SAMPLES],
            inbound_scratch: Vec::with_capacity(16),
            mixed_scratch: Vec::with_capacity(FRAME_SAMPLES * 2),
            speaker_pcm_scratch: Vec::with_capacity(FRAME_SAMPLES * 2),
            last_stats: FrameStats::default(),
            rx_level_db: -100.0,
            frames_sent: 0,
            ptt_active: false,
            config,
            level_history: Arc::new(Mutex::new(hist)),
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
        self.fifo.clear();
        self.upsampler.reset();
        self.processor.reset();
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
        self.mic.as_ref().map(|m| m.shared.as_ref())
    }

    pub fn level_history(&self) -> Vec<f32> {
        self.level_history.lock().iter().copied().collect()
    }

    pub fn copy_level_history_into(&self, out: &mut Vec<f32>) {
        let hist = self.level_history.lock();
        out.clear();
        let (front, back) = hist.as_slices();
        out.extend_from_slice(front);
        out.extend_from_slice(back);
    }

    /// Attach a negotiated voice session.
    pub fn connect_voice(&mut self, session: VoiceSession) -> Result<()> {
        let own_ssrc = session.ssrc;
        let key = session.secret_key;
        let mode = session.mode;
        let dave = session.dave.clone();
        let ping_ms = session.ping_ms.clone();
        let socket = session.socket.as_ref().try_clone()?;
        self.sender = Some(VoiceTransport::new(session, self.config.audio_level_ext)?);
        self.receiver = Some(Receiver::spawn(
            socket,
            key,
            mode,
            own_ssrc,
            Some(dave.clone()),
        ));
        self.dave = Some(dave);
        self.ping_ms = Some(ping_ms);
        self.speakers.clear();
        self.archived_jitter = JitterStats::default();
        info!(ssrc = own_ssrc, "voice transport attached");
        Ok(())
    }

    pub fn disconnect_voice(&mut self) {
        self.sender = None;
        self.receiver = None;
        self.dave = None;
        self.ping_ms = None;
        self.speakers.clear();
        self.fifo.clear();
    }

    pub fn voice_ping_ms(&self) -> u32 {
        self.ping_ms
            .as_ref()
            .map(|p| p.load(Ordering::Relaxed))
            .unwrap_or(0)
    }

    pub fn dave_info(&self) -> (bool, u16, Option<String>) {
        match &self.dave {
            Some(ctx) => {
                let guard = ctx.lock().unwrap_or_else(|e| e.into_inner());
                (
                    guard.is_e2ee_active(),
                    guard.protocol_version(),
                    guard.privacy_code(),
                )
            }
            None => (false, 0, None),
        }
    }

    pub fn in_voice(&self) -> bool {
        self.sender.is_some()
    }

    pub fn transport_stats(&self) -> TransportStats {
        let mut stats = self.sender.as_ref().map(|s| s.stats()).unwrap_or_default();
        if let Some(rx) = &self.receiver {
            stats.received = rx.received();
            stats.decrypt_errors = rx.decrypt_errors();
            stats.bytes_in = rx.bytes_in();
        }
        stats
    }

    pub fn jitter_stats(&self) -> JitterStats {
        let mut agg = self.archived_jitter;
        agg.target = self.config.jitter_target;
        for speaker in self.speakers.values() {
            let s = speaker.jitter.stats();
            agg.received += s.received;
            agg.lost += s.lost;
            agg.late += s.late;
            agg.reordered += s.reordered;
            agg.played += s.played;
            agg.depth += s.depth;
            agg.peak_latency_packets = agg.peak_latency_packets.max(s.peak_latency_packets);
        }
        agg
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
            self.raw_scratch.clear();
            mic.shared.drain_into(96_000, &mut self.raw_scratch);
            if !self.raw_scratch.is_empty() {
                let peak = self
                    .raw_scratch
                    .iter()
                    .fold(0.0f32, |acc, s| acc.max(s.abs()));
                self.last_stats.input_db = 20.0 * peak.max(1e-6).log10();
                self.last_stats.peak = peak;
            }
        }
        self.fifo.clear();
    }

    fn drain_capture_into_fifo(&mut self, shared: &CaptureShared, sample_rate: u32) {
        const MAX_CAPTURE_BACKLOG: usize = FRAME_SAMPLES * 8;
        if shared.buffered() > MAX_CAPTURE_BACKLOG {
            shared.discard_excess(MAX_CAPTURE_BACKLOG);
        }
        self.raw_scratch.clear();
        shared.drain_into(MAX_CAPTURE_BACKLOG, &mut self.raw_scratch);
        if !self.raw_scratch.is_empty() {
            if sample_rate == 48_000 {
                self.fifo.extend_from_slice(&self.raw_scratch);
            } else {
                self.upsampler.process(&self.raw_scratch, &mut self.fifo);
            }
        }
    }

    pub fn tick(&mut self) -> TickReport {
        let mut report = TickReport::default();

        // ---- capture ----------------------------------------------------
        if let Some(mic) = &self.mic {
            let shared = mic.shared.clone();
            let rate = mic.sample_rate;
            self.drain_capture_into_fifo(&shared, rate);
        }

        let gate_open = !self.config.muted
            && (!self.config.push_to_talk || self.ptt_active)
            && self.sender.is_some();

        let mut pos = 0usize;
        while pos + FRAME_SAMPLES <= self.fifo.len() {
            self.frame_scratch
                .copy_from_slice(&self.fifo[pos..pos + FRAME_SAMPLES]);
            pos += FRAME_SAMPLES;
            let stats = self.processor.process(&mut self.frame_scratch);
            self.last_stats = stats;
            if gate_open {
                match self.codec.encode(&self.frame_scratch) {
                    Ok(packet) => {
                        let wire_packet = match &self.dave {
                            Some(ctx) => ctx
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .encrypt_opus(&packet),
                            None => packet,
                        };
                        if let Some(sender) = &mut self.sender {
                            let level =
                                ((stats.input_db.clamp(-80.0, 0.0) + 80.0) / 80.0 * 127.0) as u8;
                            if let Err(e) =
                                sender.send(&wire_packet, FRAME_SAMPLES as u32, Some(level))
                            {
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
        if pos > 0 {
            self.fifo.drain(..pos);
        }

        // Keep the last ~2 s of the microphone level for the UI graph.
        {
            let mut hist = self.level_history.lock();
            hist.push_back(self.last_stats.input_db);
            if hist.len() > 96 {
                hist.pop_front();
            }
        }

        // ---- playback (multi-speaker mix by SSRC) -----------------------
        self.inbound_scratch.clear();
        if let Some(rx) = &self.receiver {
            while let Ok(packet) = rx.rx.try_recv() {
                self.inbound_scratch.push(packet);
            }
        }
        let jitter_target = self.config.jitter_target;
        let now = Instant::now();
        for (ssrc, seq, _ts, payload) in self.inbound_scratch.drain(..) {
            let stream = self.speakers.entry(ssrc).or_insert_with(|| SpeakerStream {
                jitter: JitterBuffer::new(jitter_target),
                codec: codec::default_codec(),
                last_active: now,
            });
            stream.last_active = now;
            stream.jitter.push(seq, payload);
        }

        // Evict speakers silent for > 30s and preserve their stats.
        self.speakers.retain(|_, speaker| {
            if speaker.last_active.elapsed() < Duration::from_secs(30) {
                true
            } else {
                let s = speaker.jitter.stats();
                self.archived_jitter.received += s.received;
                self.archived_jitter.lost += s.lost;
                self.archived_jitter.late += s.late;
                self.archived_jitter.reordered += s.reordered;
                self.archived_jitter.played += s.played;
                false
            }
        });

        self.mixed_scratch.clear();
        let mut played = 0usize;
        for speaker in self.speakers.values_mut() {
            self.speaker_pcm_scratch.clear();
            while let Some((_seq, payload)) = speaker.jitter.pop() {
                let before = self.speaker_pcm_scratch.len();
                if speaker
                    .codec
                    .decode(&payload, &mut self.speaker_pcm_scratch)
                    .is_ok()
                    && self.speaker_pcm_scratch.len() > before
                {
                    played += 1;
                }
            }
            if !self.speaker_pcm_scratch.is_empty() {
                if self.mixed_scratch.len() < self.speaker_pcm_scratch.len() {
                    self.mixed_scratch
                        .resize(self.speaker_pcm_scratch.len(), 0.0);
                }
                for (dst, src) in self
                    .mixed_scratch
                    .iter_mut()
                    .zip(self.speaker_pcm_scratch.iter())
                {
                    *dst = (*dst + *src).clamp(-1.0, 1.0);
                }
            }
        }
        if !self.mixed_scratch.is_empty() {
            let rms = (self.mixed_scratch.iter().map(|s| s * s).sum::<f32>()
                / self.mixed_scratch.len() as f32)
                .sqrt();
            self.rx_level_db = 20.0 * rms.max(1e-9).log10();
            if !self.config.deafened {
                if let Some(player) = &mut self.player {
                    player.push_pcm(&self.mixed_scratch);
                }
            }
        } else {
            self.rx_level_db = -100.0;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rtp::CryptoMode;

    #[test]
    fn select_input_resets_fifo_upsampler_and_processor() {
        let mut engine = AudioEngine::new(EngineConfig::default());
        engine.fifo.extend_from_slice(&[0.5; 400]);

        // Prime upsampler (44.1k -> 48k) with buffered partial input.
        engine.upsampler = Resampler::new(44_100, 48_000);
        let mut tmp = Vec::new();
        engine.upsampler.process(&[0.25; 100], &mut tmp);

        // Prime processor state with a loud frame so AGC/VAD/denoiser state diverges from fresh.
        let mut loud = vec![0.4f32; FRAME_SAMPLES];
        for _ in 0..10 {
            engine.processor.process(&mut loud);
        }

        // Switching input (whether falling back to default device or failing in headless CI)
        // must clear fifo and leave upsampler without stale buffered samples.
        let _ = engine.select_input(Some("__nonexistent_test_device__".into()));
        assert!(engine.fifo.is_empty());

        let mut fresh_rs = Resampler::new(engine.upsampler.from_rate(), 48_000);
        let mut expected = Vec::new();
        fresh_rs.process(&[0.5; 32], &mut expected);
        tmp.clear();
        engine.upsampler.process(&[0.5; 32], &mut tmp);
        assert_eq!(tmp, expected);

        // Processor output on an identical frame should match a freshly constructed processor.
        let mut probe_a = vec![0.1f32; FRAME_SAMPLES];
        let mut probe_b = probe_a.clone();
        let mut fresh = VoiceProcessor::new(48_000, engine.config.dsp.clone());
        let stats_a = engine.processor.process(&mut probe_a);
        let stats_b = fresh.process(&mut probe_b);
        assert!((stats_a.gain_db - stats_b.gain_db).abs() < 1e-5);
        assert!((stats_a.noise_db - stats_b.noise_db).abs() < 1e-5);
    }

    #[test]
    fn tick_caps_capture_backlog_and_reuses_scratch() {
        let mut engine = AudioEngine::new(EngineConfig::default());
        let shared = CaptureShared::default();

        // Push 20 frames of stale audio; marker 0.9 at the tail identifies newest samples.
        let mut stale = vec![0.1f32; FRAME_SAMPLES * 12];
        let recent = vec![0.9f32; FRAME_SAMPLES * 8];
        stale.extend_from_slice(&recent);
        shared.push_f32(&stale, 1);
        assert_eq!(shared.buffered(), FRAME_SAMPLES * 20);

        let raw_ptr = engine.raw_scratch.as_ptr();
        engine.drain_capture_into_fifo(&shared, 48_000);

        // Excess beyond FRAME_SAMPLES * 8 must be discarded, leaving only the newest 8 frames.
        assert_eq!(shared.buffered(), 0);
        assert_eq!(engine.fifo.len(), FRAME_SAMPLES * 8);
        assert!(engine.fifo.iter().all(|&s| (s - 0.9).abs() < 1e-6));
        assert_eq!(engine.raw_scratch.as_ptr(), raw_ptr);
    }

    #[test]
    fn rx_level_db_decays_to_silence_when_mixed_is_empty() {
        let mut engine = AudioEngine::new(EngineConfig::default());
        let mut pcm_codec = codec::PcmCodec;
        let tone: Vec<f32> = (0..FRAME_SAMPLES)
            .map(|i| 0.5 * (std::f32::consts::TAU * 440.0 * i as f32 / 48_000.0).sin())
            .collect();
        let pkt = pcm_codec.encode(&tone).unwrap();

        let mut jitter = JitterBuffer::new(0);
        jitter.push(1, pkt);
        engine.speakers.insert(
            42,
            SpeakerStream {
                jitter,
                codec: Box::new(codec::PcmCodec),
                last_active: Instant::now(),
            },
        );

        let report1 = engine.tick();
        assert_eq!(report1.frames_played, 1);
        assert!(
            report1.rx_level_db > -30.0,
            "expected audible rx_level_db, got {}",
            report1.rx_level_db
        );

        // Next tick has no inbound audio -> mixed is empty -> rx_level_db resets to -100.0.
        let report2 = engine.tick();
        assert_eq!(report2.frames_played, 0);
        assert_eq!(report2.rx_level_db, -100.0);
        assert_eq!(engine.rx_level_db(), -100.0);
    }

    #[test]
    fn receiver_updates_transport_stats_counters() {
        let key = [7u8; 32];
        let rx_sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let rx_addr = rx_sock.local_addr().unwrap();
        let tx_sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();

        let mut engine = AudioEngine::new(EngineConfig::default());
        engine.receiver = Some(Receiver::spawn(
            rx_sock,
            key,
            VoiceEncryptionMode::Xsalsa20Poly1305,
            9999,
            None,
        ));

        let mut sender_crypto = VoiceCrypto::new(&key, CryptoMode::Normal);
        let valid_pkt = sender_crypto.encrypt(1, 960, 1234, None, b"hi").unwrap();
        let mut bad_pkt = valid_pkt.clone();
        let last = bad_pkt.len() - 1;
        bad_pkt[last] ^= 0xFF;

        tx_sock.send_to(&valid_pkt, rx_addr).unwrap();
        tx_sock.send_to(&bad_pkt, rx_addr).unwrap();

        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            let stats = engine.transport_stats();
            if stats.received >= 2 && stats.decrypt_errors >= 1 {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }

        let stats = engine.transport_stats();
        assert_eq!(stats.received, 2);
        assert_eq!(stats.decrypt_errors, 1);
        assert_eq!(stats.bytes_in, (valid_pkt.len() + bad_pkt.len()) as u64);
        assert_eq!(engine.rtp_packets_in(), 1);
    }
}
