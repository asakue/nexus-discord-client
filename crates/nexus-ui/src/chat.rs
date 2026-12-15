//! Message list rendering with markdown-lite formatting.

use crate::theme::Theme;
use crate::widgets;
use eframe::egui::{
    self, Color32, FontFamily, FontId, RichText, Stroke, StrokeKind, Ui, Vec2,
};
use nexus_core::models::{Message, User};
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

/// Minutes between two ISO timestamps, used for message grouping.
fn minutes_between(a: &str, b: &str) -> i64 {
    let parse = |s: &str| -> Option<i64> {
        if s.len() < 19 {
            return None;
        }
        let h: i64 = s[11..13].parse().ok()?;
        let m: i64 = s[14..16].parse().ok()?;
        let sec: i64 = s[17..19].parse().ok()?;
        Some(h * 3600 + m * 60 + sec)
    };
    match (parse(a), parse(b)) {
        (Some(x), Some(y)) => (y - x).abs() / 60,
        _ => 60,
    }
}

pub struct MessageListState {
    /// Pending "jump to bottom" request.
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

/// Render the whole conversation.
pub fn message_list(
    ui: &mut Ui,
    theme: &Theme,
    me: Option<&User>,
    channel: Id,
    messages: &[Message],
    typing: &[(String, std::time::Instant)],
    state: &mut MessageListState,
    on_reply: &mut Option<Message>,
    on_load_more: &mut bool,
) {
    let prev_len = *state.last_count.get(&channel).unwrap_or(&0);
    let grow = messages.len() > prev_len;
    state.last_count.insert(channel, messages.len());

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .stick_to_bottom(grow || state.scroll_to_bottom)
        .show(ui, |ui| {
            ui.add_space(8.0);
            if !messages.is_empty() && ui.button("Load older messages").clicked() {
                *on_load_more = true;
            }
            ui.add_space(4.0);

            let mut previous: Option<&Message> = None;
            for message in messages {
                let grouped = previous
                    .map(|p| {
                        p.author.id == message.author.id
                            && message.referenced_message.is_none()
                            && minutes_between(&p.timestamp, &message.timestamp) < 6
                    })
                    .unwrap_or(false);
                message_row(
                    ui,
                    theme,
                    me,
                    message,
                    grouped,
                    on_reply,
                );
                previous = Some(message);
            }

            if !typing.is_empty() {
                ui.add_space(6.0);
                let names: Vec<&str> = typing.iter().map(|(n, _)| n.as_str()).take(3).collect();
                ui.label(
                    RichText::new(format!("{} is typing…", names.join(", ")))
                        .size(theme.metrics.font_small)
                        .italics()
                        .color(theme.palette.text_muted.0),
                );
            }
            ui.add_space(6.0);
        });
    state.scroll_to_bottom = false;
}

fn message_row(
    ui: &mut Ui,
    theme: &Theme,
    me: Option<&User>,
    message: &Message,
    grouped: bool,
    on_reply: &mut Option<Message>,
) {
    let m = &theme.metrics;
    let indent = m.avatar + m.spacing;

    egui::Frame::NONE
        .inner_margin(egui::Margin {
            left: 10,
            right: 10,
            top: if grouped { 1 } else { (m.message_gap * 0.6) as i8 },
            bottom: 1,
        })
        .corner_radius(egui::CornerRadius::same(m.radius_small as u8))
        .show(ui, |ui| {
            // Hover highlight + reply button on the right.
            let row_rect = ui.max_rect();
            if ui.rect_contains_pointer(row_rect) {
                ui.painter().rect_filled(
                    row_rect,
                    egui::CornerRadius::same(m.radius_small as u8),
                    theme.palette.hover.alpha(0.25),
                );
            }

            if let Some(reply) = &message.referenced_message {
                ui.horizontal(|ui| {
                    ui.add_space(indent * 0.5);
                    ui.label(
                        RichText::new(format!(
                            "↪ {} · {}",
                            reply.author.display_name(),
                            truncate(&reply.content.replace('\n', " "), 64)
                        ))
                        .size(m.font_small)
                        .color(theme.palette.text_faint.0),
                    );
                });
            }

            ui.horizontal_top(|ui| {
                if grouped {
                    let (rect, response) =
                        ui.allocate_exact_size(Vec2::new(m.avatar, m.avatar * 0.6), egui::Sense::hover());
                    if response.hovered() {
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            format_time(&message.timestamp),
                            FontId::proportional(m.font_small - 1.5),
                            theme.palette.text_faint.0,
                        );
                    }
                } else {
                    let color = user_color(theme, &message.author);
                    widgets::avatar(ui, message.author.display_name(), color, m.avatar, None);
                }

                ui.allocate_ui_with_layout(
                    Vec2::new(ui.available_width(), 0.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        if !grouped {
                            ui.horizontal(|ui| {
                                let color = user_color(theme, &message.author);
                                ui.label(
                                    RichText::new(message.author.display_name())
                                        .size(m.font_body)
                                        .strong()
                                        .color(color),
                                );
                                if message.author.bot {
                                    widgets::chip(
                                        ui,
                                        "BOT",
                                        theme.palette.on_accent.0,
                                        theme.palette.accent.alpha(0.85),
                                    );
                                }
                                if me.map(|u| u.id) == Some(message.author.id) {
                                    widgets::chip(
                                        ui,
                                        "you",
                                        theme.palette.text_muted.0,
                                        theme.palette.bg_elevated.0,
                                    );
                                }
                                ui.label(
                                    RichText::new(format_time(&message.timestamp))
                                        .size(m.font_small)
                                        .color(theme.palette.text_faint.0),
                                );
                                if message.edited_timestamp.is_some() {
                                    ui.label(
                                        RichText::new("(edited)")
                                            .size(m.font_small - 1.0)
                                            .color(theme.palette.text_faint.0),
                                    );
                                }
                                if message.pinned {
                                    ui.label(
                                        RichText::new("📌")
                                            .size(m.font_small)
                                            .color(theme.palette.warning.0),
                                    );
                                }
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui
                                            .small_button("↩")
                                            .on_hover_text("Reply")
                                            .clicked()
                                        {
                                            *on_reply = Some(message.clone());
                                        }
                                    },
                                );
                            });
                        }

                        if !message.content.trim().is_empty() {
                            render_content(ui, theme, &message.content);
                        }

                        if !message.attachments.is_empty() {
                            ui.add_space(4.0);
                            for attachment in &message.attachments {
                                attachment_card(ui, theme, attachment);
                            }
                        }

                        for embed in &message.embeds {
                            embed_card(ui, theme, embed);
                        }

                        if !message.reactions.is_empty() {
                            ui.horizontal_wrapped(|ui| {
                                for reaction in &message.reactions {
                                    let fg = if reaction.me {
                                        theme.palette.accent.0
                                    } else {
                                        theme.palette.text_muted.0
                                    };
                                    let bg = if reaction.me {
                                        theme.palette.accent.alpha(0.18)
                                    } else {
                                        theme.palette.bg_elevated.alpha(0.9)
                                    };
                                    widgets::chip(
                                        ui,
                                        &format!("{} {}", reaction.glyph(), reaction.count),
                                        fg,
                                        bg,
                                    );
                                }
                            });
                        }
                    },
                );
            });
        });
}

