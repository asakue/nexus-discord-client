//! Settings window, theme studio and the live voice/DSP bar.

use crate::prefs::Prefs;
use crate::theme::{Color, Metrics, Theme, ThemeManager};
use crate::widgets;
use eframe::egui::{
    self, Color32, ComboBox, Context, RichText, Slider, Stroke, Ui,
};
use nexus_audio::{AudioEngine, DspConfig};
use nexus_core::models::User;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    Audio,
    Voice,
    Appearance,
    Theme,
    Account,
}

pub struct SettingsState {
    pub open: bool,
    pub tab: SettingsTab,
    pub status: Option<String>,
    pub new_name: String,
    pub dsp_before: DspConfig,
}

impl Default for SettingsState {
    fn default() -> Self {
        SettingsState {
            open: false,
            tab: SettingsTab::Audio,
            status: None,
            new_name: "My theme".into(),
            dsp_before: DspConfig::default(),
        }
    }
}

/// Which voice action the bar wants the caller to perform.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VoiceAction {
    None,
    Join(nexus_core::Id),
    Leave,
}

fn section(ui: &mut Ui, theme: &Theme, title: &str) {
    ui.add_space(6.0);
    ui.label(
        RichText::new(title.to_uppercase())
            .size(theme.metrics.font_small - 1.0)
            .strong()
            .color(theme.palette.text_faint.0),
    );
    ui.add_space(2.0);
}

fn help(ui: &mut Ui, theme: &Theme, text: &str) {
    ui.label(
        RichText::new(text)
            .size(theme.metrics.font_small - 1.0)
            .color(theme.palette.text_faint.0),
    );
}

// ---------------------------------------------------------------- settings --

pub fn settings_window(
    ctx: &Context,
    state: &mut SettingsState,
    themes: &mut ThemeManager,
    prefs: &mut Prefs,
    engine: &mut AudioEngine,
    me: Option<&User>,
    logout: &mut bool,
) {
    if !state.open {
        return;
    }
    let theme = themes.active_theme().clone();
    let mut open = state.open;
    egui::Window::new("Settings")
        .open(&mut open)
        .resizable(true)
        .default_width(560.0)
        .default_height(520.0)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                for (tab, label) in [
                    (SettingsTab::Audio, "Audio"),
                    (SettingsTab::Voice, "Voice processing"),
                    (SettingsTab::Appearance, "Appearance"),
                    (SettingsTab::Theme, "Theme studio"),
                    (SettingsTab::Account, "Account"),
                ] {
                    let selected = state.tab == tab;
                    let text = RichText::new(label).color(if selected {
                        theme.palette.accent.0
                    } else {
                        theme.palette.text_muted.0
                    });
                    if ui.selectable_label(selected, text).clicked() {
                        state.tab = tab;
                    }
                }
            });
            ui.separator();
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                match state.tab {
                    SettingsTab::Audio => audio_tab(ui, &theme, prefs, engine),
                    SettingsTab::Voice => voice_tab(ui, &theme, prefs, engine, state),
                    SettingsTab::Appearance => appearance_tab(ui, &theme, themes, prefs),
                    SettingsTab::Theme => theme_studio(ui, &theme, themes, state),
                    SettingsTab::Account => account_tab(ui, &theme, prefs, me, logout),
                }
            });
        });
    state.open = open;
    if let Some(status) = state.status.clone() {
        ui_status(ctx, &theme, &status);
    }
}

fn ui_status(ctx: &Context, theme: &Theme, status: &str) {
    egui::Area::new(egui::Id::unique("settings-status"))
        .anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -12.0))
        .show(ctx, |ui| {
            egui::Frame::NONE
                .fill(theme.palette.bg_elevated.0)
                .stroke(Stroke::new(1.0, theme.palette.border.0))
                .corner_radius(egui::CornerRadius::same(8))
                .inner_margin(egui::Margin::symmetric(12, 6))
                .show(ui, |ui| {
                    ui.label(RichText::new(status).color(theme.palette.text.0));
                });
        });
}

