use nexus_audio::capture::CaptureShared;
use nexus_audio::dsp::denoise::{DenoiseParams, SpectralDenoiser};
use nexus_audio::engine::{AudioEngine, EngineConfig};
use nexus_audio::worker::AudioHandle;
use std::time::{Duration, Instant};

#[test]
fn probe_spectral_denoiser_zero_silent_impulse() {
    let mut denoise = SpectralDenoiser::new(48_000, DenoiseParams::default());

    // Zero-length slice must not panic.
    let mut empty: [f32; 0] = [];
    denoise.process(&mut empty, false);
    denoise.process(&mut empty, true);

    // Silent input must stay finite and bounded.
    let mut silence = vec![0.0f32; 960];
    for i in 0..20 {
        silence.fill(0.0);
        denoise.process(&mut silence, i % 2 == 0);
        assert!(silence.iter().all(|s| s.is_finite() && s.abs() < 1e-6));
    }

    // Impulse input (max amplitude 1.0) must stay finite and bounded.
    let mut impulse = vec![0.0f32; 960];
    impulse[0] = 1.0;
    denoise.process(&mut impulse, true);
    assert!(impulse.iter().all(|s| s.is_finite() && s.abs() <= 1.5));

    // Odd / tiny non-HOP sizes
    let mut odd = vec![0.25f32; 7];
    denoise.process(&mut odd, false);
    assert!(odd.iter().all(|s| s.is_finite()));
}

#[test]
fn probe_audio_engine_rapid_select_input_and_backlog_overflow() {
    let mut engine = AudioEngine::new(EngineConfig::default());
    let shared = CaptureShared::default();

    // Rapid select_input switching
    for i in 0..10 {
        let name = if i % 2 == 0 {
            None
        } else {
            Some(format!("__nonexistent_{i}__"))
        };
        let _ = engine.select_input(name);
    }

    // Backlog overflow: push 300k samples (> 96_000 ring cap)
    let huge = vec![0.3f32; 120_000];
    shared.push_f32(&huge, 1);
    assert!(shared.buffered() <= 96_000);

    // Drain via tick/drain_idle without panic
    engine.drain_idle();
    let _ = engine.tick();
}

#[test]
fn probe_audio_handle_concurrent_snapshot_refresh_in_voice() {
    let handle = std::sync::Arc::new(AudioHandle::spawn(EngineConfig::default()));
    let mut threads = Vec::new();

    for t in 0..4 {
        let h = handle.clone();
        threads.push(std::thread::spawn(move || {
            let start = Instant::now();
            while start.elapsed() < Duration::from_millis(300) {
                let _ = h.in_voice();
                let _ = h.snapshot();
                if t == 0 {
                    h.refresh_devices();
                } else {
                    let _ = h.devices();
                }
            }
        }));
    }

    for th in threads {
        th.join().unwrap();
    }
}
