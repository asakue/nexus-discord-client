//! Dynamics: noise gate, automatic gain control and a peak limiter.

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct GateParams {
    pub enabled: bool,
    /// Gate opens above this level.
    pub threshold_db: f32,
    /// Extra margin between open and close (prevents chatter).
    pub hysteresis_db: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    /// Keep the gate open at least this long after speech stops.
    pub hold_ms: f32,
    /// Attenuation applied while closed (negative gain).
    pub closed_attenuation_db: f32,
}

impl Default for GateParams {
    fn default() -> Self {
        GateParams {
            enabled: true,
            threshold_db: -45.0,
            hysteresis_db: 6.0,
            attack_ms: 4.0,
            release_ms: 120.0,
            hold_ms: 150.0,
            closed_attenuation_db: -200.0,
        }
    }
}

/// Envelope-following gate with hysteresis and hold timing.
pub struct NoiseGate {
    params: GateParams,
    sample_rate: f32,
    envelope: f32,
    gain: f32,
    open: bool,
    hold_counter: f32,
    attack_coeff: f32,
    release_coeff: f32,
    env_coeff: f32,
}

impl NoiseGate {
    pub fn new(sample_rate: u32, params: GateParams) -> Self {
        let mut g = NoiseGate {
            params,
            sample_rate: sample_rate as f32,
            envelope: 0.0,
            gain: 0.0,
            open: false,
            hold_counter: 0.0,
            attack_coeff: 0.0,
            release_coeff: 0.0,
            env_coeff: 0.0,
        };
        g.recompute();
        g
    }

    pub fn set_params(&mut self, params: GateParams) {
        self.params = params;
        self.recompute();
    }