fn audio_tab(ui: &mut Ui, theme: &Theme, prefs: &mut Prefs, engine: &mut AudioEngine) {
    let inputs = AudioEngine::input_devices();
    let outputs = AudioEngine::output_devices();

    section(ui, theme, "Input device");
    let current = engine
        .mic_name()
        .map(str::to_string)
        .or_else(|| prefs.input_device.clone());
    ComboBox::from_id_salt("input-device")
        .width(ui.available_width() - 20.0)
        .selected_text(current.clone().unwrap_or_else(|| "System default".into()))
        .show_ui(ui, |ui| {
            if ui
                .selectable_label(prefs.input_device.is_none(), "System default")
                .clicked()
            {
                let _ = engine.select_input(None);
                prefs.input_device = None;
            }
            for device in &inputs {
                let label = if device.is_default {
                    format!("{}  ·  default", device.name)
                } else {
                    device.name.clone()
                };
                if ui
                    .selectable_label(prefs.input_device.as_deref() == Some(&device.name), label)
                    .clicked()
                {
                    match engine.select_input(Some(device.name.clone())) {
                        Ok(()) => {
                            prefs.input_device = Some(device.name.clone());
                        }
                        Err(e) => tracing::warn!(%e, "could not open microphone"),
                    }
                }
            }
        });

    section(ui, theme, "Output device");
    let current_out = engine
        .speaker_name()
        .map(str::to_string)
        .or_else(|| prefs.output_device.clone());
    ComboBox::from_id_salt("output-device")
        .width(ui.available_width() - 20.0)
        .selected_text(current_out.unwrap_or_else(|| "System default".into()))
        .show_ui(ui, |ui| {
            if ui
                .selectable_label(prefs.output_device.is_none(), "System default")
                .clicked()
            {
                let _ = engine.select_output(None);
                prefs.output_device = None;
            }
            for device in &outputs {
                let label = if device.is_default {
                    format!("{}  ·  default", device.name)
                } else {
                    device.name.clone()
                };
                if ui
                    .selectable_label(prefs.output_device.as_deref() == Some(&device.name), label)
                    .clicked()
                {
                    match engine.select_output(Some(device.name.clone())) {
                        Ok(()) => prefs.output_device = Some(device.name.clone()),
                        Err(e) => tracing::warn!(%e, "could not open speakers"),
                    }
                }
            }
        });

    section(ui, theme, "Volume");
    let mut volume = prefs.volume;
    if ui
        .add(Slider::new(&mut volume, 0.0..=2.0).text("output gain").suffix("×"))
        .changed()
    {
        prefs.volume = volume;
        engine.set_volume(volume);
    }
    help(ui, theme, "1.0 is unity gain; 2.0 is +6 dB.");

    section(ui, theme, "Jitter buffer");
    let mut jitter = prefs.jitter_target.clamp(1, 12);
    if ui
        .add(Slider::new(&mut jitter, 1..=12).text("target depth").suffix(" pkts"))
        .changed()
    {
        prefs.jitter_target = jitter;
    }
    help(ui, theme, "Each packet is 20 ms. Lower = less latency, more drop-outs.");

    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!(
                "microphone: {}   ·   codec: {}",
                engine.mic_name().unwrap_or("closed"),
                engine.codec_name()
            ))
            .size(theme.metrics.font_small)
            .color(theme.palette.text_faint.0),
        );
    });
}

