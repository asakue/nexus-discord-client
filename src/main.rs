//! Nexus — a fully themeable Discord client written in Rust.
//!
//! `nexus` starts the GUI. `nexus --selftest` exercises the audio pipeline on
//! synthetic input so you can verify the DSP chain without joining a call.

mod net;

use clap::Parser;
use eframe::egui;
use nexus_audio::{AudioEngine, DspConfig, EngineConfig, VoiceProcessor};
use nexus_ui::{NexusApp, Prefs};
use std::sync::{mpsc, Arc, OnceLock};
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(
    name = "nexus",
    version,
    about = "Nexus — a themeable Discord client in Rust",
    long_about = None
)]
struct Cli {
    /// Discord account token. Defaults to the saved one. Prefer DISCORD_TOKEN.
    #[arg(long, env = "DISCORD_TOKEN")]
    token: Option<String>,

    /// Theme to start with (see the theme folder).
    #[arg(long)]
    theme: Option<String>,

    /// Directory to load `*.toml` themes from.
    #[arg(long)]
    theme_dir: Option<std::path::PathBuf>,

    /// Directory for preferences and themes.
    #[arg(long)]
    config_dir: Option<std::path::PathBuf>,

    /// Start the QR sign-in flow as soon as the window opens.
    #[arg(long)]
    qr: bool,

    /// Open Discord's login page in a browser on start and collect the token.
    #[arg(long)]
    browser: bool,

    /// Run the headless audio self-test and exit.
    #[arg(long)]
    selftest: bool,

    /// Export a named theme to a standalone TOML file and exit.
    #[arg(long, num_args = 2, value_names = ["NAME", "FILE"])]
    theme_export: Option<Vec<String>>,

    /// Import a theme TOML file into the theme directory and exit.
    #[arg(long, value_name = "FILE")]
    theme_import: Option<std::path::PathBuf>,

    /// Log filter, e.g. `info`, `nexus=debug`.
    #[arg(long, default_value = "warn,nexus=info")]
    log: String,
}

/// Screen size in points, best effort; `None` when the platform will not say.
fn run_native_monitor() -> Result<Option<(f32, f32)>, String> {
    // eframe exposes the monitor only after the window exists, so use the winapi
    // through `user32` for the primary display instead.
    #[cfg(target_os = "windows")]
    {
        unsafe extern "system" {
            fn GetSystemMetrics(index: i32) -> i32;
            fn GetDpiForSystem() -> u32;
        }
        let (w, h, dpi) = unsafe {
            (
                GetSystemMetrics(0) as f32,
                GetSystemMetrics(1) as f32,
                GetDpiForSystem() as f32 / 96.0,
            )
        };
        if dpi > 0.0 {
            return Ok(Some((w / dpi, h / dpi)));
        }
        Ok(Some((w, h)))
    }
    #[cfg(not(target_os = "windows"))]
    {
        Ok(None)
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();

    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::new(&cli.log))
        .with_target(false)
        .compact()
        .init();

    if let Some(dir) = &cli.config_dir {
        std::env::set_var("NEXUS_CONFIG_DIR", dir);
    }
    if let Some(theme) = &cli.theme {
        std::env::set_var("NEXUS_THEME", theme);
    }
    if let Some(dir) = &cli.theme_dir {
        std::fs::create_dir_all(dir)?;
        std::env::set_var("NEXUS_THEME_DIR", dir);
    }
    nexus_ui::theme::ensure_config_dir();

    if let Some(args) = &cli.theme_export {
        let name = &args[0];
        let dest = std::path::Path::new(&args[1]);
        let mut mgr = nexus_ui::theme::ThemeManager::new(nexus_ui::theme::theme_dir());
        let Some(idx) = mgr
            .themes
            .iter()
            .position(|t| t.name.eq_ignore_ascii_case(name))
        else {
            return Err(format!("theme {name:?} not found").into());
        };
        mgr.active = idx;
        mgr.active_theme().export_to_path(dest)?;
        println!(
            "exported theme {:?} to {}",
            mgr.active_theme().name,
            dest.display()
        );
        return Ok(());
    }
    if let Some(src) = &cli.theme_import {
        let mut mgr = nexus_ui::theme::ThemeManager::new(nexus_ui::theme::theme_dir());
        let name = mgr.import_from_path(src)?;
        println!("imported theme {name:?} into {}", mgr.dir.display());
        return Ok(());
    }

    if cli.selftest {
        return run_selftest();
    }

    let mut prefs = Prefs::load();
    let token = cli
        .token
        .clone()
        .filter(|t| !t.trim().is_empty())
        .or_else(|| Some(prefs.token.clone()).filter(|t| !t.trim().is_empty()));

    let waker: Arc<OnceLock<egui::Context>> = Arc::new(OnceLock::new());
    let (evt_tx, evt_rx) = mpsc::channel();
    let mut net_handle = net::spawn(evt_tx, waker.clone());
    let cmd_tx = net_handle.cmd_tx.clone();

    // Hand the saved token to the worker so the client reconnects on start.
    if let Some(token) = token {
        prefs.token = token.clone();
        let _ = cmd_tx.send(nexus_ui::UiCommand::Login { token });
    } else if cli.qr {
        let _ = cmd_tx.send(nexus_ui::UiCommand::LoginQr);
    } else if cli.browser {
        let _ = cmd_tx.send(nexus_ui::UiCommand::LoginBrowser);
    }

    // Fit the saved size into the current monitor, so a 125% scale does not
    // push the composer off the bottom of the screen.
    let mut size = prefs.window;
    if let Ok(Some(monitor)) = run_native_monitor() {
        let max_w = (monitor.0 * 0.92).max(900.0);
        let max_h = (monitor.1 * 0.90).max(600.0);
        size[0] = size[0].min(max_w);
        size[1] = size[1].min(max_h);
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            // Discord-стиль: своя рамка и свои кнопки окна.
            .with_decorations(false)
            .with_inner_size([size[0].max(900.0), size[1].max(600.0)])
            .with_min_inner_size([860.0, 560.0])
            .with_title("Nexus"),
        centered: true,
        ..Default::default()
    };

    let theme_dir = cli.theme_dir.clone();
    let app_waker = waker.clone();
    eframe::run_native(
        "Nexus",
        options,
        Box::new(move |cc| {
            let _ = app_waker.set(cc.egui_ctx.clone());
            if let Some(dir) = theme_dir {
                std::env::set_var("NEXUS_THEME_DIR", dir);
            }
            Ok(Box::new(NexusApp::new(cc, cmd_tx, evt_rx, prefs)))
        }),
    )
    .map_err(|e| format!("could not start the window: {e}"))?;

    net_handle.shutdown();
    Ok(())
}