    fn recompute(&mut self) {
        let sr = self.sample_rate.max(1.0);
        self.attack_coeff = (-1000.0 / (self.params.attack_ms.max(0.1) * sr / 1000.0)).exp();
        self.release_coeff = (-1000.0 / (self.params.release_ms.max(1.0) * sr / 1000.0)).exp();
        // 1 ms RMS-style envelope follower.
        self.env_coeff = (-1000.0f32 / (1.0 * sr / 1000.0)).exp();
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn gain(&self) -> f32 {
        self.gain
    }

    pub fn process(&mut self, buf: &mut [f32]) {
        if !self.params.enabled {
            self.gain = 1.0;
            return;
        }
        let open_threshold = 10f32.powf(self.params.threshold_db / 20.0);
        let close_threshold = 10f32.powf((self.params.threshold_db - self.params.hysteresis_db) / 20.0);
        let hold_samples = self.params.hold_ms * self.sample_rate / 1000.0;
        let closed_gain = 10f32.powf(self.params.closed_attenuation_db.clamp(-200.0, 0.0) / 20.0);
        let target_open = 1.0f32;

        for s in buf.iter_mut() {
            let rectified = s.abs();
            self.envelope = rectified + self.env_coeff * (self.envelope - rectified);

            if self.envelope > open_threshold {
                self.open = true;
                self.hold_counter = hold_samples;
            } else if self.envelope < close_threshold {
                if self.hold_counter > 0.0 {
                    self.hold_counter -= 1.0;
                } else {
                    self.open = false;
                }
            }

            let target = if self.open { target_open } else { closed_gain };
            let coeff = if target > self.gain {
                self.attack_coeff
            } else {
                self.release_coeff
            };
            self.gain = target + coeff * (self.gain - target);
            *s *= self.gain;
        }
    }

    pub fn reset(&mut self) {
        self.envelope = 0.0;
        self.gain = 0.0;
        self.open = false;
        self.hold_counter = 0.0;
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AgcParams {
    pub enabled: bool,
    /// Desired output loudness in dBFS.
    pub target_db: f32,
    pub max_gain_db: f32,
    pub min_gain_db: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    pub limiter_ceiling_db: f32,
}

impl Default for AgcParams {
    fn default() -> Self {
        AgcParams {
            enabled: true,
            target_db: -18.0,
            max_gain_db: 24.0,
            min_gain_db: -12.0,
            attack_ms: 8.0,
            release_ms: 320.0,
            limiter_ceiling_db: -1.0,
        }
    }
}

/// Voice-activity-aware AGC followed by a lookahead-free peak limiter.
pub struct Agc {
    params: AgcParams,
    sample_rate: f32,
    gain_db: f32,
    level_db: f32,
    attack_coeff: f32,
    release_coeff: f32,
    limiter_gain: f32,
    limiter_release: f32,
    limiter_attack: f32,
}

impl Agc {
    pub fn new(sample_rate: u32, params: AgcParams) -> Self {
        let mut a = Agc {
            params,
            sample_rate: sample_rate as f32,
            gain_db: 0.0,
            level_db: -90.0,
            attack_coeff: 0.0,
            release_coeff: 0.0,
            limiter_gain: 1.0,
            limiter_release: 0.0,
            limiter_attack: 0.0,
        };
        a.recompute();
        a
    }

    pub fn set_params(&mut self, params: AgcParams) {
        self.params = params;
        self.recompute();
    }

    fn recompute(&mut self) {
        let sr = self.sample_rate.max(1.0);
        self.attack_coeff = (-1.0 / (self.params.attack_ms.max(0.1) * sr / 1000.0)).exp();
        self.release_coeff = (-1.0 / (self.params.release_ms.max(1.0) * sr / 1000.0)).exp();
        self.limiter_attack = (-1.0 / (0.0008 * sr)).exp();
        self.limiter_release = (-1.0 / (0.080 * sr)).exp();
    }

    pub fn gain_db(&self) -> f32 {
        self.gain_db
    }

    pub fn input_level_db(&self) -> f32 {
        self.level_db
    }

    /// `speech` freezes the gain during silence so the AGC does not pump up the
    /// noise floor while nobody is talking.
    pub fn process(&mut self, buf: &mut [f32], speech: bool) {
        if buf.is_empty() {
            return;
        }
        let rms = (buf.iter().map(|s| s * s).sum::<f32>() / buf.len() as f32).sqrt();
        let frame_db = 20.0 * rms.max(1e-9).log10();
        // Only measure while somebody is talking. Measuring through a pause
        // (where the gate has muted the signal) would make the controller think
        // the voice got quiet and ratchet the gain up on every gap.
        if speech {
            self.level_db = if frame_db > self.level_db {
                0.5 * frame_db + 0.5 * self.level_db
            } else {
                0.12 * frame_db + 0.88 * self.level_db
            };
        }

        if self.params.enabled && speech {
            // Proportional controller with a smoothed target: the gain heads for
            // exactly the value that puts the level at the target, instead of
            // integrating the error (which runs away into the gain clamp).
            let target_gain = (self.params.target_db - self.level_db)
                .clamp(self.params.min_gain_db, self.params.max_gain_db);
            let frame_scale = (buf.len() as f32 / 480.0).clamp(0.5, 4.0);
            let coeff = if target_gain < self.gain_db {
                self.attack_coeff.powf(frame_scale)
            } else {
                self.release_coeff.powf(frame_scale)
            };
            self.gain_db += coeff * (target_gain - self.gain_db);
            self.gain_db = self
                .gain_db
                .clamp(self.params.min_gain_db, self.params.max_gain_db);
        }

        let linear_gain = 10f32.powf(self.gain_db / 20.0);
        let ceiling = 10f32.powf(self.params.limiter_ceiling_db / 20.0);
        for s in buf.iter_mut() {
            let mut x = *s * linear_gain;
            let peak = x.abs();
            if peak > ceiling {
                let needed = ceiling / peak.max(1e-9);
                // Instant attack, slow release: transparent on transients.
                self.limiter_gain = needed.min(self.limiter_gain);
            } else {
                self.limiter_gain =
                    self.limiter_gain + self.limiter_release * (1.0 - self.limiter_gain);
            }
            x *= self.limiter_gain;
            *s = x.clamp(-1.0, 1.0);
        }
    }

    pub fn reset(&mut self) {
        self.gain_db = 0.0;
        self.level_db = -90.0;
        self.limiter_gain = 1.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(freq: f32, amp: f32, rate: u32, n: usize) -> Vec<f32> {
        (0..n)
            .map(|i| amp * (std::f32::consts::TAU * freq * i as f32 / rate as f32).sin())
            .collect()
    }

    #[test]
    fn gate_closes_on_silence() {
        let mut gate = NoiseGate::new(48_000, GateParams::default());
        let mut quiet = vec![0.0005f32; 960];
        for _ in 0..50 {
            gate.process(&mut quiet);
        }
        assert!(!gate.is_open(), "gate must stay closed on silence");
        assert!(quiet.iter().all(|s| s.abs() < 0.001));
    }

    #[test]
    fn gate_opens_on_speech() {
        let mut gate = NoiseGate::new(48_000, GateParams::default());
        let mut loud = sine(300.0, 0.3, 48_000, 960);
        for _ in 0..10 {
            gate.process(&mut loud);
        }
        assert!(gate.is_open(), "gate must open on a loud signal");
        assert!(gate.gain() > 0.5);
    }

    #[test]
    fn agc_lifts_quiet_speech_and_limits_peaks() {
        let mut agc = Agc::new(48_000, AgcParams::default());
        // A steady -37 dBFS input must be lifted towards the -18 dBFS target.
        let quiet = sine(300.0, 0.02, 48_000, 960);
        let mut last = quiet.clone();
        for _ in 0..200 {
            let mut frame = quiet.clone();
            agc.process(&mut frame, true);
            last = frame;
        }
        let rms = (last.iter().map(|s| s * s).sum::<f32>() / last.len() as f32).sqrt();
        assert!(rms > 0.05, "agc should lift quiet speech, rms={rms}");
        assert!(
            (10.0..=24.0).contains(&agc.gain_db()),
            "gain should settle near the target, got {} dB",
            agc.gain_db()
        );

        let mut hot = sine(300.0, 4.0, 48_000, 960);
        for _ in 0..60 {
            agc.process(&mut hot, true);
        }
        assert!(
            hot.iter().all(|s| s.abs() <= 1.0),
            "limiter must keep samples in range"
        );
    }
}