fn voice_tab(
    ui: &mut Ui,
    theme: &Theme,
    prefs: &mut Prefs,
    engine: &mut AudioEngine,
    state: &mut SettingsState,
) {
    let stats = engine.last_stats();
    let mut dsp = prefs.dsp.clone();
    let mut changed = false;

    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Live meters")
                .strong()
                .color(theme.palette.text.0),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("Reset to defaults").clicked() {
                dsp = DspConfig::default();
                changed = true;
            }
        });
    });
    widgets::level_meter(ui, ui.available_width(), stats.input_db, engine.mic_peak(), theme);
    ui.horizontal(|ui| {
        let item = |ui: &mut Ui, label: &str, value: String, color: Color32| {
            ui.label(
                RichText::new(format!("{label} {value}"))
                    .size(theme.metrics.font_small)
                    .color(color),
            );
            ui.add_space(8.0);
        };
        item(ui, "in", format!("{:.0} dB", stats.input_db), theme.palette.text_muted.0);
        item(ui, "out", format!("{:.0} dB", stats.output_db), theme.palette.text_muted.0);
        item(ui, "snr", format!("{:.0} dB", stats.snr_db), theme.palette.text_muted.0);
        item(ui, "gain", format!("{:+.1} dB", stats.gain_db), theme.palette.accent.0);
        item(ui, "ns", format!("{:.0} dB", stats.reduction_db), theme.palette.success.0);
        item(ui, "floor", format!("{:.0} dB", stats.noise_db), theme.palette.text_faint.0);
    });
    widgets::history_bars(
        ui,
        &engine.level_history(),
        egui::vec2(ui.available_width(), 34.0),
        theme,
    );
    ui.horizontal(|ui| {
        widgets::chip(
            ui,
            if stats.speech { "SPEECH" } else { "silence" },
            if stats.speech {
                theme.palette.on_accent.0
            } else {
                theme.palette.text_faint.0
            },
            if stats.speech {
                theme.palette.success.0
            } else {
                theme.palette.bg_elevated.0
            },
        );
        widgets::chip(
            ui,
            if stats.gate_open { "gate open" } else { "gate closed" },
            theme.palette.text_muted.0,
            theme.palette.bg_elevated.0,
        );
        if stats.clipping {
            widgets::chip(
                ui,
                "CLIPPING",
                theme.palette.on_accent.0,
                theme.palette.danger.0,
            );
        }
    });

    section(ui, theme, "Noise suppression");
    changed |= ui
        .checkbox(&mut dsp.denoise.enabled, "spectral noise suppression")
        .changed();
    if dsp.denoise.enabled {
        changed |= ui
            .add(
                Slider::new(&mut dsp.denoise.strength, 0.0..=1.0)
                    .text("strength")
                    .fixed_decimals(2),
            )
            .changed();
        changed |= ui
            .add(
                Slider::new(&mut dsp.denoise.floor_db, -40.0..=0.0)
                    .text("residual floor")
                    .suffix(" dB"),
            )
            .changed();
        changed |= ui
            .add(
                Slider::new(&mut dsp.denoise.adapt_rate, 0.05..=1.0)
                    .text("adaptation")
                    .fixed_decimals(2),
            )
            .changed();
        help(
            ui,
            theme,
            "Minimum-statistics tracking over a 1 s window plus a Wiener gain in the STFT domain.",
        );
    }

    section(ui, theme, "Noise gate");
    changed |= ui
        .checkbox(&mut dsp.gate.enabled, "gate")
        .changed();
    changed |= ui
        .add(
            Slider::new(&mut dsp.gate.threshold_db, -70.0..=-20.0)
                .text("threshold")
                .suffix(" dB"),
        )
        .changed();
    changed |= ui
        .add(
            Slider::new(&mut dsp.gate.hysteresis_db, 0.0..=18.0)
                .text("hysteresis")
                .suffix(" dB"),
        )
        .changed();
    changed |= ui
        .add(
            Slider::new(&mut dsp.gate.hold_ms, 0.0..=400.0)
                .text("hold")
                .suffix(" ms"),
        )
        .changed();
    changed |= ui
        .add(
            Slider::new(&mut dsp.gate.release_ms, 10.0..=600.0)
                .text("release")
                .suffix(" ms"),
        )
        .changed();

    section(ui, theme, "Automatic gain control");
    changed |= ui.checkbox(&mut dsp.agc.enabled, "AGC").changed();
    changed |= ui
        .add(
            Slider::new(&mut dsp.agc.target_db, -30.0..=-8.0)
                .text("target loudness")
                .suffix(" dBFS"),
        )
        .changed();
    changed |= ui
        .add(
            Slider::new(&mut dsp.agc.max_gain_db, 0.0..=36.0)
                .text("max boost")
                .suffix(" dB"),
        )
        .changed();
    changed |= ui
        .add(
            Slider::new(&mut dsp.agc.limiter_ceiling_db, -6.0..=0.0)
                .text("limiter ceiling")
                .suffix(" dB"),
        )
        .changed();

    section(ui, theme, "Equaliser");
    changed |= ui.checkbox(&mut dsp.eq.enabled, "EQ").changed();
    changed |= ui
        .add(
            Slider::new(&mut dsp.eq.high_pass_hz, 20.0..=300.0)
                .text("high pass")
                .suffix(" Hz"),
        )
        .changed();
    changed |= ui
        .add(
            Slider::new(&mut dsp.eq.low_gain_db, -12.0..=12.0)
                .text("low band")
                .suffix(" dB"),
        )
        .changed();
    changed |= ui
        .add(
            Slider::new(&mut dsp.eq.mid_gain_db, -12.0..=12.0)
                .text("mid band")
                .suffix(" dB"),
        )
        .changed();
    changed |= ui
        .add(
            Slider::new(&mut dsp.eq.high_gain_db, -12.0..=12.0)
                .text("high band")
                .suffix(" dB"),
        )
        .changed();
    let mut dehum = dsp.eq.dehum_hz > 20.0;
    if ui.checkbox(&mut dehum, "mains hum notch").changed() {
        dsp.eq.dehum_hz = if dehum { 50.0 } else { 0.0 };
        changed = true;
    }
    if dehum {
        changed |= ui
            .add(
                Slider::new(&mut dsp.eq.dehum_hz, 50.0..=60.0)
                    .text("hum frequency")
                    .suffix(" Hz"),
            )
            .changed();
    }
    widgets::eq_curve(ui, engine.processor(), theme, 90.0);

    section(ui, theme, "Levels");
    changed |= ui
        .add(
            Slider::new(&mut dsp.input_gain_db, -24.0..=24.0)
                .text("input trim")
                .suffix(" dB"),
        )
        .changed();
    changed |= ui
        .add(
            Slider::new(&mut dsp.output_gain_db, -24.0..=12.0)
                .text("output trim")
                .suffix(" dB"),
        )
        .changed();

    if changed {
        prefs.dsp = dsp.clone();
        engine.set_dsp(dsp);
        state.dsp_before = prefs.dsp.clone();
    }
    if ui.button("Revert changes").clicked() {
        prefs.dsp = state.dsp_before.clone();
        engine.set_dsp(state.dsp_before.clone());
    }
}

