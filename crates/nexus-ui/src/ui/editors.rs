//! Settings building blocks, styled like the real client: rows separated by a
//! hairline, a control on the right, blurple primary buttons and square-ish
//! secondary ones.

use crate::theme::{Color, Theme};
use crate::ui;
use eframe::egui::{
    self, Color32, CornerRadius, FontId, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2,
};

/// Discord's hairline between rows.
fn divider(ui: &mut Ui, theme: &Theme) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::ZERO, theme.overlay(0.06));
}

/// Group label above a block of rows.
pub fn heading(ui: &mut Ui, theme: &Theme, title: &str) {
    ui.add_space(8.0);
    ui.label(
        RichText::new(title.to_uppercase())
            .font(ui::bold(12.0))
            .color(theme.palette.text_muted.0),
    );
    ui.add_space(6.0);
}

/// Page title with an optional one-line explanation.
pub fn page_title(ui: &mut Ui, theme: &Theme, title: &str, subtitle: Option<&str>) {
    ui.label(
        RichText::new(title)
            .font(ui::bold(20.0))
            .color(theme.text_strong()),
    );
    if let Some(sub) = subtitle {
        ui.add_space(2.0);
        ui.label(
            RichText::new(sub)
                .size(14.0)
                .color(theme.palette.text_muted.0),
        );
    }
    ui.add_space(10.0);
}

/// Whether a settings row ends with Discord's hairline.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Rule {
    Hairline,
    None,
}

/// Layout for one settings row: title + hint on the left, control on the right.
fn row(
    ui: &mut Ui,
    theme: &Theme,
    title: &str,
    hint: &str,
    rule: Rule,
    control: impl FnOnce(&mut Ui, &Theme) -> bool,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.set_width((ui.available_width() - 180.0).max(120.0));
            ui.label(
                RichText::new(title)
                    .font(ui::bold(15.0))
                    .color(theme.text_strong()),
            );
            if !hint.is_empty() {
                ui.add_space(2.0);
                ui.label(
                    RichText::new(hint)
                        .size(13.0)
                        .color(theme.palette.text_muted.0),
                );
            }
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            changed = control(ui, theme);
        });
    });
    if rule == Rule::Hairline {
        ui.add_space(8.0);
        divider(ui, theme);
        ui.add_space(8.0);
    } else {
        ui.add_space(4.0);
    }
    changed
}

/// Discord's pill switch.
pub fn switch(ui: &mut Ui, theme: &Theme, value: &mut bool, salt: &str) -> bool {
    let desired = Vec2::new(40.0, 24.0);
    let (rect, response) = ui.allocate_exact_size(desired, Sense::click());
    let t = ui
        .ctx()
        .animate_bool(ui.scope_id().with("switch").with(salt), *value);
    let track = if *value {
        theme.palette.accent.0
    } else {
        theme.palette.status_offline.alpha(0.45)
    };
    ui.painter()
        .rect_filled(rect, CornerRadius::same(12), track);
    let knob_x = rect.min.x + 12.0 + (rect.width() - 24.0) * t;
    ui.painter()
        .circle_filled(Pos2::new(knob_x, rect.center().y), 9.0, Color32::WHITE);
    let clicked = response.clicked();
    if clicked {
        *value = !*value;
    }
    clicked
}

/// A labelled switch row.
pub fn toggle_row(ui: &mut Ui, theme: &Theme, title: &str, hint: &str, value: &mut bool) -> bool {
    let mut state = *value;
    let changed = row(ui, theme, title, hint, Rule::Hairline, |ui, theme| {
        switch(ui, theme, &mut state, title)
    });
    if changed {
        *value = state;
    }
    changed
}

/// A labelled colour row with the picker and the hex code on the right.
pub fn color_row(ui: &mut Ui, theme: &Theme, label: &str, value: &mut Color) -> bool {
    let mut changed = false;
    let mut color = *value;
    row(ui, theme, label, "", Rule::None, |ui, theme| {
        ui.label(
            RichText::new(color.hex())
                .font(FontId::monospace(11.0))
                .color(theme.palette.text_faint.0),
        );
        let mut rgba = color.0;
        if ui.color_edit_button_srgba(&mut rgba).changed() {
            color.0 = rgba;
            changed = true;
        }
        changed
    });
    if changed {
        value.0 = color.0;
    }
    changed
}

/// A labelled slider row.
pub fn float_row(
    ui: &mut Ui,
    theme: &Theme,
    label: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    suffix: &str,
) -> bool {
    let mut changed = false;
    let mut v = *value;
    row(ui, theme, label, "", Rule::Hairline, |ui, theme| {
        ui.label(
            RichText::new(format!("{v:.1}{suffix}"))
                .size(12.0)
                .color(theme.palette.text_faint.0),
        );
        let width = (ui.available_width() - 70.0).clamp(90.0, 240.0);
        if ui
            .add_sized(
                Vec2::new(width, 18.0),
                egui::Slider::new(&mut v, range).show_value(false),
            )
            .changed()
        {
            changed = true;
        }
        changed
    });
    if changed {
        *value = v;
    }
    changed
}

