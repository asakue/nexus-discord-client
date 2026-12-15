//! Second-order biquad sections used for the voice EQ and filtering.

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Default for Biquad {
    fn default() -> Self {
        // Unity gain passthrough.
        Biquad {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1: 0.0,
            z2: 0.0,
        }
    }
}

impl Biquad {
    fn from_coeffs(b0: f32, b1: f32, b2: f32, a0: f32, a1: f32, a2: f32) -> Self {
        let inv = 1.0 / a0;
        Biquad {
            b0: b0 * inv,
            b1: b1 * inv,
            b2: b2 * inv,
            a1: a1 * inv,
            a2: a2 * inv,
            z1: 0.0,
            z2: 0.0,
        }
    }

    /// High-pass, used to strip DC offsets and handling rumble.
    pub fn high_pass(sample_rate: f32, freq: f32, q: f32) -> Self {
        let w0 = std::f32::consts::TAU * (freq / sample_rate).clamp(1e-5, 0.49);
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * q);
        Biquad::from_coeffs(
            (1.0 + cos) * 0.5,
            -(1.0 + cos),
            (1.0 + cos) * 0.5,
            1.0 + alpha,
            -2.0 * cos,
            1.0 - alpha,
        )
    }

    /// Low-pass, used to tame harsh sibilance and aliasing.
    pub fn low_pass(sample_rate: f32, freq: f32, q: f32) -> Self {
        let w0 = std::f32::consts::TAU * (freq / sample_rate).clamp(1e-5, 0.49);
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * q);
        Biquad::from_coeffs(
            (1.0 - cos) * 0.5,
            1.0 - cos,
            (1.0 - cos) * 0.5,
            1.0 + alpha,
            -2.0 * cos,
            1.0 - alpha,
        )
    }

    /// Peaking filter with `gain_db` boost or cut at `freq`.
    pub fn peaking(sample_rate: f32, freq: f32, q: f32, gain_db: f32) -> Self {
        let a = 10f32.powf(gain_db / 40.0);
        let w0 = std::f32::consts::TAU * (freq / sample_rate).clamp(1e-5, 0.49);
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * q);
        Biquad::from_coeffs(
            1.0 + alpha * a,
            -2.0 * cos,
            1.0 - alpha * a,
            1.0 + alpha / a,
            -2.0 * cos,
            1.0 - alpha / a,
        )
    }

    /// Narrow notch, used for mains hum at 50/60 Hz.
    pub fn notch(sample_rate: f32, freq: f32, q: f32) -> Self {
        Self::peaking(sample_rate, freq, q, -60.0)
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        // Transposed direct form II: numerically well behaved at f32.
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }

    pub fn process_buffer(&mut self, buf: &mut [f32]) {
        for s in buf.iter_mut() {
            *s = self.process(*s);
        }
    }

    pub fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }

    /// Magnitude response in dB at `freq`, for the UI's EQ display.
    pub fn response_db(&self, sample_rate: f32, freq: f32) -> f32 {
        let w = std::f32::consts::TAU * freq / sample_rate;
        let (sin1, cos1) = w.sin_cos();
        let (sin2, cos2) = (2.0 * w).sin_cos();
        let num_re = self.b0 + self.b1 * cos1 + self.b2 * cos2;
        let num_im = -(self.b1 * sin1 + self.b2 * sin2);
        let den_re = 1.0 + self.a1 * cos1 + self.a2 * cos2;
        let den_im = -(self.a1 * sin1 + self.a2 * sin2);
        let num = (num_re * num_re + num_im * num_im).sqrt();
        let den = (den_re * den_re + den_im * den_im).sqrt();
        let mag = (num / den.max(1e-12)).max(1e-12);
        20.0 * mag.log10()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn high_pass_rejects_dc() {
        let mut hp = Biquad::high_pass(48_000.0, 120.0, 0.707);
        let mut last = 0.0;
        for _ in 0..48_000 {
            last = hp.process(1.0);
        }
        assert!(last.abs() < 0.01, "dc should be filtered, got {last}");
    }

    #[test]
    fn low_pass_passes_low_band() {
        let mut lp = Biquad::low_pass(48_000.0, 1_000.0, 0.707);
        let mut acc = 0.0;
        for i in 0..48_000 {
            let x = (std::f32::consts::TAU * 100.0 * i as f32 / 48_000.0).sin();
            acc = lp.process(x);
        }
        assert!(acc.abs() <= 1.0 + 1e-3, "low pass must stay stable");
        assert!(lp.response_db(48_000.0, 100.0) > -1.5);
        assert!(lp.response_db(48_000.0, 8_000.0) < -12.0);
    }

    #[test]
    fn stability_at_extremes() {
        for freq in [20.0, 100.0, 1_000.0, 12_000.0] {
            let mut f = Biquad::peaking(48_000.0, freq, 1.0, 12.0);
            for i in 0..10_000 {
                let x = if i % 2 == 0 { 1.0 } else { -1.0 };
                assert!(f.process(x).abs() < 50.0);
            }
        }
    }
}