fn appearance_tab(
    ui: &mut Ui,
    theme: &Theme,
    themes: &mut ThemeManager,
    prefs: &mut Prefs,
) {
    section(ui, theme, "Theme");
    let ctx = ui.ctx().clone();
    let mut picked: Option<usize> = None;
    for (idx, candidate) in themes.themes.iter().enumerate() {
        let selected = idx == themes.active;
        let response = egui::Frame::NONE
            .fill(if selected {
                theme.palette.accent.alpha(0.12)
            } else {
                theme.palette.bg_elevated.alpha(0.4)
            })
            .stroke(Stroke::new(
                if selected { 1.5 } else { 1.0 },
                if selected {
                    theme.palette.accent.0
                } else {
                    theme.palette.border.0
                },
            ))
            .corner_radius(egui::CornerRadius::same(theme.metrics.radius_small as u8))
            .inner_margin(egui::Margin::symmetric(10, 8))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    widgets::swatches(ui, &candidate.swatches(), 14.0);
                    ui.add_space(8.0);
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new(&candidate.name)
                                .color(theme.palette.text.0)
                                .strong(),
                        );
                        let kind = if candidate.dark { "dark" } else { "light" };
                        let origin = if candidate.builtin {
                            "built-in"
                        } else {
                            "from disk"
                        };
                        ui.label(
                            RichText::new(format!("{kind} · {origin} · {}", candidate.author))
                                .size(theme.metrics.font_small - 1.0)
                                .color(theme.palette.text_faint.0),
                        );
                    });
                });
            })
            .response;
        if response.interact(egui::Sense::click()).clicked() {
            picked = Some(idx);
        }
    }
    if let Some(idx) = picked {
        themes.active = idx;
        prefs.theme = themes.themes[idx].name.clone();
        themes.active_theme().apply(&ctx);
    }

    ui.add_space(10.0);
    ui.horizontal(|ui| {
        if ui.button("Reload themes from disk").clicked() {
            themes.reload();
        }
        if ui.button("Open theme folder").clicked() {
            let dir = themes.dir.clone();
            let _ = std::fs::create_dir_all(&dir);
            let _ = opener(&dir);
        }
    });
    help(
        ui,
        theme,
        &format!("Themes live in {}", themes.dir.display()),
    );

    section(ui, theme, "Metrics");
    let ctx = ui.ctx().clone();
    let metrics = &mut themes.active_theme_mut().metrics;
    let mut changed = false;
    changed |= ui
        .add(Slider::new(&mut metrics.radius, 0.0..=24.0).text("corner radius"))
        .changed();
    changed |= ui
        .add(Slider::new(&mut metrics.spacing, 2.0..=18.0).text("spacing"))
        .changed();
    changed |= ui
        .add(Slider::new(&mut metrics.font_body, 11.0..=19.0).text("body font"))
        .changed();
    changed |= ui
        .add(Slider::new(&mut metrics.font_heading, 13.0..=26.0).text("heading font"))
        .changed();
    changed |= ui
        .add(Slider::new(&mut metrics.message_gap, 0.0..=24.0).text("message gap"))
        .changed();

    section(ui, theme, "Effects");
    let effects = &mut themes.active_theme_mut().effects;
    changed |= ui.checkbox(&mut effects.glow, "hover glow").changed();
    changed |= ui.checkbox(&mut effects.shadows, "shadows").changed();
    changed |= ui.checkbox(&mut effects.animations, "animations").changed();
    changed |= ui.checkbox(&mut effects.gradient, "gradients").changed();
    changed |= ui
        .add(Slider::new(&mut effects.transparency, 0.0..=0.85).text("panel transparency"))
        .changed();
    changed |= ui
        .add(Slider::new(&mut effects.text_contrast, 0.6..=1.4).text("text contrast"))
        .changed();

    if changed {
        themes.active_theme().apply(&ctx);
    }
}

