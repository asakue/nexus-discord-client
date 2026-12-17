//! Message-list helpers shared by the app: user colours, timestamps and the
//! markdown-lite text renderer. Message rows live in `ui::chat`.

use crate::theme::Theme;
use eframe::egui::{self, Color32, FontId, OpenUrl, Stroke, Ui, Vec2};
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
    format_time_fmt(iso, true)
}

pub fn format_time_fmt(iso: &str, clock_24h: bool) -> String {
    if iso.len() < 16 {
        return String::new();
    }
    let hh = &iso[11..13];
    let mm = &iso[14..16];
    if clock_24h {
        return format!("{hh}:{mm}");
    }
    let Ok(h) = hh.parse::<u32>() else {
        return format!("{hh}:{mm}");
    };
    let (h12, suffix) = match h {
        0 => (12, "AM"),
        1..=11 => (h, "AM"),
        12 => (12, "PM"),
        13..=23 => (h - 12, "PM"),
        _ => (h, ""),
    };
    format!("{h12}:{mm} {suffix}")
}

/// Markdown-lite: **bold**, *italic*, `code`, ```blocks```, clickable links, and resolved mentions.
pub fn render_content(
    ui: &mut Ui,
    theme: &Theme,
    content: &str,
    mentions: &[User],
    channel_names: &HashMap<Id, String>,
) {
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
                    "▎ ",
                    0.0,
                    egui::TextFormat {
                        color: theme.palette.accent.0,
                        ..base.clone()
                    },
                );
            }
            let first_url = inline_markdown(&mut job, text, theme, &base, mentions, channel_names);
            let resp = ui.add(
                egui::Label::new(job)
                    .sense(if first_url.is_some() {
                        egui::Sense::click()
                    } else {
                        egui::Sense::hover()
                    })
                    .selectable(true),
            );
            if let Some(url) = first_url {
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if resp.clicked() {
                    ui.ctx().open_url(OpenUrl::new_tab(url));
                }
            }
        }
    }
}

