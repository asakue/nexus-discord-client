//! Member list on the right: one online group, 42 px rows, presence dots.

use crate::theme::Theme;
use crate::ui::{self, Icon};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Ui, Vec2,
};

#[derive(Clone)]
pub struct Member {
    pub name: String,
    pub color: Color32,
    pub avatar: Option<String>,
    pub status: ui::Status,
    pub bot: bool,
    pub is_me: bool,
}

/// Draw the member column.
pub fn members(ui: &mut Ui, theme: &Theme, list: &[Member]) {
    let m = &theme.metrics;
    let full = ui.available_rect_before_wrap();
    ui.painter()
        .rect_filled(full, CornerRadius::ZERO, theme.palette.bg_sidebar.0);

    ui.vertical(|ui| {
        ui.add_space(16.0);
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .id_salt("nexus-members-scroll")
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add_space(16.0);
                    ui.label(
                        eframe::egui::RichText::new(format!("В СЕТИ — {}", list.len()))
                            .font(ui::bold(m.font_small))
                            .color(theme.palette.text_faint.0),
                    );
                });
                ui.add_space(6.0);

                for member in list {
                    let (rect, response) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width(), 42.0),
                        Sense::click(),
                    );
                    let row = Rect::from_min_max(
                        Pos2::new(rect.min.x + 8.0, rect.min.y + 1.0),
                        Pos2::new(rect.max.x - 8.0, rect.max.y - 1.0),
                    );
                    let hovered = ui.rect_contains_pointer(row);
                    if hovered {
                        ui.painter()
                            .rect_filled(row, theme.radius(4.0), theme.overlay(0.04));
                    }

                    let avatar_center = Pos2::new(row.min.x + 16.0, row.center().y);
                    ui::face(
                        ui,
                        Rect::from_center_size(avatar_center, Vec2::splat(32.0)),
                        &member.name,
                        member.color,
                        member.avatar.as_deref(),
                    );
                    let dot = Pos2::new(avatar_center.x + 11.0, avatar_center.y + 11.0);
                    ui.painter()
                        .circle_filled(dot, 7.0, theme.palette.bg_sidebar.0);
                    ui.painter().circle_filled(dot, 5.0, member.status.color(theme));

                    let name_color = if hovered || member.is_me {
                        theme.text_strong()
                    } else {
                        theme.palette.text_muted.0
                    };
                    let mut text_x = row.min.x + 42.0;
                    ui.painter().with_clip_rect(row).text(
                        Pos2::new(text_x, row.center().y),
                        Align2::LEFT_CENTER,
                        &member.name,
                        FontId::proportional(m.font_channel - 1.0),
                        name_color,
                    );

                    let label = if member.is_me {
                        Some("ВЫ")
                    } else if member.bot {
                        Some("БОТ")
                    } else {
                        None
                    };
                    if let Some(label) = label {
                        text_x += member.name.chars().count() as f32 * 7.6 + 8.0;
                        if text_x + 34.0 < row.max.x {
                            let chip = Rect::from_center_size(
                                Pos2::new(text_x + 15.0, row.center().y),
                                Vec2::new(30.0, 15.0),
                            );
                            ui.painter().rect_filled(
                                chip,
                                theme.radius(3.0),
                                if member.is_me {
                                    theme.overlay(0.16)
                                } else {
                                    theme.palette.accent.0
                                },
                            );
                            ui.painter().text(
                                chip.center(),
                                Align2::CENTER_CENTER,
                                label,
                                ui::bold(10.0),
                                if member.is_me {
                                    theme.text_strong()
                                } else {
                                    Color32::WHITE
                                },
                            );
                        }
                    }
                    response
                        .on_hover_text(format!("{}\n{}", member.name, member.status.label()));
                }
                ui.add_space(8.0);
            });
    });
}

/// Placeholder used while no channel is open.
pub fn empty_members(ui: &mut Ui, theme: &Theme) {
    let full = ui.available_rect_before_wrap();
    ui.painter()
        .rect_filled(full, CornerRadius::ZERO, theme.palette.bg_sidebar.0);
    ui.add_space(16.0);
    ui.horizontal(|ui| {
        ui.add_space(16.0);
        ui.label(
            eframe::egui::RichText::new("Войдите в канал, чтобы увидеть участников")
                .size(12.0)
                .color(theme.palette.text_faint.0),
        );
    });
    let _ = Icon::Members;
}