fn theme_studio(ui: &mut Ui, theme: &Theme, themes: &mut ThemeManager, state: &mut SettingsState) {
    let ctx = ui.ctx().clone();
    section(ui, theme, "Colours");
    help(
        ui,
        theme,
        "Every colour is a live token. Changes apply immediately; save to keep them.",
    );

    let mut changed = false;
    {
        // Split the palette into two columns so the list stays readable.
        let p = &mut themes.active_theme_mut().palette;
        let mut row = |ui: &mut Ui, label: &str, color: &mut Color| {
            ui.horizontal(|ui| {
                let mut c: Color32 = color.0;
                if ui.color_edit_button_srgba(&mut c).changed() {
                    *color = Color(c);
                    changed = true;
                }
                ui.label(
                    RichText::new(label)
                        .size(theme.metrics.font_small)
                        .color(theme.palette.text_muted.0),
                );
            });
        };
        egui::Grid::new("palette-grid").num_columns(2).show(ui, |ui| {
            row(ui, "background", &mut p.bg);
            row(ui, "text", &mut p.text);
            ui.end_row();
            row(ui, "panel", &mut p.bg_panel);
            row(ui, "muted text", &mut p.text_muted);
            ui.end_row();
            row(ui, "elevated", &mut p.bg_elevated);
            row(ui, "faint text", &mut p.text_faint);
            ui.end_row();
            row(ui, "input", &mut p.bg_input);
            row(ui, "accent", &mut p.accent);
            ui.end_row();
            row(ui, "hover", &mut p.hover);
            row(ui, "accent hover", &mut p.accent_hover);
            ui.end_row();
            row(ui, "active", &mut p.active);
            row(ui, "on accent", &mut p.on_accent);
            ui.end_row();
            row(ui, "border", &mut p.border);
            row(ui, "link", &mut p.link);
            ui.end_row();
            row(ui, "success", &mut p.success);
            row(ui, "warning", &mut p.warning);
            ui.end_row();
            row(ui, "danger", &mut p.danger);
            row(ui, "mention bg", &mut p.mention_bg);
            ui.end_row();
            row(ui, "selection", &mut p.selection);
            row(ui, "shadow", &mut p.shadow);
            ui.end_row();
        });
    }

    let m: &mut Metrics = &mut themes.active_theme_mut().metrics;
    section(ui, theme, "Layout");
    changed |= ui
        .add(Slider::new(&mut m.rail_width, 56.0..=110.0).text("guild rail"))
        .changed();
    changed |= ui
        .add(Slider::new(&mut m.sidebar_width, 180.0..=340.0).text("channel list"))
        .changed();
    changed |= ui
        .add(Slider::new(&mut m.member_width, 150.0..=300.0).text("member list"))
        .changed();
    changed |= ui
        .add(Slider::new(&mut m.avatar, 24.0..=56.0).text("avatar size"))
        .changed();
    changed |= ui
        .add(Slider::new(&mut m.row_height, 18.0..=38.0).text("row height"))
        .changed();
    changed |= ui
        .add(Slider::new(&mut m.border_width, 0.0..=3.0).text("border width"))
        .changed();
    changed |= ui
        .add(Slider::new(&mut m.font_title, 16.0..=34.0).text("title font"))
        .changed();
    changed |= ui
        .add(Slider::new(&mut m.font_small, 9.0..=16.0).text("small font"))
        .changed();

    if changed {
        themes.active_theme().apply(&ctx);
    }

    section(ui, theme, "File");
    ui.horizontal(|ui| {
        if ui.button("Save").clicked() {
            match themes.save_active() {
                Ok(path) => state.status = Some(format!("saved {}", path.display())),
                Err(e) => state.status = Some(format!("save failed: {e}")),
            }
        }
        if ui.button("Duplicate as new").clicked() {
            let name = state.new_name.clone();
            if name.trim().is_empty() {
                state.status = Some("give the theme a name first".into());
            } else {
                match themes.duplicate_active(&name) {
                    Ok(path) => state.status = Some(format!("created {}", path.display())),
                    Err(e) => state.status = Some(format!("could not write the theme: {e}")),
                }
                themes.active_theme().apply(&ctx);
            }
        }
    });
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut state.new_name)
                .hint_text("new theme name")
                .desired_width(200.0),
        );
        if ui.button("Delete").clicked() {
            match themes.delete_active() {
                Some(Ok(())) => state.status = Some("theme deleted".into()),
                Some(Err(e)) => state.status = Some(format!("delete failed: {e}")),
                None => state.status = Some("built-in themes cannot be deleted".into()),
            }
            themes.active_theme().apply(&ctx);
        }
    });
    if ui.button("Reload from disk (discard edits)").clicked() {
        let active = themes.active_theme().name.clone();
        themes.reload();
        themes.select_by_name(&active);
        themes.active_theme().apply(&ctx);
        state.status = Some("themes reloaded".into());
    }
}

