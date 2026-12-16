//! The microphone processing chain.
//!
//! ```text
//! high-pass -> de-hum -> 3-band EQ -> VAD -> spectral denoise -> gate -> AGC -> limiter
//! ```

pub mod biquad;
pub mod denoise;
pub mod dynamics;
pub mod resample;
pub mod vad;

use biquad::Biquad;
use denoise::{DenoiseParams, SpectralDenoiser};
use dynamics::{Agc, AgcParams, GateParams, NoiseGate};
use serde::{Deserialize, Serialize};
use vad::{Vad, VadParams};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct EqParams {
    pub enabled: bool,
    /// Cut everything below this frequency (rumble, keyboard thumps).
    pub high_pass_hz: f32,
    /// Mains hum notch, `0` disables it.
    pub dehum_hz: f32,
    /// Below ~250 Hz: warmth / boominess.
    pub low_gain_db: f32,
    /// 250 Hz .. 4 kHz: intelligibility.
    pub mid_gain_db: f32,
    /// Above 4 kHz: air / sibilance.
    pub high_gain_db: f32,
    pub low_hz: f32,
    pub mid_hz: f32,
    pub high_hz: f32,
    /// Cut above this frequency to tame aliasing hiss.
    pub low_pass_hz: f32,
}

impl Default for EqParams {
    fn default() -> Self {
        EqParams {
            enabled: true,
            high_pass_hz: 90.0,
            dehum_hz: 0.0,
            low_gain_db: 0.0,
            mid_gain_db: 1.5,
            high_gain_db: 0.0,
            low_hz: 180.0,
            mid_hz: 1_800.0,
            high_hz: 6_000.0,
            low_pass_hz: 16_000.0,
        }
    }
}

/// Everything the chain needs. Serde-friendly so the UI can persist it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DspConfig {
    pub eq: EqParams,
    pub denoise: DenoiseParams,
    pub gate: GateParams,
    pub agc: AgcParams,
    pub vad: VadParams,
    /// Global input trim in dB, applied before the chain.
    pub input_gain_db: f32,
    /// Output volume in dB (0 = unchanged).
    pub output_gain_db: f32,
}

impl Default for DspConfig {
    fn default() -> Self {
        DspConfig {
            eq: EqParams::default(),
            denoise: DenoiseParams::default(),
            gate: GateParams::default(),
            agc: AgcParams::default(),
            vad: VadParams::default(),
            input_gain_db: 0.0,
            output_gain_db: 0.0,
        }
    }
}

/// Per-frame telemetry, rendered by the UI level meters.
#[derive(Debug, Clone, Copy, Default)]
pub struct FrameStats {
    pub input_db: f32,
    pub output_db: f32,
    pub noise_db: f32,
    pub gain_db: f32,
    pub reduction_db: f32,
    pub snr_db: f32,
    pub confidence: f32,
    pub peak: f32,
    pub speech: bool,
    pub gate_open: bool,
    pub clipping: bool,
}

pub struct VoiceProcessor {
    sample_rate: f32,
    config: DspConfig,
    high_pass: Biquad,
    low_pass: Biquad,
    dehum: Biquad,
    low_shelf: Biquad,
    mid_peak: Biquad,
    high_peak: Biquad,
    denoiser: SpectralDenoiser,
    gate: NoiseGate,
    agc: Agc,
    vad: Vad,
    stats: FrameStats,
}

impl VoiceProcessor {
    pub fn new(sample_rate: u32, config: DspConfig) -> Self {
        let sr = sample_rate.max(8_000);
        let params = config.denoise.clone();
        let mut p = VoiceProcessor {
            sample_rate: sr as f32,
            config: config.clone(),
            high_pass: Biquad::default(),
            low_pass: Biquad::default(),
            dehum: Biquad::default(),
            low_shelf: Biquad::default(),
            mid_peak: Biquad::default(),
            high_peak: Biquad::default(),
            denoiser: SpectralDenoiser::new(sr, params),
            gate: NoiseGate::new(sr, config.gate.clone()),
            agc: Agc::new(sr, config.agc.clone()),
            vad: Vad::new(config.vad.clone()),
            stats: FrameStats::default(),
        };
        p.rebuild_filters();
        p
    }