/// Headless verification of the DSP chain: synthetic noise, then synthetic
/// speech, plus whatever audio devices the machine actually has.
fn run_selftest() -> Result<(), Box<dyn std::error::Error>> {
    println!("Nexus audio self-test\n=====================");

    let inputs = AudioEngine::input_devices();
    let outputs = AudioEngine::output_devices();
    println!("input devices:  {}", inputs.len());
    for device in &inputs {
        println!(
            "  - {}{}",
            device.name,
            if device.is_default { "  (default)" } else { "" }
        );
    }
    println!("output devices: {}", outputs.len());
    for device in &outputs {
        println!(
            "  - {}{}",
            device.name,
            if device.is_default { "  (default)" } else { "" }
        );
    }

    // --- DSP chain on synthetic audio -------------------------------
    let mut processor = VoiceProcessor::new(48_000, DspConfig::default());
    let mut seed = 0x1234_5678u32;
    let mut noise_only = Vec::new();
    let mut speech = Vec::new();

    for block in 0..200 {
        let speaking = block % 25 < 18;
        let mut frame: Vec<f32> = (0..960)
            .map(|i| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let noise = ((seed >> 8) as f32 / 8_388_608.0 - 1.0) * 0.03;
                let t = (block * 960 + i) as f32 / 48_000.0;
                let voice = if speaking {
                    let mut sum = 0.0;
                    for h in 1..=7 {
                        sum +=
                            (0.3 / h as f32) * (std::f32::consts::TAU * 140.0 * h as f32 * t).sin();
                    }
                    sum * 0.5
                } else {
                    0.0
                };
                noise + voice
            })
            .collect();
        let stats = processor.process(&mut frame);
        if block > 100 {
            if speaking {
                speech.push(stats);
            } else {
                noise_only.push(stats);
            }
        }
    }

    let avg = |list: &[nexus_audio::FrameStats], f: fn(&nexus_audio::FrameStats) -> f32| {
        if list.is_empty() {
            return 0.0;
        }
        list.iter().map(f).sum::<f32>() / list.len() as f32
    };

    println!(
        "speech frames:  {}  in {:.1} dB -> out {:.1} dB  (gain {:+.1} dB)",
        speech.len(),
        avg(&speech, |s| s.input_db),
        avg(&speech, |s| s.output_db),
        avg(&speech, |s| s.gain_db),
    );
    println!(
        "silence frames: {}  out {:.1} dB  (noise suppression {:.1} dB)",
        noise_only.len(),
        avg(&noise_only, |s| s.output_db),
        avg(&noise_only, |s| s.reduction_db),
    );
    println!(
        "estimated noise floor: {:.1} dBFS",
        avg(&speech, |s| s.noise_db)
    );

    // --- codec roundtrip & latency benchmark ------------------------
    let mut codec = nexus_audio::codec::default_codec();
    let mut samples_ms = Vec::with_capacity(50);
    let mut decoded = Vec::with_capacity(960);
    let tone: Vec<f32> = (0..960)
        .map(|i| 0.35 * (std::f32::consts::TAU * 440.0 * i as f32 / 48_000.0).sin())
        .collect();
    for _ in 0..50 {
        let t0 = std::time::Instant::now();
        let packet = codec.encode(&tone)?;
        decoded.clear();
        codec.decode(&packet, &mut decoded)?;
        samples_ms.push(t0.elapsed().as_secs_f32() * 1000.0);
    }
    samples_ms.sort_by(|a, b| a.total_cmp(b));
    let p95 = samples_ms[(samples_ms.len() * 95 / 100).min(samples_ms.len() - 1)];
    println!(
        "codec = {}  (50-frame roundtrip p95: {:.2} ms)",
        codec.name(),
        p95
    );

    // --- DAVE E2EE session init check -------------------------------
    let dave = nexus_core::voice::DaveContext::new(1001, 2002, 1);
    println!(
        "dave = v{} {}",
        dave.protocol_version(),
        if dave.protocol_version() > 0 {
            "ready"
        } else {
            "unavailable"
        }
    );

    // --- devices ----------------------------------------------------
    let mut engine = AudioEngine::new(EngineConfig::default());
    match engine.start() {
        Ok(()) => {
            println!(
                "audio opened: mic = {}, speakers = {}, codec = {}",
                engine.mic_name().unwrap_or("?"),
                engine.speaker_name().unwrap_or("?"),
                engine.codec_name()
            );
            for _ in 0..20 {
                engine.tick();
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            let stats = engine.last_stats();
            println!(
                "live input level: {:.1} dBFS, peak {:.3}",
                stats.input_db,
                engine.mic_peak()
            );
        }
        Err(e) => {
            println!("audio devices unavailable ({e}) — DSP was still verified above");
        }
    }
    println!("\nself-test complete");
    Ok(())
}