fn attachment_card(ui: &mut Ui, theme: &Theme, attachment: &nexus_core::models::Attachment) {
    let kind = if attachment.is_image() { "🖼" } else { "📎" };
    egui::Frame::NONE
        .fill(theme.palette.bg_elevated.alpha(0.8))
        .stroke(Stroke::new(1.0, theme.palette.border.alpha(0.8)))
        .corner_radius(egui::CornerRadius::same(theme.metrics.radius_small as u8))
        .inner_margin(egui::Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(kind).size(14.0));
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new(&attachment.filename)
                            .size(theme.metrics.font_small + 0.5)
                            .color(theme.palette.link.0),
                    );
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(attachment.human_size())
                                .size(theme.metrics.font_small - 1.0)
                                .color(theme.palette.text_faint.0),
                        );
                        if let (Some(w), Some(h)) = (attachment.width, attachment.height) {
                            ui.label(
                                RichText::new(format!("{w}×{h}"))
                                    .size(theme.metrics.font_small - 1.0)
                                    .color(theme.palette.text_faint.0),
                            );
                        }
                    });
                });
            });
        });
}

fn embed_card(ui: &mut Ui, theme: &Theme, embed: &nexus_core::models::Embed) {
    let accent = embed
        .color
        .map(|c| Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8))
        .unwrap_or(theme.palette.accent.0);
    egui::Frame::NONE
        .fill(theme.palette.bg_elevated.alpha(0.6))
        .stroke(Stroke::new(1.0, theme.palette.border.alpha(0.7)))
        .corner_radius(egui::CornerRadius::same(theme.metrics.radius_small as u8))
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            let rect = ui.max_rect();
            ui.painter().rect_filled(
                egui::Rect::from_min_size(rect.min, Vec2::new(3.0, rect.height())),
                egui::CornerRadius::same(2),
                accent,
            );
            ui.add_space(2.0);
            if let Some(title) = &embed.title {
                ui.label(
                    RichText::new(title)
                        .strong()
                        .color(theme.palette.text.0)
                        .size(theme.metrics.font_body),
                );
            }
            if let Some(desc) = &embed.description {
                widgets::wrapped_label(
                    ui,
                    &truncate(desc, 700),
                    theme.metrics.font_body - 1.0,
                    theme.palette.text_muted.0,
                );
            }
            for field in &embed.fields {
                ui.add_space(2.0);
                ui.label(
                    RichText::new(&field.name)
                        .size(theme.metrics.font_small)
                        .strong()
                        .color(theme.palette.text.0),
                );
                widgets::wrapped_label(
                    ui,
                    &field.value,
                    theme.metrics.font_small,
                    theme.palette.text_muted.0,
                );
            }
        });
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max).collect();
        out.push('…');
        out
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
                job.append("▎ ", 0.0, egui::TextFormat { color: theme.palette.accent.0, ..base.clone() });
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

