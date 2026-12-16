//! Message-list helpers shared by the app: user colours, timestamps and the
//! markdown-lite text renderer. Message rows live in `ui::chat`.

use crate::theme::Theme;
use eframe::egui::{self, Color32, FontId, Stroke, Ui, Vec2};
use nexus_core::models::User;
use nexus_core::Id;
use std::collections::HashMap;

/// Avatar colour derived from a user id (stable per user).
pub fn user_color(theme: &Theme, user: &User) -> Color32 {
    const PALETTE: [(u8, u8, u8); 6] = [
        (0x58, 0x65, 0xF2),
        (0x57, 0xF2, 0x87),
        (0xF2, 0x87, 0x57),
        (0xF2, 0x57, 0x57),
        (0xA5, 0x57, 0xF2),
        (0x57, 0xC8, 0xF2),
    ];
    let idx = ((user.id.0 >> 22) % 6) as usize;
    let base = PALETTE[idx];
    if theme.dark {
        Color32::from_rgb(base.0, base.1, base.2)
    } else {
        Color32::from_rgb(
            (base.0 as f32 * 0.8) as u8,
            (base.1 as f32 * 0.8) as u8,
            (base.2 as f32 * 0.8) as u8,
        )
    }
}

/// `2024-05-01T12:34:56.789000+00:00` -> `12:34`
pub fn format_time(iso: &str) -> String {
    if iso.len() >= 16 {
        let hh = &iso[11..13];
        let mm = &iso[14..16];
        format!("{hh}:{mm}")
    } else {
        String::new()
    }
}

/// Markdown-lite: **bold**, *italic*, `code`, ```blocks```, links and <@mentions>.
pub fn render_content(ui: &mut Ui, theme: &Theme, content: &str) {
    let m = &theme.metrics;
    for (i, block) in content.split("```").enumerate() {
        if i % 2 == 1 {
            let body = block.trim_start_matches('\n');
            egui::Frame::NONE
                .fill(theme.palette.bg_input.0)
                .stroke(Stroke::new(1.0, theme.palette.border.alpha(0.7)))
                .corner_radius(egui::CornerRadius::same(m.radius_small as u8))
                .inner_margin(egui::Margin::symmetric(8, 6))
                .show(ui, |ui| {
                    let mut job = egui::text::LayoutJob::default();
                    job.wrap.max_width = ui.available_width();
                    job.wrap.break_anywhere = true;
                    job.append(
                        body,
                        0.0,
                        egui::TextFormat::simple(
                            FontId::monospace(m.font_body - 1.5),
                            theme.palette.text.0,
                        ),
                    );
                    ui.label(job);
                });
            continue;
        }
        if block.trim().is_empty() {
            continue;
        }
        for line in block.split('\n') {
            let trimmed = line.trim_start();
            let (text, format_hint) = if let Some(rest) = trimmed.strip_prefix("> ") {
                (rest, Some("quote"))
            } else if let Some(rest) = trimmed.strip_prefix("### ") {
                (rest, Some("h3"))
            } else if let Some(rest) = trimmed.strip_prefix("## ") {
                (rest, Some("h2"))
            } else if let Some(rest) = trimmed.strip_prefix("# ") {
                (rest, Some("h1"))
            } else {
                (line, None)
            };

            let mut job = egui::text::LayoutJob::default();
            job.wrap.max_width = ui.available_width();
            // Long URLs and unbroken tokens must not push the row wider than the
            // column; Discord breaks them too.
            job.wrap.break_anywhere = true;
            let base = egui::TextFormat {
                font_id: FontId::proportional(match format_hint {
                    Some("h1") => m.font_heading + 6.0,
                    Some("h2") => m.font_heading + 3.0,
                    Some("h3") => m.font_heading,
                    _ => m.font_body,
                }),
                color: match format_hint {
                    Some("quote") => theme.palette.text_muted.0,
                    _ => theme.palette.text.0,
                },
                italics: format_hint == Some("quote"),
                ..Default::default()
            };
            if format_hint == Some("quote") {
                job.append(
                    "в–Ћ ",
                    0.0,
                    egui::TextFormat {
                        color: theme.palette.accent.0,
                        ..base.clone()
                    },
                );
            }
            inline_markdown(&mut job, text, theme, &base);
            ui.label(job);
        }
    }
}