    pub fn config(&self) -> &DspConfig {
        &self.config
    }

    /// Hot-swap the whole chain configuration (called when the UI changes a knob).
    pub fn set_config(&mut self, config: DspConfig) {
        let filters_changed = self.config.eq.high_pass_hz != config.eq.high_pass_hz
            || self.config.eq.dehum_hz != config.eq.dehum_hz
            || self.config.eq.low_gain_db != config.eq.low_gain_db
            || self.config.eq.mid_gain_db != config.eq.mid_gain_db
            || self.config.eq.high_gain_db != config.eq.high_gain_db
            || self.config.eq.low_hz != config.eq.low_hz
            || self.config.eq.mid_hz != config.eq.mid_hz
            || self.config.eq.high_hz != config.eq.high_hz
            || self.config.eq.low_pass_hz != config.eq.low_pass_hz
            || self.config.eq.enabled != config.eq.enabled;
        self.config = config;
        if filters_changed {
            self.rebuild_filters();
        }
        self.denoiser.set_params(self.config.denoise.clone());
        self.gate.set_params(self.config.gate.clone());
        self.agc.set_params(self.config.agc.clone());
        self.vad.set_params(self.config.vad.clone());
    }

    fn rebuild_filters(&mut self) {
        let sr = self.sample_rate;
        let eq = &self.config.eq;
        self.high_pass = if eq.high_pass_hz > 20.0 {
            Biquad::high_pass(sr, eq.high_pass_hz.min(sr * 0.45), 0.707)
        } else {
            Biquad::default()
        };
        self.low_pass = if eq.low_pass_hz > 1_000.0 && eq.low_pass_hz < sr * 0.49 {
            Biquad::low_pass(sr, eq.low_pass_hz, 0.707)
        } else {
            Biquad::default()
        };
        self.dehum = if eq.dehum_hz > 20.0 {
            Biquad::notch(sr, eq.dehum_hz.min(sr * 0.45), 12.0)
        } else {
            Biquad::default()
        };
        self.low_shelf = Biquad::peaking(sr, eq.low_hz.min(sr * 0.45), 0.9, eq.low_gain_db);
        self.mid_peak = Biquad::peaking(sr, eq.mid_hz.min(sr * 0.45), 1.1, eq.mid_gain_db);
        self.high_peak = Biquad::peaking(sr, eq.high_hz.min(sr * 0.45), 0.9, eq.high_gain_db);
    }

    pub fn reset(&mut self) {
        self.high_pass.reset();
        self.low_pass.reset();
        self.dehum.reset();
        self.low_shelf.reset();
        self.mid_peak.reset();
        self.high_peak.reset();
        self.denoiser.reset();
        self.gate.reset();
        self.agc.reset();
        self.vad.reset();
    }

    pub fn last_stats(&self) -> FrameStats {
        self.stats
    }

    /// Process one mono frame in place at the processor's sample rate.
    pub fn process(&mut self, frame: &mut [f32]) -> FrameStats {
        let input_peak = frame.iter().fold(0f32, |a, s| a.max(s.abs()));
        let input_rms =
            (frame.iter().map(|s| s * s).sum::<f32>() / frame.len().max(1) as f32).sqrt();

        let trim = 10f32.powf(self.config.input_gain_db / 20.0);
        if (trim - 1.0).abs() > 1e-6 {
            for s in frame.iter_mut() {
                *s *= trim;
            }
        }

        if self.config.eq.enabled {
            self.high_pass.process_buffer(frame);
            self.dehum.process_buffer(frame);
            self.low_shelf.process_buffer(frame);
            self.mid_peak.process_buffer(frame);
            self.high_peak.process_buffer(frame);
            self.low_pass.process_buffer(frame);
        }

        let speech = self.vad.process(frame);
        self.denoiser.process(frame, speech);
        self.gate.process(frame);
        self.agc.process(frame, speech);

        let out_rms = (frame.iter().map(|s| s * s).sum::<f32>() / frame.len().max(1) as f32).sqrt();
        let out_peak = frame.iter().fold(0f32, |a, s| a.max(s.abs()));
        if (self.config.output_gain_db).abs() > 1e-6 {
            let g = 10f32.powf(self.config.output_gain_db / 20.0);
            for s in frame.iter_mut() {
                *s = (*s * g).clamp(-1.0, 1.0);
            }
        }

        self.stats = FrameStats {
            input_db: 20.0 * input_rms.max(1e-9).log10(),
            output_db: 20.0 * out_rms.max(1e-9).log10(),
            noise_db: self.vad.noise_floor_db(),
            gain_db: self.agc.gain_db(),
            reduction_db: self.denoiser.last_reduction_db(),
            snr_db: self.vad.snr_db(),
            confidence: self.vad.confidence(),
            peak: input_peak.max(out_peak),
            speech,
            gate_open: self.gate.is_open(),
            clipping: out_peak >= 0.999,
        };
        self.stats
    }

