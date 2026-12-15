//! The conversation: channel header, message rows with reactions and the
//! rounded composer, all on Discord's measurements.

use crate::chat;
use crate::theme::Theme;
use crate::ui::{icons, Icon};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2,
};
use nexus_core::models::{Channel, ChannelKind, Message, User};

#[derive(Default)]
pub struct HeaderAction {
    pub toggle_members: bool,
    pub focus_search: bool,
}

/// Channel header: hash and name, topic, then the tool cluster on the right.
pub fn channel_header(
    ui: &mut Ui,
    theme: &Theme,
    channel: &Channel,
    member_count: u32,
    show_members: bool,
) -> HeaderAction {
    let mut action = HeaderAction::default();
    let m = &theme.metrics;
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), m.header_height),
        Sense::hover(),
    );
    ui.painter()
        .rect_filled(rect, CornerRadius::ZERO, theme.palette.bg_header.0);
    // Discord's header shadow: one dark line plus a softer second one.
    ui.painter().rect_filled(
        Rect::from_min_size(
            Pos2::new(rect.min.x, rect.max.y - 1.0),
            Vec2::new(rect.width(), 1.0),
        ),
        CornerRadius::ZERO,
        Color32::from_black_alpha(40),
    );

    let is_voice = matches!(channel.kind(), ChannelKind::Voice | ChannelKind::Stage);
    icons::draw(
        ui.painter(),
        Rect::from_center_size(
            Pos2::new(rect.min.x + 24.0, rect.center().y),
            Vec2::splat(24.0),
        ),
        if is_voice { Icon::Speaker } else { Icon::Hash },
        theme.palette.text_faint.0,
    );
    let name_font = crate::ui::bold(m.font_heading);
    let name = channel.label();
    let name_clip = Rect::from_min_max(
        Pos2::new(rect.min.x + 44.0, rect.min.y),
        Pos2::new((rect.max.x - 420.0).max(rect.min.x + 120.0), rect.max.y),
    );
    ui.painter().with_clip_rect(name_clip).text(
        Pos2::new(rect.min.x + 44.0, rect.center().y),
        Align2::LEFT_CENTER,
        &name,
        name_font,
        theme.text_strong(),
    );
    let name_end = rect.min.x + 44.0 + name.chars().count() as f32 * 8.6;

    if let Some(topic) = channel.topic.as_ref().filter(|t| !t.is_empty()) {
        let divider = Rect::from_min_size(
            Pos2::new(name_end + 12.0, rect.center().y - 12.0),
            Vec2::new(1.0, 24.0),
        );
        ui.painter()
            .rect_filled(divider, CornerRadius::ZERO, theme.overlay(0.1));
        let text_left = name_end + 24.0;
        let avail = (rect.max.x - 380.0 - text_left).max(0.0);
        if avail > 60.0 {
            let clipped = ui.painter().with_clip_rect(Rect::from_min_size(
                Pos2::new(text_left, rect.min.y),
                Vec2::new(avail, rect.height()),
            ));
            clipped.text(
                Pos2::new(text_left, rect.center().y),
                Align2::LEFT_CENTER,
                topic,
                FontId::proportional(14.0),
                theme.palette.text_faint.0,
            );
        }
    }

    // Tools, laid out from the right edge inwards.
    let mut x = rect.max.x - 8.0;
    let mut tool = |ui: &mut Ui, icon: Icon, size: f32| -> egui::Response {
        x -= size;
        let r = Rect::from_min_size(
            Pos2::new(x, rect.center().y - size * 0.5),
            Vec2::splat(size),
        );
        let resp = ui.interact(r, ui.id().with(icon as u8).with(size as i32), Sense::click());
        if resp.hovered() {
            ui.painter()
                .rect_filled(r.shrink(2.0), theme.radius(4.0), theme.overlay(0.06));
        }
        icons::draw(
            ui.painter(),
            r.shrink(size * 0.26),
            icon,
            if resp.hovered() {
                theme.text_strong()
            } else {
                theme.palette.text_muted.0
            },
        );
        x -= 4.0;
        resp
    };

    if tool(ui, Icon::Help, 32.0).clicked() {
        action.focus_search = false;
    }
    tool(ui, Icon::Inbox, 32.0);
    tool(ui, Icon::Pin, 32.0);
    tool(ui, Icon::Bell, 32.0);
    tool(ui, Icon::Thread, 32.0);

    if member_count > 0 {
        x -= 8.0;
        x -= 52.0;
        let r = Rect::from_min_size(
            Pos2::new(x, rect.center().y - 15.0),
            Vec2::new(52.0, 30.0),
        );
        let resp = ui.interact(r, ui.id().with("members"), Sense::click());
        if resp.hovered() {
            ui.painter()
                .rect_filled(r.shrink(2.0), theme.radius(4.0), theme.overlay(0.06));
        }
        let color = if show_members {
            theme.text_strong()
        } else {
            theme.palette.text_muted.0
        };
        icons::draw(
            ui.painter(),
            Rect::from_center_size(
                Pos2::new(r.min.x + 12.0, r.center().y),
                Vec2::splat(18.0),
            ),
            Icon::Members,
            color,
        );
        ui.painter().text(
            Pos2::new(r.min.x + 24.0, r.center().y),
            Align2::LEFT_CENTER,
            member_count.to_string(),
            crate::ui::bold(13.0),
            color,
        );
        if resp.clicked() {
            action.toggle_members = true;
        }
    }

    // Search field, 144×28 like the real client.
    let width = 144.0f32.min((x - rect.min.x - 220.0).max(80.0));
    x -= width + 8.0;
    let r = Rect::from_min_size(
        Pos2::new(x, rect.center().y - 14.0),
        Vec2::new(width, 28.0),
    );
    let resp = ui.interact(r, ui.id().with("search"), Sense::click());
    ui.painter().rect_filled(
        r,
        theme.radius(4.0),
        if resp.hovered() {
            theme.floating()
        } else {
            theme.palette.bg_input.0
        },
    );
    ui.painter().text(
        Pos2::new(r.min.x + 8.0, r.center().y),
        Align2::LEFT_CENTER,
        "Поиск",
        FontId::proportional(14.0),
        theme.palette.text_faint.0,
    );
    icons::draw(
        ui.painter(),
        Rect::from_center_size(
            Pos2::new(r.max.x - 14.0, r.center().y),
            Vec2::splat(14.0),
        ),
        Icon::Search,
        theme.palette.text_faint.alpha(0.8),
    );
    if resp.clicked() {
        action.focus_search = true;
    }

    action
}