/// Small right-aligned "typing" dots indicator for the composer.
pub fn typing_dots(ui: &mut Ui, theme: &Theme, t: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(18.0), egui::Sense::hover());
    let painter = ui.painter();
    for i in 0..3 {
        let phase = (t * 2.5 + i as f32 * 0.4).sin().abs();
        let y = rect.center().y - phase * 3.0;
        painter.circle_filled(
            egui::pos2(rect.left() + 3.0 + i as f32 * 5.0, y),
            1.8,
            theme.palette.text_muted.alpha(0.4 + phase * 0.6),
        );
    }
}

/// Faint separator used between day groups.
pub fn day_divider(ui: &mut Ui, theme: &Theme, label: &str) {
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), 22.0),
        egui::Sense::hover(),
    );
    let painter = ui.painter();
    let y = rect.center().y;
    painter.line_segment(
        [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
        Stroke::new(1.0, theme.palette.border.alpha(0.5)),
    );
    painter.rect_filled(
        egui::Rect::from_center_size(rect.center(), Vec2::new(label.len() as f32 * 6.4 + 16.0, 16.0)),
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
    let _ = StrokeKind::Inside;
    let _ = FontFamily::Monospace;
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
    fn grouping_window() {
        assert_eq!(
            minutes_between("2024-05-01T12:00:00.0+00:00", "2024-05-01T12:04:00.0+00:00"),
            4
        );
        assert!(minutes_between("2024-05-01T12:00:00.0+00:00", "2024-05-01T13:30:00.0+00:00") > 6);
    }

    #[test]
    fn url_detection() {
        assert_eq!(detect_url("see https://example.com"), Some((4, 23)));
        assert!(detect_url("no link here").is_none());
    }
}
