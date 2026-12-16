//! The live voice bar: one strip that shows whether a call is up, what the DSP
//! chain is doing right now and the transport counters, with mute/deafen next to
//! them. It is the only part of the old `panels` module that the app ever used.

use crate::theme::Theme;
use crate::widgets;
use eframe::egui::{self, RichText, Stroke, Ui};
use nexus_audio::AudioEngine;

/// State of the strip between frames.
#[derive(Default)]
pub struct VoiceBarState {
    pub guild: Option<nexus_core::Id>,
    pub channel: Option<nexus_core::Id>,
    pub channel_name: String,
    pub guild_name: String,
    pub connected: bool,
    pub muted: bool,
    pub deafened: bool,
}

/// What the user did with the strip this frame.
pub enum VoiceAction {
    None,
    Leave,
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
                // Live level ring.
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
                    if ui.selectable_label(state.muted, mute_label).clicked() {
                        state.muted = !state.muted;
                        engine.set_muted(state.muted);
                    }
                    let deaf_label = if state.deafened { "Undeafen" } else { "Deafen" };
                    if ui.selectable_label(state.deafened, deaf_label).clicked() {
                        state.deafened = !state.deafened;
                        engine.set_deafened(state.deafened);
                    }
                    widgets::level_meter(ui, 90.0, stats.output_db, 0.0, theme);
                });
            });
        });
    action
}