fn inline_markdown(
    job: &mut egui::text::LayoutJob,
    text: &str,
    theme: &Theme,
    base: &egui::TextFormat,
    mentions: &[User],
    channel_names: &HashMap<Id, String>,
) -> Option<String> {
    let mut bold = false;
    let mut italic = false;
    let mut code = false;
    let mut first_url: Option<String> = None;
    let mut idx = 0usize;
    let mut plain_start = 0usize;
    let bytes = text.as_bytes();

    #[derive(Clone, Copy)]
    struct StyleFlags {
        bold: bool,
        italic: bool,
        code: bool,
    }

    fn flush_slice(
        job: &mut egui::text::LayoutJob,
        slice: &str,
        base: &egui::TextFormat,
        theme: &Theme,
        flags: StyleFlags,
        first_url: &mut Option<String>,
    ) {
        if slice.is_empty() {
            return;
        }
        if !flags.code {
            // Split inline URLs out of plain text segments so links render properly even mid-sentence.
            let mut rest = slice;
            while let Some((start, end)) = detect_url(rest) {
                if start > 0 {
                    append_styled(job, &rest[..start], base, theme, flags, false);
                }
                let url = &rest[start..end];
                if first_url.is_none() {
                    *first_url = Some(url.to_string());
                }
                append_styled(job, url, base, theme, flags, true);
                rest = &rest[end..];
            }
            if !rest.is_empty() {
                append_styled(job, rest, base, theme, flags, false);
            }
            return;
        }
        append_styled(job, slice, base, theme, flags, false);
    }

    fn append_styled(
        job: &mut egui::text::LayoutJob,
        slice: &str,
        base: &egui::TextFormat,
        theme: &Theme,
        flags: StyleFlags,
        is_link: bool,
    ) {
        let mut format = base.clone();
        if flags.bold {
            format.font_id = FontId::new(base.font_id.size + 0.3, base.font_id.family.clone());
            format.color = theme.palette.text.0;
            format.extra_letter_spacing = 0.15;
        }
        if flags.italic {
            format.italics = true;
        }
        if flags.code {
            format.font_id = FontId::monospace(base.font_id.size - 1.0);
            format.background = theme.palette.bg_input.0;
            format.color = theme.palette.accent_hover.0;
        }
        if is_link {
            format.color = theme.palette.link.0;
            format.underline = Stroke::new(1.0, theme.palette.link.0);
        }
        job.append(slice, 0.0, format);
    }

    while idx < text.len() {
        let b = bytes[idx];
        let flags = StyleFlags { bold, italic, code };
        if b == b'*' && bytes.get(idx + 1) == Some(&b'*') {
            flush_slice(
                job,
                &text[plain_start..idx],
                base,
                theme,
                flags,
                &mut first_url,
            );
            bold = !bold;
            idx += 2;
            plain_start = idx;
            continue;
        }
        if b == b'*'
            || (b == b'_'
                && !text[idx + 1..]
                    .chars()
                    .next()
                    .is_some_and(|n| n.is_alphanumeric()))
        {
            flush_slice(
                job,
                &text[plain_start..idx],
                base,
                theme,
                flags,
                &mut first_url,
            );
            italic = !italic;
            idx += 1;
            plain_start = idx;
            continue;
        }
        if b == b'`' {
            flush_slice(
                job,
                &text[plain_start..idx],
                base,
                theme,
                flags,
                &mut first_url,
            );
            code = !code;
            idx += 1;
            plain_start = idx;
            continue;
        }
        if b == b'<' && !code {
            if let Some(rel_end) = text[idx + 1..].find('>') {
                let inner = &text[idx + 1..idx + 1 + rel_end];
                let rendered: Option<(std::borrow::Cow<'static, str>, Color32)> =
                    if let Some(rest) = inner.strip_prefix('@') {
                        let raw_id = rest.trim_start_matches('!');
                        let label = raw_id
                            .parse::<u64>()
                            .ok()
                            .and_then(|id| mentions.iter().find(|u| u.id.0 == id))
                            .map(|u| std::borrow::Cow::Owned(format!("@{}", u.display_name())))
                            .unwrap_or(std::borrow::Cow::Borrowed("@user"));
                        Some((label, theme.palette.accent_hover.0))
                    } else if let Some(rest) = inner.strip_prefix('#') {
                        let label = rest
                            .parse::<u64>()
                            .ok()
                            .and_then(|id| channel_names.get(&Id(id)))
                            .map(|name| std::borrow::Cow::Owned(format!("#{name}")))
                            .unwrap_or(std::borrow::Cow::Borrowed("#channel"));
                        Some((label, theme.palette.accent_hover.0))
                    } else if inner.starts_with(':') || inner.starts_with("a:") {
                        let name = inner.split(':').nth(1).unwrap_or("emoji");
                        Some((
                            std::borrow::Cow::Owned(format!(":{name}:")),
                            theme.palette.warning.0,
                        ))
                    } else {
                        None
                    };
                if let Some((label, color)) = rendered {
                    flush_slice(
                        job,
                        &text[plain_start..idx],
                        base,
                        theme,
                        flags,
                        &mut first_url,
                    );
                    let mut format = base.clone();
                    format.color = color;
                    format.background = theme.palette.mention_bg.alpha(0.55);
                    job.append(&label, 0.0, format);
                    idx += 1 + rel_end + 1;
                    plain_start = idx;
                    continue;
                }
            }
        }
        let ch_len = if b < 0x80 {
            1
        } else {
            text[idx..].chars().next().map_or(1, char::len_utf8)
        };
        idx += ch_len;
    }
    flush_slice(
        job,
        &text[plain_start..],
        base,
        theme,
        StyleFlags { bold, italic, code },
        &mut first_url,
    );
    first_url
}

fn detect_url(s: &str) -> Option<(usize, usize)> {
    let bytes = s.as_bytes();
    let mut start = None;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'h' || bytes[i] == b'H' {
            let tail = &bytes[i..];
            if (tail.len() >= 8 && tail[..8].eq_ignore_ascii_case(b"https://"))
                || (tail.len() >= 7 && tail[..7].eq_ignore_ascii_case(b"http://"))
            {
                start = Some(i);
                break;
            }
        }
        i += 1;
    }
    let start = start?;
    let end = s[start..]
        .find(|c: char| c.is_whitespace() || matches!(c, ')' | ']' | '>' | '"' | '\''))
        .map(|rel| start + rel)
        .unwrap_or(s.len());
    if end > start + 8 {
        Some((start, end))
    } else {
        None
    }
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
    let font = FontId::proportional(theme.metrics.font_small - 0.5);
    let galley = painter.layout_no_wrap(label.to_string(), font, theme.palette.text_faint.0);
    let pill_w = galley.size().x + 18.0;
    painter.rect_filled(
        egui::Rect::from_center_size(rect.center(), Vec2::new(pill_w, 16.0)),
        egui::CornerRadius::same(8),
        theme.palette.bg_panel.0,
    );
    let text_pos = egui::Align2::CENTER_CENTER
        .anchor_size(rect.center(), galley.size())
        .min;
    painter.galley(text_pos, galley, theme.palette.text_faint.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_are_shortened() {
        assert_eq!(format_time("2024-05-01T12:34:56.789000+00:00"), "12:34");
        assert_eq!(
            format_time_fmt("2024-05-01T15:05:00+00:00", false),
            "3:05 PM"
        );
        assert_eq!(format_time("garbage"), "");
    }

    #[test]
    fn url_detection() {
        assert_eq!(detect_url("see https://example.com!"), Some((4, 24)));
        assert_eq!(detect_url("see https://example.com ok"), Some((4, 23)));
        assert_eq!(detect_url("Case HTTPS://Example.COM/Path)"), Some((5, 29)));
        assert_eq!(detect_url("HTTP://abc.xyz/1"), Some((0, 16)));
        assert!(detect_url("http://a").is_none());
        assert!(detect_url("no link here").is_none());
    }

    #[test]
    fn url_detection_utf8_expanding_lowercase_edge_case() {
        // 'İ' (U+0130) is 2 bytes in UTF-8 and expands to 3 bytes under to_lowercase().
        // ASCII case-insensitive scanning must return exact UTF-8 byte offsets into the original &str.
        let s = "İ привет https://example.org/тест ok";
        let (start, end) = detect_url(s).expect("url found");
        assert_eq!(&s[start..end], "https://example.org/тест");
    }

    #[test]
    fn inline_markdown_parity_and_utf8() {
        let theme = crate::theme::builtin_themes().into_iter().next().unwrap();
        let base = egui::TextFormat::default();
        let mentions = vec![User {
            id: Id(42),
            username: "alisa".into(),
            global_name: Some("Алиса".into()),
            ..Default::default()
        }];
        let mut channel_names = HashMap::new();
        channel_names.insert(Id(99), "общий".to_string());

        let mut job = egui::text::LayoutJob::default();
        let line = "Привет **мир** *курс* _слово_не_курсив _вот_ `код https://no.link` <@!42> <#99> <a:wave:1> <unknown> https://nexus.example/a";
        let first_url = inline_markdown(&mut job, line, &theme, &base, &mentions, &channel_names);

        assert_eq!(first_url.as_deref(), Some("https://nexus.example/a"));
        assert!(job.text.contains("мир"));
        assert!(job.text.contains("курс"));
        assert!(job.text.contains("слово_не_курсив"));
        assert!(job.text.contains("вот"));
        assert!(job.text.contains("@Алиса"));
        assert!(job.text.contains("#общий"));
        assert!(job.text.contains(":wave:"));
        assert!(job.text.contains("<unknown>"));
        assert!(!job.text.contains("**"));

        // Verify bold, italic, code, mention, and link sections received distinct formatting.
        let sec_str =
            |s: &egui::text::LayoutSection| &job.text[s.byte_range.start.0..s.byte_range.end.0];
        let has_bold = job
            .sections
            .iter()
            .any(|s| sec_str(s) == "мир" && s.format.extra_letter_spacing > 0.0);
        let has_italic = job
            .sections
            .iter()
            .any(|s| sec_str(s) == "курс" && s.format.italics);
        let has_code = job.sections.iter().any(|s| {
            sec_str(s) == "код https://no.link" && s.format.background != Color32::TRANSPARENT
        });
        let has_link = job
            .sections
            .iter()
            .any(|s| sec_str(s) == "https://nexus.example/a" && s.format.underline != Stroke::NONE);
        assert!(has_bold);
        assert!(has_italic);
        assert!(has_code);
        assert!(has_link);
    }

    #[test]
    fn format_1000_messages_sanity_timing() {
        let theme = crate::theme::builtin_themes().into_iter().next().unwrap();
        let base = egui::TextFormat::default();
        let mentions = vec![User {
            id: Id(7),
            username: "bob".into(),
            global_name: Some("Боб".into()),
            ..Default::default()
        }];
        let mut channel_names = HashMap::new();
        channel_names.insert(Id(10), "general".to_string());
        let sample = "Сообщение с **жирным**, *курсивом*, `кодом`, <@7>, <#10> и https://example.com/path?x=1";

        let start = std::time::Instant::now();
        let mut total_sections = 0usize;
        for _ in 0..1000 {
            let mut job = egui::text::LayoutJob::default();
            let url = inline_markdown(&mut job, sample, &theme, &base, &mentions, &channel_names);
            assert!(url.is_some());
            total_sections += job.sections.len();
        }
        let elapsed = start.elapsed();
        assert!(total_sections >= 5000);
        assert!(
            elapsed < std::time::Duration::from_secs(2),
            "1000 markdown parses took too long: {elapsed:?}"
        );
    }
}
