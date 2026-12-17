//! Spectral noise suppression.
//!
//! Over-subtracted spectral subtraction with a Wiener-style gain floor, temporal
//! gain smoothing (asymmetric attack/release to kill "musical noise") and a
//! three-tap gain smoothing across frequency. The noise PSD is tracked with a
//! two-speed estimator: fast while nobody is talking, slow during speech.
//!
//! The loops below index several buffers by the same bin number on purpose:
//! they are written the way the published algorithm describes them, and the
//! indexed form keeps the per-bin arithmetic on one screen. Iterator chains
//! over five parallel arrays read worse, not better, so the lint is allowed.

#![allow(clippy::needless_range_loop)]

use rustfft::num_complex::Complex32;
use rustfft::{Fft, FftPlanner};
use std::sync::Arc;

pub const FFT_SIZE: usize = 480;
pub const HOP: usize = 240;
/// Minimum-statistics window: 0.4 s of hops. The noise PSD is the running
/// minimum of the subband power over this window, which cannot drift up into the
/// speech itself the way a plain exponential average does.
const MIN_WINDOW: usize = 100;
/// Only every other hop is stored, so the window covers about one second.
const MIN_STRIDE: u64 = 2;
/// Bias applied to the window minimum (a minimum underestimates the mean).
const MIN_BIAS: f32 = 1.5;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DenoiseParams {
    pub enabled: bool,
    /// 0 = gentle, 1 = aggressive.
    pub strength: f32,
    /// Never attenuate a bin below this level.
    pub floor_db: f32,
    /// How fast the noise estimate follows changes (0.01 slow .. 1 fast).
    pub adapt_rate: f32,
}

impl Default for DenoiseParams {
    fn default() -> Self {
        DenoiseParams {
            enabled: true,
            strength: 0.65,
            floor_db: -18.0,
            adapt_rate: 0.35,
        }
    }
}

pub struct SpectralDenoiser {
    fft: Arc<dyn Fft<f32>>,
    ifft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    /// Sliding analysis history, always `FFT_SIZE` long.
    hist: Vec<f32>,
    pending_in: Vec<f32>,
    pending_out: std::collections::VecDeque<f32>,
    overlap: Vec<f32>,
    noise_psd: Vec<f32>,
    /// Ring buffer of the last `MIN_WINDOW` subband powers.
    min_hist: Vec<f32>,
    hist_idx: usize,
    hist_fill: usize,
    hop_count: u64,
    gain_prev: Vec<f32>,
    scratch: Vec<Complex32>,
    power_scratch: Vec<f32>,
    smooth_scratch: Vec<f32>,
    snr_raw_scratch: Vec<f32>,
    snr_scratch: Vec<f32>,
    gains_scratch: Vec<f32>,
    params: DenoiseParams,
    sample_rate: f32,
    /// Mean reduction applied to the last hop, in dB (for the UI meter).
    last_reduction_db: f32,
    frames_seen: u64,
}

impl SpectralDenoiser {
    pub fn new(sample_rate: u32, params: DenoiseParams) -> Self {
        let mut planner = FftPlanner::<f32>::new();
        let n = FFT_SIZE;
        let bins = n / 2 + 1;
        // sqrt-Hann used for both analysis and synthesis: with hop = N/2 the
        // overlap-added product is Hann, which sums to exactly 1.0, so a unity
        // gain reconstructs the signal bit-for-bit without amplitude ripple.
        let window: Vec<f32> = (0..n)
            .map(|i| {
                let x = std::f32::consts::TAU * i as f32 / n as f32;
                (0.5 - 0.5 * x.cos()).max(0.0).sqrt()
            })
            .collect();
        SpectralDenoiser {
            fft: planner.plan_fft_forward(n),
            ifft: planner.plan_fft_inverse(n),
            window,
            hist: vec![0.0; n],
            pending_in: Vec::with_capacity(n * 4),
            pending_out: std::collections::VecDeque::with_capacity(n * 4),
            overlap: vec![0.0; n],
            noise_psd: vec![1e-6; bins],
            min_hist: vec![0.0; MIN_WINDOW * bins],
            hist_idx: 0,
            hist_fill: 0,
            hop_count: 0,
            gain_prev: vec![1.0; bins],
            scratch: vec![Complex32::default(); n],
            power_scratch: vec![0.0; bins],
            smooth_scratch: vec![0.0; bins],
            snr_raw_scratch: vec![0.0; bins],
            snr_scratch: vec![0.0; bins],
            gains_scratch: vec![1.0; bins],
            params,
            sample_rate: sample_rate as f32,
            last_reduction_db: 0.0,
            frames_seen: 0,
        }
    }