fn account_tab(
    ui: &mut Ui,
    theme: &Theme,
    prefs: &mut Prefs,
    me: Option<&User>,
    logout: &mut bool,
) {
    section(ui, theme, "Signed in as");
    match me {
        Some(user) => {
            ui.horizontal(|ui| {
                widgets::avatar(
                    ui,
                    user.display_name(),
                    Color32::from_rgb(0x58, 0x65, 0xF2),
                    42.0,
                    None,
                );
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new(user.display_name())
                            .strong()
                            .color(theme.palette.text.0),
                    );
                    ui.label(
                        RichText::new(format!("{} · id {}", user.handle(), user.id))
                            .size(theme.metrics.font_small)
                            .color(theme.palette.text_faint.0),
                    );
                });
            });
        }
        None => {
            ui.label(RichText::new("not connected").color(theme.palette.text_muted.0));
        }
    }

    section(ui, theme, "Credentials");
    ui.checkbox(&mut prefs.remember_token, "remember the token on this machine");
    help(
        ui,
        theme,
        "The token is stored unencrypted in prefs.json. Turn this off on shared machines.",
    );
    if !prefs.remember_token && !prefs.token.is_empty() {
        if ui.button("Forget token now").clicked() {
            prefs.token.clear();
            prefs.save();
        }
    }
    ui.add_space(10.0);
    if ui.button("Sign out").clicked() {
        *logout = true;
    }
}

// -------------------------------------------------------------- voice bar --