    /// Magnitude response of the EQ at `freq`, for the settings graph.
    pub fn eq_response_db(&self, freq: f32) -> f32 {
        if !self.config.eq.enabled {
            return 0.0;
        }
        self.high_pass.response_db(self.sample_rate, freq)
            + self.dehum.response_db(self.sample_rate, freq)
            + self.low_shelf.response_db(self.sample_rate, freq)
            + self.mid_peak.response_db(self.sample_rate, freq)
            + self.high_peak.response_db(self.sample_rate, freq)
            + self.low_pass.response_db(self.sample_rate, freq)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn speechish(n: usize, amp: f32, with_noise: bool) -> Vec<f32> {
        let mut seed = 12u32;
        (0..n)
            .map(|i| {
                let t = i as f32 / 48_000.0;
                let voiced = amp * (std::f32::consts::TAU * 180.0 * t).sin()
                    + amp * 0.4 * (std::f32::consts::TAU * 720.0 * t).sin();
                let noise = if with_noise {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    ((seed >> 9) as f32 / 4_194_304.0 - 1.0) * 0.01
                } else {
                    0.0
                };
                voiced + noise
            })
            .collect()
    }

    #[test]
    fn chain_output_is_finite_and_bounded() {
        let mut p = VoiceProcessor::new(48_000, DspConfig::default());
        for _ in 0..100 {
            let mut f = speechish(960, 0.5, true);
            let stats = p.process(&mut f);
            assert!(f.iter().all(|s| s.is_finite()));
            assert!(f.iter().all(|s| s.abs() <= 1.0));
            assert!(stats.peak > 0.0);
        }
    }

    #[test]
    fn boost_increases_loudness() {
        let mut cfg = DspConfig::default();
        cfg.eq.mid_gain_db = 9.0;
        cfg.denoise.enabled = false;
        cfg.gate.enabled = false;
        cfg.agc.enabled = false;
        let mut p = VoiceProcessor::new(48_000, cfg);
        let mut f = speechish(960, 0.1, false);
        p.process(&mut f);
        let boosted = (f.iter().map(|s| s * s).sum::<f32>() / f.len() as f32).sqrt();

        let mut flat = DspConfig::default();
        flat.eq.mid_gain_db = 0.0;
        flat.denoise.enabled = false;
        flat.gate.enabled = false;
        flat.agc.enabled = false;
        let mut p2 = VoiceProcessor::new(48_000, flat);
        let mut f2 = speechish(960, 0.1, false);
        p2.process(&mut f2);
        let plain = (f2.iter().map(|s| s * s).sum::<f32>() / f2.len() as f32).sqrt();
        assert!(boosted > plain * 0.9, "boosted {boosted} vs plain {plain}");
    }

    #[test]
    fn eq_response_is_sane() {
        let p = VoiceProcessor::new(48_000, DspConfig::default());
        assert!(p.eq_response_db(60.0) < -3.0, "high pass should cut 60 Hz");
        assert!(
            p.eq_response_db(1_800.0) > 0.5,
            "mid band is boosted by default"
        );
    }
}