/// A saturated colour per user, used for their name in chat.
fn author_color(theme: &Theme, user: &User) -> Color32 {
    let base = chat::user_color(theme, user);
    if theme.dark {
        let [r, g, b, _] = base.to_array();
        Color32::from_rgb(
            (r as f32 * 0.72 + 78.0).min(255.0) as u8,
            (g as f32 * 0.72 + 78.0).min(255.0) as u8,
            (b as f32 * 0.72 + 78.0).min(255.0) as u8,
        )
    } else {
        base
    }
}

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

fn reactions(ui: &mut Ui, theme: &Theme, message: &Message, me: Option<&User>) {
    if message.reactions.is_empty() {
        return;
    }
    ui.add_space(2.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for reaction in &message.reactions {
            let mine = reaction.me && me.is_some();
            let label = format!("{} {}", reaction.glyph(), reaction.count);
            let bg = if mine {
                theme.palette.reaction_me.0
            } else {
                theme.palette.reaction.0
            };
            let text = RichText::new(label)
                .size(14.0)
                .color(if mine {
                    theme.text_strong()
                } else {
                    theme.palette.text_muted.0
                });
            let button = egui::Button::new(text)
                .fill(bg)
                .stroke(Stroke::new(1.0, theme.palette.divider.alpha(0.5)))
                .corner_radius(theme.radius(8.0));
            ui.add(button);
        }
    });
}

