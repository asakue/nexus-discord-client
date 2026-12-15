//! Voice activity detection: adaptive noise floor, energy + zero-crossing test
//! and a hangover so short pauses do not flicker the microphone indicator.

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct VadParams {
    /// Speech must exceed the tracked noise floor by this much.
    pub margin_db: f32,
    /// Absolute floor so a silent room does not open the detector.
    pub min_threshold_db: f32,
    /// Frames to stay "speaking" after the level drops.
    pub hangover_frames: u32,
    /// How quickly the noise floor follows a quieter room.
    pub floor_track: f32,
}

impl Default for VadParams {
    fn default() -> Self {
        VadParams {
            margin_db: 8.0,
            min_threshold_db: -55.0,
            hangover_frames: 12,
            floor_track: 0.08,
        }
    }
}

pub struct Vad {
    params: VadParams,
    noise_db: f32,
    speech: bool,
    hangover: u32,
    confidence: f32,
    level_db: f32,
    snr_db: f32,
}

impl Vad {
    pub fn new(params: VadParams) -> Self {
        Vad {
            params,
            noise_db: -70.0,
            speech: false,
            hangover: 0,
            confidence: 0.0,
            level_db: -100.0,
            snr_db: 0.0,
        }
    }

    pub fn set_params(&mut self, params: VadParams) {
        self.params = params;
    }

    pub fn is_speech(&self) -> bool {
        self.speech
    }

    /// 0..1 soft confidence, drives the UI microphone halo.
    pub fn confidence(&self) -> f32 {
        self.confidence
    }

    pub fn noise_floor_db(&self) -> f32 {
        self.noise_db
    }

    pub fn level_db(&self) -> f32 {
        self.level_db
    }

    pub fn snr_db(&self) -> f32 {
        self.snr_db
    }

    /// Returns true while speech is present.
    pub fn process(&mut self, buf: &[f32]) -> bool {
        if buf.is_empty() {
            return self.speech;
        }
        let rms = (buf.iter().map(|s| s * s).sum::<f32>() / buf.len() as f32).sqrt();
        self.level_db = 20.0 * rms.max(1e-9).log10();

        // Zero-crossing rate separates hiss (high) from voiced speech (low).
        let mut crossings = 0usize;
        for w in buf.windows(2) {
            if (w[0] >= 0.0) != (w[1] >= 0.0) {
                crossings += 1;
            }
        }
        let zcr = crossings as f32 / buf.len() as f32;
        let voiced_bonus = if zcr < 0.25 { 3.0 } else { 0.0 };

        let threshold = (self.noise_db + self.params.margin_db)
            .max(self.params.min_threshold_db)
            - voiced_bonus;
        self.snr_db = self.level_db - self.noise_db;

        if self.level_db > threshold {
            self.speech = true;
            self.hangover = self.params.hangover_frames;
            let over = (self.level_db - threshold).clamp(0.0, 18.0) / 18.0;
            self.confidence = (0.55 + 0.45 * over).min(1.0);
        } else if self.hangover > 0 {
            self.hangover -= 1;
            self.confidence = (self.confidence * 0.85).max(0.05);
        } else {
            self.speech = false;
            self.confidence *= 0.6;
        }

        // Track the noise floor downward quickly and upward slowly.
        if !self.speech {
            let alpha = if self.level_db < self.noise_db {
                self.params.floor_track.max(0.2)
            } else {
                self.params.floor_track * 0.15
            };
            self.noise_db += alpha * (self.level_db - self.noise_db);
        } else if self.level_db < self.noise_db + 3.0 {
            self.noise_db += 0.01 * (self.level_db - self.noise_db);
        }
        self.noise_db = self.noise_db.clamp(-100.0, -10.0);

        self.speech
    }

    pub fn reset(&mut self) {
        self.noise_db = -70.0;
        self.speech = false;
        self.hangover = 0;
        self.confidence = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(amp: f32, freq: f32, n: usize) -> Vec<f32> {
        (0..n)
            .map(|i| amp * (std::f32::consts::TAU * freq * i as f32 / 48_000.0).sin())
            .collect()
    }

    #[test]
    fn detects_speech_after_silence() {
        let mut vad = Vad::new(VadParams::default());
        for _ in 0..40 {
            vad.process(&frame(0.001, 400.0, 960));
        }
        assert!(!vad.is_speech());
        for _ in 0..5 {
            vad.process(&frame(0.2, 300.0, 960));
        }
        assert!(vad.is_speech(), "loud voiced signal must be detected");
        assert!(vad.confidence() > 0.5);
    }

    #[test]
    fn hangover_holds_then_releases() {
        let mut vad = Vad::new(VadParams::default());
        for _ in 0..40 {
            vad.process(&frame(0.001, 400.0, 960));
        }
        for _ in 0..5 {
            vad.process(&frame(0.2, 300.0, 960));
        }
        assert!(vad.is_speech());
        // One quiet frame is inside the hangover window.
        vad.process(&frame(0.0005, 400.0, 960));
        assert!(vad.is_speech(), "hangover should keep speech flag");
        for _ in 0..60 {
            vad.process(&frame(0.0005, 400.0, 960));
        }
        assert!(!vad.is_speech(), "should release after the hangover");
    }
}