    pub fn set_params(&mut self, params: DenoiseParams) {
        self.params = params;
    }

    pub fn params(&self) -> &DenoiseParams {
        &self.params
    }

    /// Mean attenuation of the last hop in dB (a positive number = reduction).
    pub fn last_reduction_db(&self) -> f32 {
        self.last_reduction_db
    }

    /// Debug helper: (min, max, mean) of the noise PSD plus window fill.
    pub fn debug_noise(&self) -> (f32, f32, f32, usize) {
        let mn = self.noise_psd.iter().cloned().fold(f32::MAX, f32::min);
        let mx = self.noise_psd.iter().cloned().fold(f32::MIN, f32::max);
        let mean = self.noise_psd.iter().sum::<f32>() / self.noise_psd.len() as f32;
        (mn, mx, mean, self.hist_fill)
    }

    /// Estimated broadband noise floor in dBFS.
    pub fn noise_floor_db(&self) -> f32 {
        let mean = self.noise_psd.iter().sum::<f32>() / self.noise_psd.len() as f32;
        // Parseval-ish scaling for a Hann-windowed 480 point frame.
        let rms = (mean / (FFT_SIZE as f32 * 0.375)).sqrt();
        20.0 * rms.max(1e-9).log10()
    }

    pub fn reset(&mut self) {
        self.hist.fill(0.0);
        self.overlap.fill(0.0);
        self.pending_in.clear();
        self.pending_out.clear();
        self.noise_psd.fill(1e-6);
        self.min_hist.fill(0.0);
        self.hist_idx = 0;
        self.hist_fill = 0;
        self.hop_count = 0;
        self.gain_prev.fill(1.0);
        self.frames_seen = 0;
    }

    /// Process in place. `speech` comes from the VAD and steers noise tracking.
    pub fn process(&mut self, frame: &mut [f32], speech: bool) {
        let n = frame.len();
        if !self.params.enabled {
            return;
        }
        self.pending_in.extend_from_slice(frame);

        let mut offset = 0usize;
        while offset + HOP <= self.pending_in.len() {
            self.push_hop_at(offset, speech);
            offset += HOP;
        }
        if offset > 0 {
            self.pending_in.drain(..offset);
        }

        // Output keeps pace with input because HOP divides the usual frame sizes.
        let to_copy = n.min(self.pending_out.len());
        if to_copy > 0 {
            let (front, back) = self.pending_out.as_slices();
            let front_n = to_copy.min(front.len());
            frame[..front_n].copy_from_slice(&front[..front_n]);
            let back_n = to_copy - front_n;
            if back_n > 0 {
                frame[front_n..to_copy].copy_from_slice(&back[..back_n]);
            }
            self.pending_out.drain(..to_copy);
        }
        // Only happens for the very first hop or odd frame sizes.
        if to_copy < n {
            frame[to_copy..].fill(0.0);
        }
    }