/// Small muted note, used for explanations that are not a setting.
pub fn note(ui: &mut Ui, theme: &Theme, text: &str) {
    ui.label(
        RichText::new(text)
            .size(13.0)
            .color(theme.palette.text_muted.0),
    );
    ui.add_space(10.0);
}

/// Discord's blurple primary button.
pub fn accent_button(ui: &mut Ui, theme: &Theme, label: &str, enabled: bool) -> bool {
    let button = egui::Button::new(
        RichText::new(label)
            .font(ui::bold(14.0))
            .color(theme.palette.on_accent.0),
    )
    .fill(if enabled {
        theme.palette.accent.0
    } else {
        theme.palette.accent.alpha(0.5)
    })
    .stroke(Stroke::NONE)
    .corner_radius(CornerRadius::same(3))
    .min_size(Vec2::new(0.0, 32.0));
    ui.add_enabled(enabled, button).clicked()
}

/// Grey secondary button.
pub fn plain_button(ui: &mut Ui, theme: &Theme, label: &str) -> bool {
    let button = egui::Button::new(
        RichText::new(label)
            .font(ui::bold(13.0))
            .color(theme.text_strong()),
    )
    .fill(theme.palette.bg_panel.alpha(0.9))
    .stroke(Stroke::new(1.0, theme.overlay(0.08)))
    .corner_radius(CornerRadius::same(3))
    .min_size(Vec2::new(0.0, 32.0));
    ui.add(button).clicked()
}

/// Red destructive button.
pub fn danger_button(ui: &mut Ui, theme: &Theme, label: &str) -> bool {
    let button = egui::Button::new(
        RichText::new(label)
            .font(ui::bold(13.0))
            .color(Color32::WHITE),
    )
    .fill(theme.palette.danger.0)
    .stroke(Stroke::NONE)
    .corner_radius(CornerRadius::same(3))
    .min_size(Vec2::new(0.0, 32.0));
    ui.add(button).clicked()
}

/// Text input styled like the client's forms.
pub fn input(ui: &mut Ui, theme: &Theme, text: &mut String, hint: &str) -> egui::Response {
    egui::Frame::NONE
        .fill(theme.palette.bg_input.0)
        .corner_radius(CornerRadius::same(3))
        .inner_margin(egui::Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.add(
                egui::TextEdit::singleline(text)
                    .hint_text(RichText::new(hint).color(theme.palette.text_faint.0))
                    .desired_width(f32::INFINITY)
                    .frame(egui::Frame::NONE)
                    .text_color(theme.text_strong())
                    .font(FontId::proportional(14.0)),
            )
        })
        .inner
}

