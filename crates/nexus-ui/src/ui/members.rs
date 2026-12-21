//! Member list on the right: grouped Online/Offline sections, 42 px rows, real presence dots.

use crate::theme::Theme;
use crate::ui::{self, Icon};
use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Ui, Vec2};
use nexus_core::Id;

const ROW_HEIGHT: f32 = 42.0;

#[derive(Clone)]
pub struct Member {
    pub user_id: Id,
    pub name: String,
    pub handle: String,
    pub color: Color32,
    pub avatar: Option<String>,
    pub status: ui::Status,
    pub bot: bool,
    pub is_me: bool,
    pub roles: Vec<(String, Color32)>,
}

fn draw_member_row(ui: &mut Ui, theme: &Theme, member: &Member) -> bool {
    let m = &theme.metrics;
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW_HEIGHT), Sense::click());
    let row = Rect::from_min_max(
        Pos2::new(rect.min.x + 8.0, rect.min.y + 1.0),
        Pos2::new(rect.max.x - 8.0, rect.max.y - 1.0),
    );
    let hovered = response.hovered();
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
    ui.painter()
        .circle_filled(dot, 5.0, member.status.color(theme));

    let offline = member.status == ui::Status::Offline;
    let name_color = if hovered || member.is_me {
        theme.text_strong()
    } else if offline {
        theme.palette.text_faint.0
    } else {
        theme.palette.text_muted.0
    };
    let font = FontId::proportional(m.font_channel - 1.0);
    let text_x = row.min.x + 42.0;

    let label = if member.is_me {
        Some("ВЫ")
    } else if member.bot {
        Some("БОТ")
    } else {
        None
    };

    let max_name_w = (row.max.x - text_x - if label.is_some() { 38.0 } else { 6.0 }).max(20.0);
    let galley = ui
        .painter()
        .layout_no_wrap(member.name.clone(), font, name_color);
    let galley_size = galley.size();
    let name_pos = Pos2::new(text_x, row.center().y - galley_size.y * 0.5);
    let name_clip = Rect::from_min_max(
        Pos2::new(text_x, row.min.y),
        Pos2::new((text_x + max_name_w).min(row.max.x), row.max.y),
    );
    ui.painter()
        .with_clip_rect(name_clip)
        .galley(name_pos, galley, name_color);

    if let Some(label) = label {
        let chip_x = (text_x + galley_size.x.min(max_name_w) + 6.0).min(row.max.x - 34.0);
        if chip_x + 30.0 <= row.max.x {
            let chip = Rect::from_center_size(
                Pos2::new(chip_x + 15.0, row.center().y),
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
    let clicked = response.clicked();
    if hovered {
        response.on_hover_ui(|ui| {
            ui.label(&member.name);
            ui.label(member.status.label());
        });
    }
    clicked
}

#[allow(clippy::too_many_arguments)]
fn draw_culled_section<'a, I>(
    ui: &mut Ui,
    theme: &Theme,
    viewport: Rect,
    content_top: f32,
    count: usize,
    iter: I,
    drawn: &mut usize,
    clicked_user: &mut Option<Id>,
) where
    I: Iterator<Item = &'a Member>,
{
    if count == 0 {
        return;
    }
    let section_top = ui.cursor().min.y - content_top;
    let first = ((viewport.min.y - section_top) / ROW_HEIGHT)
        .floor()
        .max(0.0) as usize;
    let last = ((viewport.max.y - section_top) / ROW_HEIGHT)
        .ceil()
        .max(0.0) as usize
        + 1;
    let first = first.min(count);
    let last = last.min(count);

    if first > 0 {
        ui.add_space(first as f32 * ROW_HEIGHT);
    }
    ui.skip_ahead_auto_ids(first);
    if last > first {
        for member in iter.skip(first).take(last - first) {
            if draw_member_row(ui, theme, member) {
                *clicked_user = Some(member.user_id);
            }
            *drawn += 1;
        }
    }
    if last < count {
        ui.add_space((count - last) as f32 * ROW_HEIGHT);
    }
    ui.skip_ahead_auto_ids(count - last);
}

fn members_inner(
    ui: &mut Ui,
    theme: &Theme,
    list: &[Member],
    group_by_status: bool,
) -> (usize, Option<Id>) {
    let m = &theme.metrics;
    let full = ui.available_rect_before_wrap();
    ui.painter()
        .rect_filled(full, CornerRadius::ZERO, theme.palette.bg_sidebar.0);

    let mut drawn = 0usize;
    let mut clicked_user = None;
    ui.vertical(|ui| {
        ui.add_space(16.0);
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .id_salt("nexus-members-scroll")
            .show_viewport(ui, |ui, viewport| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let content_top = ui.cursor().min.y;

                if !group_by_status {
                    ui.horizontal(|ui| {
                        ui.add_space(16.0);
                        ui.label(
                            eframe::egui::RichText::new(format!("УЧАСТНИКИ — {}", list.len()))
                                .font(ui::bold(m.font_small))
                                .color(theme.palette.text_faint.0),
                        );
                    });
                    ui.add_space(6.0);
                    draw_culled_section(
                        ui,
                        theme,
                        viewport,
                        content_top,
                        list.len(),
                        list.iter(),
                        &mut drawn,
                        &mut clicked_user,
                    );
                } else {
                    let online_count = list
                        .iter()
                        .filter(|m| m.status != ui::Status::Offline)
                        .count();
                    let offline_count = list.len() - online_count;

                    if online_count > 0 {
                        ui.horizontal(|ui| {
                            ui.add_space(16.0);
                            ui.label(
                                eframe::egui::RichText::new(format!("В СЕТИ — {online_count}"))
                                    .font(ui::bold(m.font_small))
                                    .color(theme.palette.text_faint.0),
                            );
                        });
                        ui.add_space(6.0);
                        draw_culled_section(
                            ui,
                            theme,
                            viewport,
                            content_top,
                            online_count,
                            list.iter().filter(|m| m.status != ui::Status::Offline),
                            &mut drawn,
                            &mut clicked_user,
                        );
                        ui.add_space(12.0);
                    }

                    if offline_count > 0 {
                        ui.horizontal(|ui| {
                            ui.add_space(16.0);
                            ui.label(
                                eframe::egui::RichText::new(format!("НЕ В СЕТИ — {offline_count}"))
                                    .font(ui::bold(m.font_small))
                                    .color(theme.palette.text_faint.0),
                            );
                        });
                        ui.add_space(6.0);
                        draw_culled_section(
                            ui,
                            theme,
                            viewport,
                            content_top,
                            offline_count,
                            list.iter().filter(|m| m.status == ui::Status::Offline),
                            &mut drawn,
                            &mut clicked_user,
                        );
                    }
                }
                ui.add_space(8.0);
            });
    });
    (drawn, clicked_user)
}