fn attachments(ui: &mut Ui, theme: &Theme, message: &Message) {
    for attachment in &message.attachments {
        ui.add_space(2.0);
        let name = if attachment.filename.is_empty() {
            "вложение"
        } else {
            attachment.filename.as_str()
        };
        let text = if attachment.size > 0 {
            format!("{name}  ·  {}", human_size(attachment.size))
        } else {
            name.to_string()
        };
        let (rect, _) = ui.allocate_exact_size(
            Vec2::new(ui.available_width().min(420.0), 22.0),
            Sense::click(),
        );
        icons::draw(
            ui.painter(),
            Rect::from_center_size(
                Pos2::new(rect.min.x + 8.0, rect.center().y),
                Vec2::splat(16.0),
            ),
            Icon::Download,
            theme.palette.link.0,
        );
        ui.painter().with_clip_rect(rect).text(
            Pos2::new(rect.min.x + 22.0, rect.center().y),
            Align2::LEFT_CENTER,
            text,
            FontId::proportional(14.0),
            theme.palette.link.0,
        );
    }
    for embed in &message.embeds {
        let title = embed.title.clone().unwrap_or_else(|| "embed".into());
        egui::Frame::NONE
            .fill(theme.palette.bg_sidebar.0)
            .corner_radius(theme.radius(4.0))
            .inner_margin(egui::Margin::symmetric(10, 8))
            .stroke(Stroke::new(1.0, theme.overlay(0.06)))
            .show(ui, |ui| {
                ui.set_max_width(420.0);
                ui.label(
                    RichText::new(title)
                        .size(14.0)
                        .strong()
                        .color(theme.text_strong()),
                );
                if let Some(desc) = &embed.description {
                    ui.label(
                        RichText::new(desc)
                            .size(13.0)
                            .color(theme.palette.text_muted.0),
                    );
                }
            });
    }
}

fn human_size(bytes: u64) -> String {
    let kb = bytes as f64 / 1024.0;
    if kb < 1024.0 {
        format!("{kb:.0} KB")
    } else {
        format!("{:.1} MB", kb / 1024.0)
    }
}

/// Hover toolbar: add reaction, reply, more — floated over the row's top-right.
fn hover_toolbar(ui: &mut Ui, theme: &Theme, rect: Rect) {
    let height = 32.0;
    let width = 3.0 * 32.0 + 8.0;
    let bar = Rect::from_min_size(
        Pos2::new(rect.max.x - width, rect.min.y + 2.0),
        Vec2::new(width, height),
    );
    let painter = ui.painter();
    painter.rect_filled(bar, theme.radius(4.0), theme.floating());
    painter.rect_stroke(
        bar,
        theme.radius(4.0),
        Stroke::new(1.0, Color32::from_black_alpha(60)),
        egui::StrokeKind::Inside,
    );
    for (i, icon) in [Icon::AddReaction, Icon::Reply, Icon::More].iter().enumerate() {
        let r = Rect::from_min_size(
            Pos2::new(bar.min.x + 4.0 + i as f32 * 32.0, bar.min.y + 2.0),
            Vec2::splat(28.0),
        );
        icons::draw(
            painter,
            r.shrink(6.0),
            *icon,
            theme.palette.text_muted.0,
        );
    }
}