fn inline_markdown(
    job: &mut egui::text::LayoutJob,
    text: &str,
    theme: &Theme,
    base: &egui::TextFormat,
) {
    let chars: Vec<char> = text.chars().collect();
    let mut bold = false;
    let mut italic = false;
    let mut code = false;
    let mut buffer = String::new();
    let mut i = 0;

    // A named helper instead of a closure: the flags change as we scan.
    fn flush(
        job: &mut egui::text::LayoutJob,
        buffer: &mut String,
        base: &egui::TextFormat,
        theme: &Theme,
        bold: bool,
        italic: bool,
        code: bool,
    ) {
        if buffer.is_empty() {
            return;
        }
        let mut format = base.clone();
        if bold {
            format.font_id = FontId::new(base.font_id.size + 0.3, base.font_id.family.clone());
            format.color = theme.palette.text.0;
            format.extra_letter_spacing = 0.15;
        }
        if italic {
            format.italics = true;
        }
        if code {
            format.font_id = FontId::monospace(base.font_id.size - 1.0);
            format.background = theme.palette.bg_input.0;
            format.color = theme.palette.accent_hover.0;
        }
        if detect_url(buffer).is_some() && buffer.trim_start().starts_with("http") {
            format.color = theme.palette.link.0;
            format.underline = Stroke::new(1.0, theme.palette.link.0);
        }
        job.append(buffer, 0.0, format);
        buffer.clear();
    }

    while i < chars.len() {
        let c = chars[i];
        // **bold**
        if c == '*' && i + 1 < chars.len() && chars[i + 1] == '*' {
            flush(job, &mut buffer, base, theme, bold, italic, code);
            bold = !bold;
            i += 2;
            continue;
        }
        // *italic* and _italic_
        if c == '*' || (c == '_' && !chars.get(i + 1).is_some_and(|n| n.is_alphanumeric())) {
            flush(job, &mut buffer, base, theme, bold, italic, code);
            italic = !italic;
            i += 1;
            continue;
        }
        if c == '`' {
            flush(job, &mut buffer, base, theme, bold, italic, code);
            code = !code;
            i += 1;
            continue;
        }
        // <@id> / <#id> / <:name:id> mentions
        if c == '<' {
            if let Some(end) = chars[i..].iter().position(|&x| x == '>') {
                let inner: String = chars[i + 1..i + end].iter().collect();
                let rendered = if let Some(rest) = inner.strip_prefix('@') {
                    let _ = rest;
                    Some(("@mention".to_string(), theme.palette.accent_hover.0))
                } else if let Some(rest) = inner.strip_prefix('#') {
                    let _ = rest;
                    Some(("#channel".to_string(), theme.palette.accent_hover.0))
                } else if inner.starts_with(':') {
                    let name = inner.split(':').nth(1).unwrap_or("emoji");
                    Some((format!(":{name}:"), theme.palette.warning.0))
                } else {
                    None
                };
                if let Some((label, color)) = rendered {
                    flush(job, &mut buffer, base, theme, bold, italic, code);
                    let mut format = base.clone();
                    format.color = color;
                    format.background = theme.palette.mention_bg.alpha(0.55);
                    job.append(&label, 0.0, format);
                    i += end + 1;
                    continue;
                }
            }
        }
        buffer.push(c);
        i += 1;
    }
    flush(job, &mut buffer, base, theme, bold, italic, code);
}

fn detect_url(s: &str) -> Option<(usize, usize)> {
    let lower = s.to_lowercase();
    for prefix in ["http://", "https://"] {
        if let Some(pos) = lower.find(prefix) {
            return Some((pos, s.len()));
        }
    }
    None
}

/// What the list needs to remember between frames: the pending jump-to-bottom
/// request and the last message count per channel.
pub struct MessageListState {
    pub scroll_to_bottom: bool,
    pub last_count: HashMap<Id, usize>,
}

impl Default for MessageListState {
    fn default() -> Self {
        MessageListState {
            scroll_to_bottom: true,
            last_count: HashMap::new(),
        }
    }
}

/// Faint separator used between day groups.
pub fn day_divider(ui: &mut Ui, theme: &Theme, label: &str) {
    let (rect, _) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), egui::Sense::hover());
    let painter = ui.painter();
    let y = rect.center().y;
    painter.line_segment(
        [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
        Stroke::new(1.0, theme.palette.border.alpha(0.5)),
    );
    painter.rect_filled(
        egui::Rect::from_center_size(
            rect.center(),
            Vec2::new(label.len() as f32 * 6.4 + 16.0, 16.0),
        ),
        egui::CornerRadius::same(8),
        theme.palette.bg_panel.0,
    );
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        FontId::proportional(theme.metrics.font_small - 0.5),
        theme.palette.text_faint.0,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_are_shortened() {
        assert_eq!(format_time("2024-05-01T12:34:56.789000+00:00"), "12:34");
        assert_eq!(format_time("garbage"), "");
    }

    #[test]
    fn url_detection() {
        assert_eq!(detect_url("see https://example.com"), Some((4, 23)));
        assert!(detect_url("no link here").is_none());
    }
}