/// Draw the member column. Returns the clicked member's user ID, if any.
pub fn members(ui: &mut Ui, theme: &Theme, list: &[Member], group_by_status: bool) -> Option<Id> {
    members_inner(ui, theme, list, group_by_status).1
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

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_members(count: usize) -> Vec<Member> {
        (0..count)
            .map(|i| Member {
                user_id: Id(i as u64 + 1),
                name: format!("User {i}"),
                handle: format!("user{i}"),
                color: Color32::LIGHT_BLUE,
                avatar: None,
                status: if i % 3 == 0 {
                    ui::Status::Offline
                } else {
                    ui::Status::Online
                },
                bot: i % 5 == 0,
                is_me: i == 0,
                roles: Vec::new(),
            })
            .collect()
    }

    #[test]
    fn viewport_culling_renders_only_visible_rows() {
        let ctx = egui::Context::default();
        crate::ui::install_fonts(&ctx);
        let theme = crate::theme::builtin_themes().into_iter().next().unwrap();
        let list = sample_members(500);
        let raw_input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(240.0, 300.0))),
            ..Default::default()
        };

        let mut drawn_grouped = 0usize;
        let mut output = ctx.run_ui(raw_input.clone(), |ui| {
            drawn_grouped = members_inner(ui, &theme, &list, true).0;
        });
        output.textures_delta.clear();
        assert!(
            drawn_grouped > 0 && drawn_grouped <= 16,
            "expected only viewport-visible rows to render, got {drawn_grouped} of 500"
        );
        assert!(!output.shapes.is_empty());

        let mut drawn_flat = 0usize;
        let mut output_flat = ctx.run_ui(raw_input, |ui| {
            drawn_flat = members_inner(ui, &theme, &list, false).0;
        });
        output_flat.textures_delta.clear();
        assert!(
            drawn_flat > 0 && drawn_flat <= 16,
            "expected only viewport-visible flat rows to render, got {drawn_flat} of 500"
        );
        assert!(!output_flat.shapes.is_empty());
    }
}