fn message_row(
    ui: &mut Ui,
    theme: &Theme,
    message: &Message,
    grouped: bool,
    me: Option<&User>,
    reply_clicked: &mut Option<Message>,
    show_avatars: bool,
    show_timestamps: bool,
    show_toolbar: bool,
) {
    let m = &theme.metrics;
    let full_width = ui.available_width();
    let start = ui.cursor().min;
    let gutter = 72.0;

    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        if !grouped && show_avatars {
            let (rect, resp) = ui.allocate_exact_size(
                Vec2::new(gutter, m.avatar_message),
                Sense::click(),
            );
            let center = Pos2::new(rect.min.x + 16.0 + m.avatar_message * 0.5, rect.center().y);
            let color = chat::user_color(theme, &message.author);
            let avatar = message.author.avatar_url(96);
            crate::ui::face(
                ui,
                Rect::from_center_size(center, Vec2::splat(m.avatar_message)),
                message.author.display_name(),
                color,
                avatar.as_deref(),
            );
            if resp.clicked() {
                *reply_clicked = Some(message.clone());
            }
        } else {
            let w = if show_avatars { gutter } else { 16.0 };
            let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 1.0), Sense::hover());
            let _ = rect;
        }

        ui.vertical(|ui| {
            ui.set_width((full_width - if show_avatars { gutter } else { 16.0 } - 16.0).max(80.0));
            if !grouped {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.label(
                        RichText::new(message.author.display_name())
                            .font(crate::ui::bold(m.font_body))
                            .color(author_color(theme, &message.author)),
                    );
                    if message.author.bot {
                        let (rect, _) =
                            ui.allocate_exact_size(Vec2::new(32.0, 15.0), Sense::hover());
                        ui.painter()
                            .rect_filled(rect, theme.radius(3.0), theme.palette.accent.0);
                        ui.painter().text(
                            rect.center(),
                            Align2::CENTER_CENTER,
                            "BOT",
                            crate::ui::bold(10.0),
                            Color32::WHITE,
                        );
                    }
                    if show_timestamps {
                        ui.label(
                            RichText::new(chat::format_time(&message.timestamp))
                                .size(12.0)
                                .color(theme.palette.text_faint.0),
                        );
                    }
                });
            }
            ui.spacing_mut().item_spacing.y = 0.0;

            if let Some(reference) = &message.referenced_message {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let (rect, _) =
                        ui.allocate_exact_size(Vec2::new(3.0, 16.0), Sense::hover());
                    ui.painter()
                        .rect_filled(rect, theme.radius(2.0), theme.palette.text_faint.alpha(0.5));
                    ui.label(
                        RichText::new(reference.author.display_name())
                            .font(crate::ui::bold(13.0))
                            .color(theme.palette.text_muted.0),
                    );
                    let preview: String = reference.content.chars().take(80).collect();
                    ui.label(
                        RichText::new(preview)
                            .size(13.0)
                            .color(theme.palette.text_faint.0),
                    );
                });
            }
            if !message.content.is_empty() {
                chat::render_content(ui, theme, &message.content);
            }
            attachments(ui, theme, message);
            reactions(ui, theme, message, me);
            if message.edited_timestamp.is_some() {
                ui.label(
                    RichText::new("(изменено)")
                        .size(11.0)
                        .color(theme.palette.text_faint.alpha(0.8)),
                );
            }
        });
    });

    let rect = Rect::from_min_max(
        Pos2::new(start.x, start.y),
        Pos2::new(start.x + full_width, ui.cursor().min.y),
    );
    if ui.rect_contains_pointer(rect) {
        ui.painter().rect_filled(
            rect,
            CornerRadius::ZERO,
            if theme.dark {
                Color32::from_black_alpha(18)
            } else {
                Color32::from_black_alpha(6)
            },
        );
        if show_toolbar {
            hover_toolbar(ui, theme, rect);
        }
    }
    ui.add_space(m.message_gap.max(2.0));
}

#[derive(Default)]
pub struct MessagesAction {
    pub reply: Option<Message>,
    pub load_more: bool,
}

