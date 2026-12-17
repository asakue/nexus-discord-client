//! Small painted widgets: avatars, meters, swatches and the EQ curve.

use crate::theme::Theme;
use eframe::egui::{
    self, Align2, Color32, FontId, Response, RichText, Sense, Stroke, StrokeKind, Ui, Vec2,
};

/// Draw a circular avatar with initials (no network images required).
pub fn avatar(
    ui: &mut Ui,
    label: &str,
    color: Color32,
    size: f32,
    ring: Option<Color32>,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let center = rect.center();
        let radius = size * 0.5;
        painter.circle_filled(center, radius, color.gamma_multiply(0.9));
        if let Some(ring) = ring {
            painter.circle_stroke(center, radius - 1.0, Stroke::new(2.0, ring));
        }
        let initials: String = label
            .chars()
            .filter(|c| c.is_alphanumeric())
            .take(2)
            .collect::<String>()
            .to_uppercase();
        let text_color = contrast_text(color);
        painter.text(
            center,
            Align2::CENTER_CENTER,
            initials,
            FontId::proportional((size * 0.38).max(9.0)),
            text_color,
        );
    }
    response
}

/// Squircle tile used for the guild rail.
pub fn guild_tile(
    ui: &mut Ui,
    label: &str,
    color: Color32,
    size: f32,
    selected: bool,
    unread: bool,
    theme: &Theme,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let radius = if selected {
            theme.metrics.radius_small.max(10.0)
        } else {
            size * 0.5
        };
        let fill = if selected {
            theme.palette.accent.lerp(theme.palette.active, 0.35)
        } else {
            color.gamma_multiply(0.85)
        };
        painter.rect_filled(rect, egui::CornerRadius::same(radius as u8), fill);
        if selected {
            painter.rect_stroke(
                rect,
                egui::CornerRadius::same(radius as u8),
                Stroke::new(2.0, theme.palette.accent.0),
                StrokeKind::Inside,
            );
        } else if response.hovered() {
            painter.rect_stroke(
                rect,
                egui::CornerRadius::same(radius as u8),
                Stroke::new(1.0, theme.palette.accent.alpha(0.6)),
                StrokeKind::Inside,
            );
        }
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            label.chars().take(2).collect::<String>().to_uppercase(),
            FontId::proportional((size * 0.34).max(9.0)),
            contrast_text(fill),
        );
        if unread {
            let dot = egui::pos2(rect.right() - 4.0, rect.center().y);
            painter.circle_filled(dot, 3.0, theme.palette.text.0);
        }
    }
    response
}

fn contrast_text(bg: Color32) -> Color32 {
    let l = 0.299 * bg.r() as f32 + 0.587 * bg.g() as f32 + 0.114 * bg.b() as f32;
    if l > 150.0 {
        Color32::from_rgb(0x10, 0x12, 0x18)
    } else {
        Color32::WHITE
    }
}

/// Horizontal microphone level meter in dBFS.
pub fn level_meter(ui: &mut Ui, width: f32, level_db: f32, peak: f32, theme: &Theme) {
    let height = 8.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, egui::CornerRadius::same(4), theme.palette.bg_input.0);
    let norm = |db: f32| ((db.clamp(-60.0, 0.0) + 60.0) / 60.0).clamp(0.0, 1.0);
    let filled = rect.width() * norm(level_db);
    if filled > 0.5 {
        let bar = egui::Rect::from_min_size(rect.min, Vec2::new(filled, rect.height()));
        let color = if level_db > -3.0 {
            theme.palette.danger.0
        } else if level_db > -12.0 {
            theme.palette.warning.0
        } else {
            theme.palette.success.0
        };
        painter.rect_filled(bar, egui::CornerRadius::same(4), color);
    }
    let p = rect.left() + rect.width() * norm(20.0 * peak.max(1e-6).log10());
    painter.line_segment(
        [egui::pos2(p, rect.top()), egui::pos2(p, rect.bottom())],
        Stroke::new(1.5, theme.palette.text.0),
    );
}

/// Sparkline of recent microphone levels.
pub fn history_bars(ui: &mut Ui, values: &[f32], size: Vec2, theme: &Theme) {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter();
    if values.is_empty() {
        return;
    }
    let step = rect.width() / values.len() as f32;
    for (i, db) in values.iter().enumerate() {
        let norm = ((db.clamp(-60.0, 0.0) + 60.0) / 60.0).clamp(0.0, 1.0);
        let h = (rect.height() * norm).max(1.0);
        let x = rect.left() + i as f32 * step;
        let color = theme.palette.accent.lerp(theme.palette.success, norm);
        painter.rect_filled(
            egui::Rect::from_min_size(egui::pos2(x, rect.bottom() - h), Vec2::new(step * 0.7, h)),
            egui::CornerRadius::same(1),
            color,
        );
    }
}