/// Miniature client drawn with a theme's own tokens, the way Discord previews
/// its themes on the appearance page. Chunks are deliberately thick: hairlines
/// at this size read as noise rather than as an interface.
pub fn theme_preview(ui: &mut Ui, theme: &Theme, size: Vec2, selected: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let r6 = theme.radius(6.0);
    ui.painter().rect_filled(rect, r6, theme.palette.bg_chat.0);

    // Rail.
    let rail_w = 12.0f32.max(size.x * 0.09);
    let rail = Rect::from_min_size(rect.min, Vec2::new(rail_w, size.y));
    ui.painter()
        .rect_filled(rail, CornerRadius::ZERO, theme.palette.bg_rail.0);
    let icon = (rail_w * 0.6).min(12.0);
    for i in 0..2 {
        let center = Pos2::new(rail.center().x, rail.min.y + 16.0 + i as f32 * (icon + 8.0));
        ui.painter().rect_filled(
            Rect::from_center_size(center, Vec2::splat(icon)),
            theme.radius(icon * 0.35),
            if i == 0 {
                theme.palette.accent.0
            } else {
                theme.palette.text_faint.alpha(0.45)
            },
        );
    }

    // Sidebar with a header and three rows, the selected one filled.
    let side_w = (size.x * 0.27).max(30.0);
    let side = Rect::from_min_size(Pos2::new(rail.max.x, rect.min.y), Vec2::new(side_w, size.y));
    ui.painter()
        .rect_filled(side, CornerRadius::ZERO, theme.palette.bg_sidebar.0);
    ui.painter().rect_filled(
        Rect::from_min_size(
            Pos2::new(side.min.x + 6.0, side.min.y + 8.0),
            Vec2::new(side_w * 0.55, 4.0),
        ),
        CornerRadius::same(2),
        theme.palette.text.alpha(0.75),
    );
    for i in 0..3 {
        let y = side.min.y + 22.0 + i as f32 * 13.0;
        let row = Rect::from_min_size(
            Pos2::new(side.min.x + 4.0, y - 5.0),
            Vec2::new(side_w - 8.0, 12.0),
        );
        if i == 0 {
            ui.painter()
                .rect_filled(row, CornerRadius::same(3), theme.palette.active.0);
        }
        ui.painter().rect_filled(
            Rect::from_min_size(
                Pos2::new(row.min.x + 4.0, y - 1.5),
                Vec2::new((side_w - 20.0).max(6.0), 3.0),
            ),
            CornerRadius::same(2),
            if i == 0 {
                theme.text_strong()
            } else {
                theme.palette.text_faint.alpha(0.55)
            },
        );
    }

    // Chat column: header band, two messages, composer.
    let members_w = (size.x * 0.18).max(18.0);
    let chat = Rect::from_min_max(
        Pos2::new(side.max.x, rect.min.y),
        Pos2::new(rect.max.x - members_w, rect.max.y),
    );
    let header = Rect::from_min_size(chat.min, Vec2::new(chat.width(), 14.0));
    ui.painter()
        .rect_filled(header, CornerRadius::ZERO, theme.palette.bg_header.0);
    ui.painter().rect_filled(
        Rect::from_min_size(
            Pos2::new(header.min.x + 6.0, header.center().y - 2.0),
            Vec2::new(header.width() * 0.35, 4.0),
        ),
        CornerRadius::same(2),
        theme.palette.text.alpha(0.6),
    );
    for i in 0..2 {
        let y = chat.min.y + 30.0 + i as f32 * 22.0;
        ui.painter().circle_filled(
            Pos2::new(chat.min.x + 12.0, y),
            6.0,
            if i == 0 {
                theme.palette.accent.alpha(0.85)
            } else {
                theme.palette.text_faint.alpha(0.5)
            },
        );
        ui.painter().rect_filled(
            Rect::from_min_size(
                Pos2::new(chat.min.x + 22.0, y - 5.0),
                Vec2::new(chat.width() * 0.34, 3.0),
            ),
            CornerRadius::same(2),
            theme.palette.text.alpha(0.55),
        );
        ui.painter().rect_filled(
            Rect::from_min_size(
                Pos2::new(chat.min.x + 22.0, y + 1.0),
                Vec2::new(chat.width() * 0.5, 3.0),
            ),
            CornerRadius::same(2),
            theme.palette.text_faint.alpha(0.45),
        );
    }
    let composer = Rect::from_min_size(
        Pos2::new(chat.min.x + 8.0, chat.max.y - 18.0),
        Vec2::new((chat.width() - 16.0).max(8.0), 12.0),
    );
    ui.painter()
        .rect_filled(composer, CornerRadius::same(4), theme.palette.bg_composer.0);

    // Member strip.
    let members = Rect::from_min_max(Pos2::new(chat.max.x, rect.min.y), rect.max);
    ui.painter()
        .rect_filled(members, CornerRadius::ZERO, theme.palette.bg_sidebar.0);
    for i in 0..2 {
        ui.painter().circle_filled(
            Pos2::new(members.min.x + 9.0, members.min.y + 20.0 + i as f32 * 14.0),
            4.5,
            theme.palette.text_faint.alpha(0.55),
        );
    }

    // Border last, so it sits above every fill.
    let stroke = if selected {
        Stroke::new(2.0, theme.palette.accent.0)
    } else if response.hovered() {
        Stroke::new(1.0, theme.palette.text.alpha(0.35))
    } else {
        Stroke::new(1.0, theme.palette.text.alpha(0.12))
    };
    ui.painter()
        .rect_stroke(rect, r6, stroke, egui::StrokeKind::Inside);

    response.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editors_widgets_render_headless() {
        let ctx = egui::Context::default();
        let theme = crate::theme::builtin_themes().into_iter().next().unwrap();
        let mut flag = true;
        let mut color = Color::rgb(0x58, 0x65, 0xf2);
        let mut float_val = 12.5f32;
        let mut text = String::from("hello");

        let raw_input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(600.0, 500.0))),
            ..Default::default()
        };
        let mut output = ctx.run_ui(raw_input, |ui| {
            heading(ui, &theme, "Test Section");
            page_title(ui, &theme, "Title", Some("Subtitle"));
            assert!(!toggle_row(ui, &theme, "Toggle", "Hint", &mut flag));
            assert!(!color_row(ui, &theme, "Accent", &mut color));
            assert!(!float_row(
                ui,
                &theme,
                "Radius",
                &mut float_val,
                0.0..=24.0,
                "px"
            ));
            note(ui, &theme, "A short note");
            assert!(!accent_button(ui, &theme, "Save", true));
            assert!(!plain_button(ui, &theme, "Cancel"));
            assert!(!danger_button(ui, &theme, "Delete"));
            input(ui, &theme, &mut text, "placeholder");
            assert!(!theme_preview(ui, &theme, Vec2::new(184.0, 110.0), true));
        });
        output.textures_delta.clear();
        assert!(!output.shapes.is_empty());
    }
}