/// The scrolling message list with day dividers, grouping and typing state.
pub fn messages(
    ui: &mut Ui,
    theme: &Theme,
    me: Option<&User>,
    messages: &[Message],
    typing: &[(String, std::time::Instant)],
    grow: bool,
    show_avatars: bool,
    show_timestamps: bool,
    show_toolbar: bool,
) -> MessagesAction {
    let mut action = MessagesAction::default();
    let padding = theme.metrics.padding_chat;

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .stick_to_bottom(grow)
        .id_salt("nexus-messages")
        .show(ui, |ui| {
            ui.add_space(8.0);
            if !messages.is_empty() {
                ui.horizontal(|ui| {
                    ui.add_space(padding);
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Загрузить ещё")
                                    .size(12.0)
                                    .color(theme.palette.text_muted.0),
                            )
                            .fill(theme.palette.bg_sidebar.alpha(0.7))
                            .stroke(Stroke::NONE)
                            .corner_radius(theme.radius(4.0)),
                        )
                        .clicked()
                    {
                        action.load_more = true;
                    }
                });
                ui.add_space(4.0);
            }

            let mut day = String::new();
            let mut previous: Option<&Message> = None;
            for message in messages {
                let this_day = message.timestamp.get(..10).unwrap_or("").to_string();
                if this_day != day && !this_day.is_empty() {
                    day = this_day.clone();
                    ui.add_space(8.0);
                    chat::day_divider(ui, theme, &friendly_day(&day));
                    ui.add_space(2.0);
                    previous = None;
                }
                let grouped = previous
                    .map(|p| {
                        p.author.id == message.author.id
                            && message.referenced_message.is_none()
                            && minutes_between(&p.timestamp, &message.timestamp) < 5
                    })
                    .unwrap_or(false);
                // Discord insets message rows by 16 px on both sides.
                ui.horizontal(|ui| {
                    ui.add_space(padding);
                    ui.vertical(|ui| {
                        message_row(
                            ui,
                            theme,
                            message,
                            grouped,
                            me,
                            &mut action.reply,
                            show_avatars,
                            show_timestamps,
                            show_toolbar,
                        );
                    });
                });
                previous = Some(message);
            }

            if !typing.is_empty() {
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    ui.add_space(padding);
                    let names = typing
                        .iter()
                        .map(|(n, _)| n.clone())
                        .collect::<Vec<_>>()
                        .join(", ");
                    ui.label(
                        RichText::new(format!("{names} печатает"))
                            .size(13.0)
                            .color(theme.palette.text_muted.0),
                    );
                    let t = ui.input(|i| i.time) as f32;
                    let (dots, _) =
                        ui.allocate_exact_size(Vec2::new(16.0, 12.0), Sense::hover());
                    for i in 0..3 {
                        let phase = ((t * 3.0 - i as f32 * 0.22).sin() * 0.5 + 0.5)
                            .clamp(0.0, 1.0);
                        ui.painter().circle_filled(
                            Pos2::new(dots.min.x + 3.0 + i as f32 * 5.0, dots.center().y + 3.0),
                            1.7,
                            theme.palette.text_muted.alpha(0.35 + 0.6 * phase),
                        );
                    }
                });
            }
            ui.add_space(16.0);
        });

    action
}

fn friendly_day(iso: &str) -> String {
    const MONTHS: [&str; 12] = [
        "января", "февраля", "марта", "апреля", "мая", "июня", "июля", "августа", "сентября",
        "октября", "ноября", "декабря",
    ];
    let parts: Vec<&str> = iso.split('-').collect();
    if parts.len() != 3 {
        return iso.to_string();
    }
    let month = parts[1]
        .parse::<usize>()
        .ok()
        .and_then(|m| MONTHS.get(m.saturating_sub(1)));
    let day = parts[2].parse::<u32>().ok();
    match (month, day) {
        (Some(month), Some(day)) => format!("{day} {month} {}", parts[0]),
        _ => iso.to_string(),
    }
}

#[derive(Default)]
pub struct ComposerAction {
    pub send: bool,
    pub typing: bool,
    pub cancel_reply: bool,
}