pub struct VoiceBarState {
    pub guild: Option<nexus_core::Id>,
    pub channel: Option<nexus_core::Id>,
    pub channel_name: String,
    pub guild_name: String,
    pub connected: bool,
    pub muted: bool,
    pub deafened: bool,
}

impl Default for VoiceBarState {
    fn default() -> Self {
        VoiceBarState {
            guild: None,
            channel: None,
            channel_name: String::new(),
            guild_name: String::new(),
            connected: false,
            muted: false,
            deafened: false,
        }
    }
}

pub fn voice_bar(
    ui: &mut Ui,
    theme: &Theme,
    engine: &mut AudioEngine,
    state: &mut VoiceBarState,
) -> VoiceAction {
    let mut action = VoiceAction::None;
    let stats = engine.last_stats();
    egui::Frame::NONE
        .fill(theme.palette.bg_panel.alpha(0.95))
        .stroke(Stroke::new(1.0, theme.palette.border.alpha(0.8)))
        .inner_margin(egui::Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                // Live level ring
                let (rect, _) = ui.allocate_exact_size(egui::vec2(26.0, 26.0), egui::Sense::hover());
                let painter = ui.painter();
                let color = if state.muted || state.deafened {
                    theme.palette.danger.0
                } else {
                    theme.palette.success.0
                };
                painter.circle_filled(rect.center(), 13.0, theme.palette.bg_input.0);
                let frac = ((stats.input_db.clamp(-60.0, 0.0) + 60.0) / 60.0).clamp(0.0, 1.0);
                let radius = 11.0 * frac;
                painter.circle_filled(rect.center(), radius.max(2.0), color);
                if stats.speech && !state.muted {
                    painter.circle_stroke(
                        rect.center(),
                        13.0,
                        Stroke::new(1.5, theme.palette.accent.alpha(0.8)),
                    );
                }

                ui.vertical(|ui| {
                    if state.connected {
                        ui.label(
                            RichText::new(format!(
                                "{} / {}",
                                state.guild_name,
                                if state.channel_name.is_empty() {
                                    "voice"
                                } else {
                                    &state.channel_name
                                }
                            ))
                            .size(theme.metrics.font_small + 0.5)
                            .strong()
                            .color(theme.palette.text.0),
                        );
                        let jitter = engine.jitter_stats();
                        let transport = engine.transport_stats();
                        ui.label(
                            RichText::new(format!(
                                "snr {:.0} dB · gain {:+.0} dB · ns {:.0} dB · jitter {} pkts · lost {} · sent {}",
                                stats.snr_db,
                                stats.gain_db,
                                stats.reduction_db,
                                jitter.depth,
                                jitter.lost,
                                transport.sent,
                            ))
                            .size(theme.metrics.font_small - 1.5)
                            .color(theme.palette.text_faint.0),
                        );
                    } else {
                        ui.label(
                            RichText::new("Not in voice")
                                .size(theme.metrics.font_small + 0.5)
                                .color(theme.palette.text_muted.0),
                        );
                        ui.label(
                            RichText::new("click a voice channel to connect")
                                .size(theme.metrics.font_small - 1.5)
                                .color(theme.palette.text_faint.0),
                        );
                    }
                });

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if state.connected && ui.button("Disconnect").clicked() {
                        action = VoiceAction::Leave;
                    }
                    let mute_label = if state.muted { "Unmute" } else { "Mute" };
                    let mut muted = state.muted;
                    if ui.selectable_label(muted, mute_label).clicked() {
                        muted = !muted;
                        state.muted = muted;
                        engine.set_muted(muted);
                    }
                    let deaf_label = if state.deafened { "Undeafen" } else { "Deafen" };
                    let mut deaf = state.deafened;
                    if ui.selectable_label(deaf, deaf_label).clicked() {
                        deaf = !deaf;
                        state.deafened = deaf;
                        engine.set_deafened(deaf);
                    }
                    widgets::level_meter(ui, 90.0, stats.output_db, 0.0, theme);
                    let _ = engine;
                });
            });
        });
    action
}

/// Open a directory in the OS file manager.
pub fn opener(path: &std::path::Path) -> std::io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer").arg(path).spawn()?;
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open").arg(path).spawn()?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open").arg(path).spawn()?;
    }
    Ok(())
}