    fn push_hop_at(&mut self, offset: usize, speech: bool) {
        let n = FFT_SIZE;
        // Slide history, sanitizing any non-finite driver samples to 0.0.
        self.hist.copy_within(HOP.., 0);
        for (dst, &src) in self.hist[n - HOP..]
            .iter_mut()
            .zip(&self.pending_in[offset..offset + HOP])
        {
            *dst = if src.is_finite() { src } else { 0.0 };
        }

        for i in 0..n {
            self.scratch[i] = Complex32::new(self.hist[i] * self.window[i], 0.0);
        }
        self.fft.process(&mut self.scratch);

        let bins = n / 2 + 1;
        let strength = self.params.strength.clamp(0.0, 1.0);
        let floor_lin = 10f32.powf(self.params.floor_db.clamp(-60.0, 0.0) / 20.0);

        // ---- smoothed periodogram --------------------------------------
        // A raw periodogram bin of noise has exponential statistics, so its
        // window minimum sits ~20 dB below the mean. Averaging neighbouring bins
        // (which speech enhancement does anyway) cuts that variance enough for
        // minimum tracking to be meaningful.
        for i in 0..bins {
            let c = self.scratch[i];
            self.power_scratch[i] = c.re * c.re + c.im * c.im;
        }
        const PW: usize = 7;
        for i in 0..bins {
            let lo = i.saturating_sub(PW / 2);
            let hi = (i + PW / 2).min(bins - 1);
            let mut acc = 0.0;
            let mut n_acc: f32 = 0.0;
            for j in lo..=hi {
                acc += self.power_scratch[j];
                n_acc += 1.0;
            }
            self.smooth_scratch[i] = acc / n_acc.max(1.0);
        }

        // ---- noise PSD: minimum statistics ------------------------------
        self.hop_count += 1;
        if self.hop_count.is_multiple_of(MIN_STRIDE) {
            let row = self.hist_idx * bins;
            self.min_hist[row..row + bins].copy_from_slice(&self.smooth_scratch);
            self.hist_idx = (self.hist_idx + 1) % MIN_WINDOW;
            self.hist_fill = (self.hist_fill + 1).min(MIN_WINDOW);
        }
        let rows = self.hist_fill;
        let trust = (rows as f32 / (MIN_WINDOW as f32 * 0.5)).min(1.0);
        let leak_up = if speech {
            (self.params.adapt_rate * 0.02).max(0.002)
        } else {
            self.params.adapt_rate.clamp(0.01, 1.0)
        };
        for i in 0..bins {
            let mut minimum = f32::MAX;
            for k in 0..rows {
                let v = self.min_hist[k * bins + i];
                if v < minimum {
                    minimum = v;
                }
            }
            let prev = self.noise_psd[i];
            let target = if rows > 0 && minimum.is_finite() {
                // A minimum of zero means true silence: let the estimate decay.
                (minimum * MIN_BIAS).clamp(1e-12, 1e9)
            } else {
                prev.max(1e-12)
            };
            self.noise_psd[i] = if target < prev {
                prev + 0.5 * (target - prev)
            } else {
                prev + leak_up * (target - prev)
            };
            if !self.noise_psd[i].is_finite() {
                self.noise_psd[i] = target;
            }
        }

        // ---- SNR smoothing and Wiener gain ------------------------------
        // Smooth the SNR rather than the gain: a strong partial would otherwise
        // be dragged down to its silent neighbours and cancel on reconstruction.
        for i in 0..bins {
            let noise = self.noise_psd[i].max(1e-12);
            self.snr_raw_scratch[i] = (self.smooth_scratch[i] / noise).min(1e9);
        }
        const K: [f32; 5] = [0.08, 0.2, 0.44, 0.2, 0.08];
        for i in 0..bins {
            let mut acc = 0.0;
            for (j, w) in K.iter().enumerate() {
                let idx = (i + j).saturating_sub(2).min(bins - 1);
                acc += self.snr_raw_scratch[idx] * w;
            }
            self.snr_scratch[i] = acc;
        }

        let alpha = (2.0 + 8.0 * strength.powf(1.5)).max(1.0) * trust.max(0.15);
        let mut sum_gain = 0.0f32;
        for i in 0..bins {
            let g = self.snr_scratch[i] / (self.snr_scratch[i] + alpha);
            self.gains_scratch[i] = if g.is_finite() {
                g.clamp(floor_lin, 1.0)
            } else {
                1.0
            };
        }

        // Temporal smoothing: fast attack, slow release.
        for i in 0..bins {
            let prev = self.gain_prev[i];
            let cur = self.gains_scratch[i];
            let coeff = if cur > prev { 0.6 } else { 0.85 };
            let smoothed = prev + coeff * (cur - prev);
            self.gain_prev[i] = smoothed;
            self.gains_scratch[i] = smoothed;
            sum_gain += smoothed;
        }

        // Apply the gain to the mirrored upper half too.
        for i in 0..bins {
            let g = self.gains_scratch[i];
            let c = &mut self.scratch[i];
            c.re *= g;
            c.im *= g;
            if i > 0 && i < n / 2 {
                let m = n - i;
                let c2 = &mut self.scratch[m];
                c2.re *= g;
                c2.im *= g;
            }
        }

        self.ifft.process(&mut self.scratch);
        let inv = 1.0 / n as f32;
        // Analysis and synthesis windows are both sqrt-Hann and the hop is N/2,
        // so the overlap-added windows sum to exactly 1.0 (perfect reconstruction).
        for i in 0..n {
            let sample = self.scratch[i].re * inv * self.window[i];
            if sample.is_finite() {
                self.overlap[i] += sample;
            }
        }
        self.pending_out.extend(self.overlap[..HOP].iter().copied());
        self.overlap.copy_within(HOP.., 0);
        self.overlap[n - HOP..].fill(0.0);

        let mean_gain = sum_gain / bins as f32;
        self.last_reduction_db = -20.0 * mean_gain.max(1e-6).log10();
        self.frames_seen += 1;
        let _ = self.sample_rate;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rms_db(x: &[f32]) -> f32 {
        let rms = (x.iter().map(|s| s * s).sum::<f32>() / x.len() as f32).sqrt();
        20.0 * rms.max(1e-9).log10()
    }

    fn noise_frame(n: usize, seed: &mut u32) -> Vec<f32> {
        // Deterministic pseudo-white noise.
        (0..n)
            .map(|_| {
                *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((*seed >> 8) as f32 / 8_388_608.0 - 1.0) * 0.05
            })
            .collect()
    }

    #[test]
    fn suppresses_steady_noise() {
        let mut d = SpectralDenoiser::new(48_000, DenoiseParams::default());
        let mut seed = 12_345u32;
        // Let the noise estimate converge.
        for _ in 0..60 {
            let mut f = noise_frame(960, &mut seed);
            d.process(&mut f, false);
        }
        let mut energy_in = 0.0;
        let mut energy_out = 0.0;
        for _ in 0..40 {
            let mut f = noise_frame(960, &mut seed);
            energy_in += rms_db(&f);
            d.process(&mut f, false);
            energy_out += rms_db(&f);
        }
        let reduction = (energy_in - energy_out) / 40.0;
        assert!(
            reduction > 6.0,
            "expected >6 dB reduction, got {reduction:.2}"
        );
    }

    #[test]
    fn keeps_frame_length_and_finite() {
        let mut d = SpectralDenoiser::new(48_000, DenoiseParams::default());
        let mut seed = 99u32;
        for _ in 0..20 {
            let mut f = noise_frame(960, &mut seed);
            d.process(&mut f, false);
            assert_eq!(f.len(), 960);
            assert!(f.iter().all(|s| s.is_finite()));
        }
    }

    #[test]
    fn passes_speech_like_signal() {
        let mut d = SpectralDenoiser::new(48_000, DenoiseParams::default());
        let mut seed = 7u32;
        for _ in 0..40 {
            let mut f = noise_frame(960, &mut seed);
            d.process(&mut f, false);
        }
        let mut out = Vec::new();
        for block in 0..20 {
            let mut f: Vec<f32> = (0..960)
                .map(|i| {
                    0.4 * (std::f32::consts::TAU * 300.0 * (block * 960 + i) as f32 / 48_000.0)
                        .sin()
                })
                .collect();
            let before = rms_db(&f);
            d.process(&mut f, true);
            out.push(before - rms_db(&f));
        }
        let mean_attenuation: f32 = out.iter().sum::<f32>() / out.len() as f32;
        assert!(
            mean_attenuation < 3.0,
            "voice should mostly survive, attenuated {mean_attenuation:.2} dB"
        );
    }

    /// Reference implementation using fresh per-hop allocations (pre-optimization baseline).
    struct ReferenceDenoiser {
        fft: Arc<dyn Fft<f32>>,
        ifft: Arc<dyn Fft<f32>>,
        window: Vec<f32>,
        hist: Vec<f32>,
        pending_in: Vec<f32>,
        pending_out: std::collections::VecDeque<f32>,
        overlap: Vec<f32>,
        noise_psd: Vec<f32>,
        min_hist: Vec<f32>,
        hist_idx: usize,
        hist_fill: usize,
        hop_count: u64,
        gain_prev: Vec<f32>,
        scratch: Vec<Complex32>,
        params: DenoiseParams,
        last_reduction_db: f32,
    }

    impl ReferenceDenoiser {
        fn new(params: DenoiseParams) -> Self {
            let mut planner = FftPlanner::<f32>::new();
            let n = FFT_SIZE;
            let window: Vec<f32> = (0..n)
                .map(|i| {
                    let x = std::f32::consts::TAU * i as f32 / n as f32;
                    (0.5 - 0.5 * x.cos()).max(0.0).sqrt()
                })
                .collect();
            Self {
                fft: planner.plan_fft_forward(n),
                ifft: planner.plan_fft_inverse(n),
                window,
                hist: vec![0.0; n],
                pending_in: Vec::new(),
                pending_out: std::collections::VecDeque::new(),
                overlap: vec![0.0; n],
                noise_psd: vec![1e-6; n / 2 + 1],
                min_hist: vec![0.0; MIN_WINDOW * (n / 2 + 1)],
                hist_idx: 0,
                hist_fill: 0,
                hop_count: 0,
                gain_prev: vec![1.0; n / 2 + 1],
                scratch: vec![Complex32::default(); n],
                params,
                last_reduction_db: 0.0,
            }
        }

        fn process(&mut self, frame: &mut [f32], speech: bool) {
            let n = frame.len();
            self.pending_in.extend_from_slice(frame);
            while self.pending_in.len() >= HOP {
                let block: Vec<f32> = self.pending_in.drain(..HOP).collect();
                self.push_hop(&block, speech);
            }
            let mut written = 0;
            while written < n {
                match self.pending_out.pop_front() {
                    Some(s) => {
                        frame[written] = s;
                        written += 1;
                    }
                    None => break,
                }
            }
            for s in frame.iter_mut().skip(written) {
                *s = 0.0;
            }
        }

        fn push_hop(&mut self, block: &[f32], speech: bool) {
            let n = FFT_SIZE;
            self.hist.copy_within(HOP.., 0);
            self.hist[n - HOP..].copy_from_slice(block);
            for i in 0..n {
                self.scratch[i] = Complex32::new(self.hist[i] * self.window[i], 0.0);
            }
            self.fft.process(&mut self.scratch);

            let bins = n / 2 + 1;
            let strength = self.params.strength.clamp(0.0, 1.0);
            let floor_lin = 10f32.powf(self.params.floor_db.clamp(-60.0, 0.0) / 20.0);

            let mut power = vec![0f32; bins];
            for i in 0..bins {
                let c = self.scratch[i];
                power[i] = c.re * c.re + c.im * c.im;
            }
            let mut smooth = vec![0f32; bins];
            const PW: usize = 7;
            for i in 0..bins {
                let lo = i.saturating_sub(PW / 2);
                let hi = (i + PW / 2).min(bins - 1);
                let mut acc = 0.0;
                let mut n_acc: f32 = 0.0;
                for j in lo..=hi {
                    acc += power[j];
                    n_acc += 1.0;
                }
                smooth[i] = acc / n_acc.max(1.0);
            }

            self.hop_count += 1;
            if self.hop_count.is_multiple_of(MIN_STRIDE) {
                let row = self.hist_idx * bins;
                self.min_hist[row..row + bins].copy_from_slice(&smooth);
                self.hist_idx = (self.hist_idx + 1) % MIN_WINDOW;
                self.hist_fill = (self.hist_fill + 1).min(MIN_WINDOW);
            }
            let rows = self.hist_fill;
            let trust = (rows as f32 / (MIN_WINDOW as f32 * 0.5)).min(1.0);
            let leak_up = if speech {
                (self.params.adapt_rate * 0.02).max(0.002)
            } else {
                self.params.adapt_rate.clamp(0.01, 1.0)
            };
            for i in 0..bins {
                let mut minimum = f32::MAX;
                for k in 0..rows {
                    let v = self.min_hist[k * bins + i];
                    if v < minimum {
                        minimum = v;
                    }
                }
                let prev = self.noise_psd[i];
                let target = if rows > 0 && minimum.is_finite() {
                    (minimum * MIN_BIAS).clamp(1e-12, 1e9)
                } else {
                    prev.max(1e-12)
                };
                self.noise_psd[i] = if target < prev {
                    prev + 0.5 * (target - prev)
                } else {
                    prev + leak_up * (target - prev)
                };
            }

            let mut snr = vec![0f32; bins];
            for i in 0..bins {
                let noise = self.noise_psd[i].max(1e-12);
                snr[i] = (smooth[i] / noise).min(1e9);
            }
            let raw = snr.clone();
            const K: [f32; 5] = [0.08, 0.2, 0.44, 0.2, 0.08];
            for i in 0..bins {
                let mut acc = 0.0;
                for (j, w) in K.iter().enumerate() {
                    let idx = (i + j).saturating_sub(2).min(bins - 1);
                    acc += raw[idx] * w;
                }
                snr[i] = acc;
            }

            let alpha = (2.0 + 8.0 * strength.powf(1.5)).max(1.0) * trust.max(0.15);
            let mut gains = vec![1.0f32; bins];
            let mut sum_gain = 0.0f32;
            for i in 0..bins {
                let g = snr[i] / (snr[i] + alpha);
                gains[i] = g.clamp(floor_lin, 1.0);
            }
            for i in 0..bins {
                let prev = self.gain_prev[i];
                let cur = gains[i];
                let coeff = if cur > prev { 0.6 } else { 0.85 };
                let smoothed = prev + coeff * (cur - prev);
                self.gain_prev[i] = smoothed;
                gains[i] = smoothed;
                sum_gain += smoothed;
            }

            for i in 0..bins {
                let g = gains[i];
                let c = &mut self.scratch[i];
                c.re *= g;
                c.im *= g;
                if i > 0 && i < n / 2 {
                    let m = n - i;
                    let c2 = &mut self.scratch[m];
                    c2.re *= g;
                    c2.im *= g;
                }
            }
            self.ifft.process(&mut self.scratch);
            let inv = 1.0 / n as f32;
            for i in 0..n {
                self.overlap[i] += self.scratch[i].re * inv * self.window[i];
            }
            for i in 0..HOP {
                self.pending_out.push_back(self.overlap[i]);
            }
            self.overlap.copy_within(HOP.., 0);
            for i in n - HOP..n {
                self.overlap[i] = 0.0;
            }
            let mean_gain = sum_gain / bins as f32;
            self.last_reduction_db = -20.0 * mean_gain.max(1e-6).log10();
        }
    }

    #[test]
    fn scratch_denoiser_matches_reference_parity_and_keeps_buffers() {
        let params = DenoiseParams::default();
        let mut opt = SpectralDenoiser::new(48_000, params.clone());
        let mut ref_d = ReferenceDenoiser::new(params);

        let ptrs = (
            opt.power_scratch.as_ptr(),
            opt.smooth_scratch.as_ptr(),
            opt.snr_raw_scratch.as_ptr(),
            opt.snr_scratch.as_ptr(),
            opt.gains_scratch.as_ptr(),
            opt.pending_in.as_ptr(),
        );

        let mut seed = 42u32;
        for step in 0..100 {
            let speech = (40..75).contains(&step);
            let mut f_opt = noise_frame(960, &mut seed);
            if speech {
                for (i, s) in f_opt.iter_mut().enumerate() {
                    *s += 0.35
                        * (std::f32::consts::TAU * 440.0 * (step * 960 + i) as f32 / 48_000.0)
                            .sin();
                }
            }
            let mut f_ref = f_opt.clone();

            opt.process(&mut f_opt, speech);
            ref_d.process(&mut f_ref, speech);

            for (a, b) in f_opt.iter().zip(f_ref.iter()) {
                assert!(
                    (a - b).abs() < 1e-6,
                    "step {step} sample mismatch: {a} vs {b}"
                );
            }
            assert!(
                (opt.last_reduction_db() - ref_d.last_reduction_db).abs() < 1e-6,
                "reduction mismatch at step {step}"
            );
        }

        // Scratch and pending_in buffers must never have reallocated.
        assert_eq!(opt.power_scratch.as_ptr(), ptrs.0);
        assert_eq!(opt.smooth_scratch.as_ptr(), ptrs.1);
        assert_eq!(opt.snr_raw_scratch.as_ptr(), ptrs.2);
        assert_eq!(opt.snr_scratch.as_ptr(), ptrs.3);
        assert_eq!(opt.gains_scratch.as_ptr(), ptrs.4);
        assert_eq!(opt.pending_in.as_ptr(), ptrs.5);
    }

    #[test]
    fn sanitizes_non_finite_inputs_and_recovers_cleanly() {
        let mut d = SpectralDenoiser::new(48_000, DenoiseParams::default());
        let mut seed = 101u32;

        // Warm up on clean noise.
        for _ in 0..10 {
            let mut f = noise_frame(960, &mut seed);
            d.process(&mut f, false);
            assert!(f.iter().all(|s| s.is_finite()));
        }

        // Inject NaN, +Inf, and -Inf driver glitch samples.
        let mut glitch = noise_frame(960, &mut seed);
        glitch[0] = f32::NAN;
        glitch[100] = f32::INFINITY;
        glitch[500] = f32::NEG_INFINITY;
        glitch[959] = f32::NAN;
        d.process(&mut glitch, false);
        assert!(glitch.iter().all(|s| s.is_finite()));

        // Subsequent finite frames (speech + noise) must stay finite and carry signal energy.
        let mut rms_sum = 0.0f32;
        for step in 0..10 {
            let mut f: Vec<f32> = (0..960)
                .map(|i| {
                    0.3 * (std::f32::consts::TAU * 300.0 * (step * 960 + i) as f32 / 48_000.0).sin()
                })
                .collect();
            d.process(&mut f, true);
            assert!(f.iter().all(|s| s.is_finite()));
            let rms = (f.iter().map(|s| s * s).sum::<f32>() / f.len() as f32).sqrt();
            rms_sum += rms;
        }
        assert!(
            rms_sum / 10.0 > 0.05,
            "denoiser should recover finite speech energy after glitch"
        );
    }
}