/// Row of colour chips, used by the theme picker.
pub fn swatches(ui: &mut Ui, colors: &[Color32], size: f32) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        for c in colors {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
            ui.painter()
                .rect_filled(rect, egui::CornerRadius::same((size * 0.3) as u8), *c);
        }
    });
}

/// Draw the live EQ magnitude response from precomputed `(freq_hz, db)` points.
pub fn eq_curve(ui: &mut Ui, curve: &[(f32, f32)], theme: &Theme, height: f32) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, egui::CornerRadius::same(6), theme.palette.bg_input.0);
    painter.rect_stroke(
        rect,
        egui::CornerRadius::same(6),
        Stroke::new(1.0, theme.palette.border.alpha(0.7)),
        StrokeKind::Inside,
    );

    let min_f = 20f32;
    let max_f = 20_000f32;
    let to_x = |f: f32| {
        let t = (f.max(min_f) / min_f).ln() / (max_f / min_f).ln();
        rect.left() + t * rect.width()
    };
    let db_range = 18.0;
    let to_y = |db: f32| rect.center().y - (db / db_range) * (rect.height() * 0.45);

    // 0 dB line
    painter.line_segment(
        [
            egui::pos2(rect.left(), to_y(0.0)),
            egui::pos2(rect.right(), to_y(0.0)),
        ],
        Stroke::new(1.0, theme.palette.border.alpha(0.6)),
    );
    // octave grid
    for f in [100.0, 1_000.0, 10_000.0] {
        let x = to_x(f);
        painter.line_segment(
            [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
            Stroke::new(1.0, theme.palette.border.alpha(0.25)),
        );
    }

    let points: Vec<egui::Pos2> = if curve.is_empty() {
        vec![
            egui::pos2(rect.left(), to_y(0.0)),
            egui::pos2(rect.right(), to_y(0.0)),
        ]
    } else {
        curve
            .iter()
            .map(|(f, db)| egui::pos2(to_x(*f), to_y(*db)))
            .collect()
    };
    painter.add(egui::Shape::line(
        points,
        Stroke::new(2.0, theme.palette.accent.0),
    ));
    painter.text(
        rect.left_top() + Vec2::new(6.0, 4.0),
        Align2::LEFT_TOP,
        "+18 dB",
        FontId::proportional(9.0),
        theme.palette.text_faint.0,
    );
    painter.text(
        rect.left_bottom() + Vec2::new(6.0, -4.0),
        Align2::LEFT_BOTTOM,
        "-18 dB",
        FontId::proportional(9.0),
        theme.palette.text_faint.0,
    );
}

/// A pill-shaped label.
pub fn chip(ui: &mut Ui, text: &str, fg: Color32, bg: Color32) {
    let text = RichText::new(text).size(10.5).color(fg);
    egui::Frame::NONE
        .fill(bg)
        .corner_radius(egui::CornerRadius::same(6))
        .inner_margin(egui::Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.label(text);
        });
}

/// Wrapped text that survives long unbroken strings.
pub fn wrapped_label(ui: &mut Ui, text: &str, size: f32, color: Color32) {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = ui.available_width();
    job.append(
        text,
        0.0,
        egui::TextFormat::simple(FontId::proportional(size), color),
    );
    ui.label(job);
}

/// Paint a QR code for `data`. Returns false if the payload is too large.
pub fn qr_code(ui: &mut egui::Ui, theme: &Theme, data: &str, size: f32) -> bool {
    let Ok(code) = qrcode::QrCode::new(data.as_bytes()) else {
        return false;
    };
    let width = code.width();
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    let painter = ui.painter();
    let border = 8.0;
    let inner = (size - border * 2.0).max(10.0);
    painter.rect_filled(rect, egui::CornerRadius::same(8), Color32::WHITE);
    let cell = inner / width as f32;
    let origin = rect.min + Vec2::splat(border);
    let colors = code.to_colors();
    for (i, color) in colors.iter().enumerate() {
        if *color == qrcode::Color::Dark {
            let x = (i % width) as f32;
            let y = (i / width) as f32;
            painter.rect_filled(
                egui::Rect::from_min_size(
                    origin + Vec2::new(x * cell, y * cell),
                    Vec2::new(cell.ceil(), cell.ceil()),
                ),
                egui::CornerRadius::ZERO,
                Color32::from_rgb(0x10, 0x12, 0x18),
            );
        }
    }
    let _ = theme;
    true
}