/// Discord's rounded composer: plus button, hint text and the tool row.
pub fn composer(
    ui: &mut Ui,
    theme: &Theme,
    text: &mut String,
    channel: &str,
    reply: Option<&Message>,
) -> ComposerAction {
    let mut action = ComposerAction::default();
    let m = &theme.metrics;
    let padding = m.padding_chat;

    if let Some(reply) = reply {
        ui.horizontal(|ui| {
            ui.add_space(padding);
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.label(
                RichText::new(format!("Ответ {}", reply.author.display_name()))
                    .size(12.0)
                    .color(theme.palette.text_muted.0),
            );
            let preview: String = reply.content.chars().take(60).collect();
            ui.label(
                RichText::new(preview)
                    .size(12.0)
                    .color(theme.palette.text_faint.0),
            );
            if ui
                .add(
                    egui::Button::new(
                        RichText::new("Отменить").size(11.0).color(theme.palette.text_muted.0),
                    )
                    .fill(Color32::TRANSPARENT)
                    .stroke(Stroke::NONE),
                )
                .clicked()
            {
                action.cancel_reply = true;
            }
        });
        ui.add_space(2.0);
    }

    let (outer, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), 44.0),
        Sense::hover(),
    );
    let rect = Rect::from_min_max(
        Pos2::new(outer.min.x + padding, outer.min.y),
        Pos2::new((outer.max.x - padding).max(outer.min.x + padding + 80.0), outer.max.y),
    );
    ui.painter().rect_filled(
        rect,
        theme.radius(m.radius_modal),
        theme.palette.bg_composer.0,
    );

    // Plus button, 24 px disc with a dark glyph.
    let plus_center = Pos2::new(rect.min.x + 16.0 + 12.0, rect.center().y);
    let plus_rect = Rect::from_center_size(plus_center, Vec2::splat(28.0));
    let plus_resp = ui.interact(plus_rect, ui.id().with("composer-plus"), Sense::click());
    ui.painter().circle_filled(
        plus_rect.center(),
        12.0,
        if plus_resp.hovered() {
            theme.text_strong()
        } else {
            theme.palette.text_muted.alpha(0.85)
        },
    );
    icons::draw(
        ui.painter(),
        Rect::from_center_size(plus_rect.center(), Vec2::splat(16.0)),
        Icon::Plus,
        theme.palette.bg_composer.0,
    );

    // Right-hand tools: emoji, sticker, GIF, gift.
    let mut x = rect.max.x - 12.0;
    for icon in [Icon::Smile, Icon::Sticker, Icon::Gif, Icon::Gift] {
        x -= 24.0;
        let r = Rect::from_min_size(
            Pos2::new(x, rect.center().y - 12.0),
            Vec2::splat(24.0),
        );
        let resp = ui.interact(r, ui.id().with(icon as u8), Sense::click());
        icons::draw(
            ui.painter(),
            r,
            icon,
            if resp.hovered() {
                theme.text_strong()
            } else {
                theme.palette.text_muted.0
            },
        );
        x -= 6.0;
    }

    let edit_left = plus_rect.max.x + 8.0;
    let edit_rect = Rect::from_min_max(
        Pos2::new(edit_left, rect.min.y + 2.0),
        Pos2::new((x + 2.0).max(edit_left + 60.0), rect.max.y - 2.0),
    );
    let mut edit_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(edit_rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    let response = edit_ui.add(
        egui::TextEdit::singleline(text)
            .hint_text(
                RichText::new(format!("Написать в {channel}"))
                    .color(theme.palette.text_faint.alpha(0.9)),
            )
            .desired_width(f32::INFINITY)
            .frame(egui::Frame::NONE)
            .text_color(theme.text_strong())
            .font(FontId::proportional(m.font_body)),
    );
    if response.changed() {
        action.typing = true;
    }
    if response.has_focus()
        && ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift)
    {
        action.send = true;
    }

    // Character counter once the message gets long.
    let len = text.chars().count();
    if len > 1800 {
        let center = Pos2::new(rect.max.x - 14.0, rect.min.y + 2.0);
        let frac = (len as f32 / 2000.0).clamp(0.0, 1.0);
        ui.painter()
            .circle_filled(center, 10.0, theme.palette.bg_composer.0);
        ui.painter().circle_stroke(
            center,
            8.5,
            Stroke::new(2.0, theme.overlay(0.25)),
        );
        ui.painter().text(
            center,
            Align2::CENTER_CENTER,
            format!("{}", 2000 - len),
            FontId::proportional(9.0),
            if frac > 0.9 {
                theme.palette.danger.0
            } else {
                theme.palette.text_faint.0
            },
        );
    }

    action
}
