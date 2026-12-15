//! Streaming band-limited (windowed-sinc, polyphase) sample-rate converter.
//!
//! Devices hand us whatever they like: 44.1 kHz, 48 kHz, or 96 kHz. Discord
//! voice is 48 kHz, so everything is converted here with a proper anti-aliasing
//! cutoff instead of naive linear interpolation.

#[derive(Debug, Clone)]
pub struct Resampler {
    from: f64,
    to: f64,
    /// Input samples consumed per output sample.
    step: f64,
    /// Normalised cutoff, `1.0` at the source Nyquist frequency.
    cutoff: f64,
    half_taps: isize,
    buf: Vec<f32>,
    pos: f64,
    primed: bool,
}

impl Resampler {
    pub fn new(from: u32, to: u32) -> Self {
        let from = from.max(1) as f64;
        let to = to.max(1) as f64;
        let half_taps = if to > from { 16 } else { 24 };
        Resampler {
            from,
            to,
            step: from / to,
            // When downsampling, cut below the *destination* Nyquist frequency.
            cutoff: 0.94 * (to / from).min(1.0),
            half_taps,
            buf: Vec::with_capacity(4096),
            pos: 0.0,
            primed: false,
        }
    }

    pub fn is_passthrough(&self) -> bool {
        (self.from - self.to).abs() < f64::EPSILON
    }

    pub fn from_rate(&self) -> u32 {
        self.from as u32
    }

    pub fn to_rate(&self) -> u32 {
        self.to as u32
    }

    pub fn reset(&mut self) {
        self.buf.clear();
        self.pos = 0.0;
        self.primed = false;
    }

    /// Feed input samples, append converted samples to `out`.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if self.is_passthrough() {
            out.extend_from_slice(input);
            return;
        }
        self.buf.extend_from_slice(input);

        let taps = self.half_taps;
        loop {
            let base = self.pos.floor();
            // Need taps on both sides of the read position.
            if base + taps as f64 + 1.0 >= self.buf.len() as f64 {
                break;
            }
            let idx = base as isize;
            let mut acc = 0.0f64;
            let mut norm = 0.0f64;
            for k in -taps + 1..=taps {
                let n = idx + k;
                if n < 0 || n as usize >= self.buf.len() {
                    continue;
                }
                let t = self.pos - n as f64;
                let w = window(t / taps as f64);
                let h = sinc(self.cutoff * t) * w * self.cutoff;
                acc += self.buf[n as usize] as f64 * h;
                norm += h;
            }
            // Normalising keeps the passband flat even at the buffer edges.
            let y = if norm.abs() > 1e-6 { acc / norm } else { acc };
            out.push(y as f32);
            self.pos += self.step;
            self.primed = true;
        }

        // Drop history that can never be read again.
        let keep_from = (self.pos.floor() as isize - taps).max(0) as usize;
        let keep_from = keep_from.min(self.buf.len());
        if keep_from > 0 {
            self.buf.drain(..keep_from);
            self.pos -= keep_from as f64;
        }
    }

    /// Number of output samples a chunk of `n` inputs will produce, on average.
    pub fn output_len(&self, n: usize) -> usize {
        if self.is_passthrough() {
            n
        } else {
            (n as f64 * self.to / self.from).round() as usize
        }
    }
}

/// Convenience one-shot conversion.
pub fn convert(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    let mut rs = Resampler::new(from, to);
    let mut out = Vec::with_capacity(rs.output_len(input.len()) + 32);
    rs.process(input, &mut out);
    out
}

#[inline]
fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-9 {
        1.0
    } else {
        let px = std::f64::consts::PI * x;
        px.sin() / px
    }
}

/// Blackman-Harris style window over [-1, 1]; zero outside.
#[inline]
fn window(t: f64) -> f64 {
    if t.abs() >= 1.0 {
        return 0.0;
    }
    let a = std::f64::consts::PI * (t + 1.0);
    0.42 - 0.5 * a.cos() + 0.08 * (2.0 * a).cos()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(freq: f32, rate: u32, n: usize) -> Vec<f32> {
        (0..n)
            .map(|i| (std::f32::consts::TAU * freq * i as f32 / rate as f32).sin() * 0.5)
            .collect()
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|s| s * s).sum::<f32>() / x.len().max(1) as f32).sqrt()
    }

    #[test]
    fn upsampling_preserves_a_tone() {
        let input = tone(440.0, 24_000, 2_400);
        let out = convert(&input, 24_000, 48_000);
        assert!(out.len() > input.len());
        let tail = &out[1_000..out.len() - 1_000];
        // A 0.5 amplitude sine has an RMS of ~0.3536.
        assert!((rms(tail) - 0.3536).abs() < 0.05, "rms {}", rms(tail));
    }

    #[test]
    fn downsampling_removes_uhf_energy() {
        // 21 kHz is above the 16 kHz Nyquist of a 32 kHz stream, so it must go.
        let input = tone(21_000.0, 48_000, 4_800);
        let out = convert(&input, 48_000, 32_000);
        let tail = &out[500..out.len() - 500];
        assert!(rms(tail) < 0.05, "aliased energy should be filtered: {}", rms(tail));
    }

    #[test]
    fn passthrough_is_exact() {
        let input = tone(1_000.0, 48_000, 960);
        let out = convert(&input, 48_000, 48_000);
        assert_eq!(out, input);
    }

    #[test]
    fn streaming_matches_expected_length() {
        let mut rs = Resampler::new(44_100, 48_000);
        let mut out = Vec::new();
        for _ in 0..100 {
            rs.process(&tone(300.0, 44_100, 441), &mut out);
        }
        let expected = rs.output_len(44_100);
        assert!(
            (out.len() as i64 - expected as i64).abs() < 600,
            "got {}, expected about {expected}",
            out.len()
        );
    }
}
