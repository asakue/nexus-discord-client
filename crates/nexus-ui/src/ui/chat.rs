//! The conversation: channel header, message rows with inline attachments,
//! clickable reactions, interactive hover toolbar, and multiline composer.

use crate::chat;
use crate::theme::Theme;
use crate::ui::{icons, images, Icon};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, OpenUrl, Pos2, Rect, RichText, Sense, Stroke, Ui,
    Vec2,
};
use nexus_core::models::{Channel, ChannelKind, Message, UploadFile, User};
use nexus_core::Id;
use std::collections::HashMap;

#[derive(Default)]
pub struct HeaderAction {
    pub toggle_members: bool,
    pub toggle_pins: bool,
    pub clear_search: bool,
}

/// Channel header: channel icon and name, optional topic, inline search box, and tools.
#[allow(clippy::too_many_arguments)]
pub fn channel_header(
    ui: &mut Ui,
    theme: &Theme,
    channel: &Channel,
    member_count: u32,
    show_members: bool,
    show_topic: bool,
    show_wordmark: bool,
    search_query: &mut String,
    focus_search_now: bool,
) -> HeaderAction {
    let mut action = HeaderAction::default();
    let m = &theme.metrics;
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), m.header_height),
        Sense::hover(),
    );
    ui.painter()
        .rect_filled(rect, CornerRadius::ZERO, theme.palette.bg_header.0);
    ui.painter().rect_filled(
        Rect::from_min_size(
            Pos2::new(rect.min.x, rect.max.y - 1.0),
            Vec2::new(rect.width(), 1.0),
        ),
        CornerRadius::ZERO,
        Color32::from_black_alpha(40),
    );

    let icon = match channel.kind() {
        ChannelKind::Voice | ChannelKind::Stage => Icon::Speaker,
        ChannelKind::Dm | ChannelKind::Group => Icon::Friends,
        _ => Icon::Hash,
    };
    icons::draw(
        ui.painter(),
        Rect::from_center_size(
            Pos2::new(rect.min.x + 24.0, rect.center().y),
            Vec2::splat(22.0),
        ),
        icon,
        theme.palette.text_faint.0,
    );

    let name_font = crate::ui::bold(m.font_heading);
    let name = channel.label();
    let name_galley =
        ui.painter()
            .layout_no_wrap(name.clone(), name_font.clone(), theme.text_strong());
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
    let name_end = (rect.min.x + 44.0 + name_galley.size().x).min(name_clip.max.x);

    if show_topic {
        if let Some(topic) = channel.topic.as_ref().filter(|t| !t.is_empty()) {
            let divider = Rect::from_min_size(
                Pos2::new(name_end + 12.0, rect.center().y - 12.0),
                Vec2::new(1.0, 24.0),
            );
            ui.painter()
                .rect_filled(divider, CornerRadius::ZERO, theme.overlay(0.1));
            let text_left = name_end + 24.0;
            let avail = (rect.max.x - 420.0 - text_left).max(0.0);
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
    }

    // Tools, laid out from the right edge inwards.
    let mut x = rect.max.x - 8.0;
    if show_wordmark {
        x -= 48.0;
        ui.painter().text(
            Pos2::new(x + 24.0, rect.center().y),
            Align2::CENTER_CENTER,
            "NEXUS",
            crate::ui::bold(10.0),
            theme.palette.accent.alpha(0.75),
        );
    }

    let mut tool = |ui: &mut Ui, icon: Icon, size: f32, hint: &str| -> egui::Response {
        x -= size;
        let r = Rect::from_min_size(
            Pos2::new(x, rect.center().y - size * 0.5),
            Vec2::splat(size),
        );
        let resp = ui.interact(
            r,
            ui.scope_id().with(icon as u8).with(size as i32),
            Sense::click(),
        );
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
        resp.on_hover_text(hint)
    };

    if tool(ui, Icon::Pin, 32.0, "Закреплённые сообщения").clicked() {
        action.toggle_pins = true;
    }

    if member_count > 0 {
        x -= 6.0;
        x -= 52.0;
        let r = Rect::from_min_size(Pos2::new(x, rect.center().y - 15.0), Vec2::new(52.0, 30.0));
        let resp = ui.interact(r, ui.scope_id().with("members"), Sense::click());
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
            Rect::from_center_size(Pos2::new(r.min.x + 12.0, r.center().y), Vec2::splat(18.0)),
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
        if resp.on_hover_text("Список участников").clicked() {
            action.toggle_members = true;
        }
    }

    // Real interactive search input.
    let width = 164.0f32.min((x - rect.min.x - 160.0).max(96.0));
    x -= width + 8.0;
    let search_rect =
        Rect::from_min_size(Pos2::new(x, rect.center().y - 14.0), Vec2::new(width, 28.0));
    ui.painter()
        .rect_filled(search_rect, theme.radius(4.0), theme.palette.bg_input.0);
    let mut search_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(search_rect.shrink2(Vec2::new(6.0, 2.0)))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    let edit_resp = search_ui.add(
        egui::TextEdit::singleline(search_query)
            .id(egui::Id::unique("channel-search-input"))
            .hint_text(RichText::new("Поиск").color(theme.palette.text_faint.0))
            .desired_width((width - 34.0).max(40.0))
            .frame(egui::Frame::NONE)
            .text_color(theme.text_strong())
            .font(FontId::proportional(13.0)),
    );
    if focus_search_now {
        edit_resp.request_focus();
    }
    if search_query.is_empty() {
        icons::draw(
            ui.painter(),
            Rect::from_center_size(
                Pos2::new(search_rect.max.x - 14.0, search_rect.center().y),
                Vec2::splat(14.0),
            ),
            Icon::Search,
            theme.palette.text_faint.alpha(0.8),
        );
    } else {
        let clear_rect = Rect::from_center_size(
            Pos2::new(search_rect.max.x - 13.0, search_rect.center().y),
            Vec2::splat(18.0),
        );
        let clear_resp = ui.interact(clear_rect, ui.scope_id().with("search-clr"), Sense::click());
        icons::draw(
            ui.painter(),
            clear_rect.shrink(4.0),
            Icon::Close,
            if clear_resp.hovered() {
                theme.text_strong()
            } else {
                theme.palette.text_muted.0
            },
        );
        if clear_resp.clicked() {
            action.clear_search = true;
        }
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

fn reactions(
    ui: &mut Ui,
    theme: &Theme,
    message: &Message,
    me: Option<&User>,
    toggled: &mut Option<(Id, String, bool)>,
) {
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
            let text = RichText::new(label).size(14.0).color(if mine {
                theme.text_strong()
            } else {
                theme.palette.text_muted.0
            });
            let button = egui::Button::new(text)
                .fill(bg)
                .stroke(Stroke::new(1.0, theme.palette.divider.alpha(0.5)))
                .corner_radius(theme.radius(8.0));
            if ui.add(button).clicked() {
                if let Some(emoji_name) = reaction.emoji.get("name").and_then(|v| v.as_str()) {
                    let api_emoji = match reaction.emoji.get("id").and_then(|v| v.as_str()) {
                        Some(id) => format!("{emoji_name}:{id}"),
                        None => emoji_name.to_string(),
                    };
                    *toggled = Some((message.id, api_emoji, mine));
                }
            }
        }
    });
}

fn attachments(ui: &mut Ui, theme: &Theme, message: &Message, preview_image: &mut Option<String>) {
    for attachment in &message.attachments {
        ui.add_space(4.0);
        let url = attachment.proxy_url.as_deref().unwrap_or(&attachment.url);
        if attachment.is_image() && nexus_core::rest::is_allowed_cdn_url(url) {
            if let Some((tex, nat_size)) = images::texture_with_size(ui.ctx(), url) {
                let max_w = ui.available_width().min(380.0);
                let max_h = 260.0;
                let scale = (max_w / nat_size.x.max(1.0))
                    .min(max_h / nat_size.y.max(1.0))
                    .min(1.0);
                let draw_size = nat_size * scale;
                let (rect, resp) = ui.allocate_exact_size(draw_size, Sense::click());
                ui.put(
                    rect,
                    egui::Image::new(&tex)
                        .corner_radius(CornerRadius::same(theme.metrics.radius_small as u8))
                        .fit_to_exact_size(draw_size),
                );
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ZoomIn);
                }
                if resp.clicked() {
                    *preview_image = Some(attachment.url.clone());
                }
                continue;
            }
        }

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
        let (rect, resp) = ui.allocate_exact_size(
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
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if resp.clicked() && attachment.url.starts_with("https://") {
            ui.ctx().open_url(OpenUrl::new_tab(&attachment.url));
        }
    }

    for embed in &message.embeds {
        ui.add_space(4.0);
        let accent = embed
            .color
            .map(|c| {
                Color32::from_rgb(
                    ((c >> 16) & 0xff) as u8,
                    ((c >> 8) & 0xff) as u8,
                    (c & 0xff) as u8,
                )
            })
            .unwrap_or(theme.palette.accent.0);

        let frame_resp = egui::Frame::NONE
            .fill(theme.palette.bg_sidebar.0)
            .corner_radius(theme.radius(4.0))
            .inner_margin(egui::Margin {
                left: 14,
                right: 10,
                top: 8,
                bottom: 8,
            })
            .stroke(Stroke::new(1.0, theme.overlay(0.06)))
            .show(ui, |ui| {
                ui.set_max_width(420.0);
                if let Some(title) = &embed.title {
                    let resp = ui.add(
                        egui::Label::new(RichText::new(title).size(14.0).strong().color(
                            if embed.url.is_some() {
                                theme.palette.link.0
                            } else {
                                theme.text_strong()
                            },
                        ))
                        .sense(if embed.url.is_some() {
                            Sense::click()
                        } else {
                            Sense::hover()
                        }),
                    );
                    if let Some(url) = &embed.url {
                        if resp.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if resp.clicked() && url.starts_with("https://") {
                            ui.ctx().open_url(OpenUrl::new_tab(url));
                        }
                    }
                }
                if let Some(desc) = &embed.description {
                    ui.label(
                        RichText::new(desc)
                            .size(13.0)
                            .color(theme.palette.text_muted.0),
                    );
                }
                for field in &embed.fields {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(&field.name)
                            .size(12.5)
                            .strong()
                            .color(theme.text_strong()),
                    );
                    ui.label(
                        RichText::new(&field.value)
                            .size(12.5)
                            .color(theme.palette.text_muted.0),
                    );
                }
                if let Some(footer_text) = embed
                    .footer
                    .as_ref()
                    .and_then(|f| f.get("text"))
                    .and_then(|v| v.as_str())
                {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(footer_text)
                            .size(11.0)
                            .color(theme.palette.text_faint.0),
                    );
                }
            })
            .response;
        let bar = Rect::from_min_size(
            frame_resp.rect.min,
            Vec2::new(4.0, frame_resp.rect.height()),
        );
        ui.painter().rect_filled(
            bar,
            CornerRadius {
                nw: 4,
                sw: 4,
                ne: 0,
                se: 0,
            },
            accent,
        );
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

const QUICK_REACTIONS: &[&str] = &["👍", "❤️", "😂", "🔥", "👀", "🎉", "✅", "😢"];

/// Hover toolbar: add reaction, reply, edit (own), delete (own), copy text.
#[allow(clippy::too_many_arguments)]
fn hover_toolbar(
    ui: &mut Ui,
    theme: &Theme,
    rect: Rect,
    message: &Message,
    is_own: bool,
    reaction_picker_for: &mut Option<Id>,
    action: &mut MessagesAction,
) {
    let btn_count = if is_own { 5 } else { 3 };
    let height = 32.0;
    let width = btn_count as f32 * 30.0 + 8.0;
    let bar = Rect::from_min_size(
        Pos2::new(rect.max.x - width - 8.0, rect.min.y - 4.0),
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

    let mut idx = 0usize;
    let mut btn = |icon: Icon, tip: &str, danger: bool| -> bool {
        let r = Rect::from_min_size(
            Pos2::new(bar.min.x + 4.0 + idx as f32 * 30.0, bar.min.y + 2.0),
            Vec2::splat(28.0),
        );
        idx += 1;
        let resp = ui.interact(
            r,
            ui.scope_id().with("htb").with(message.id.0).with(idx),
            Sense::click(),
        );
        if resp.hovered() {
            ui.painter()
                .rect_filled(r, theme.radius(4.0), theme.overlay(0.08));
        }
        let color = if danger && resp.hovered() {
            theme.palette.danger.0
        } else if resp.hovered() {
            theme.text_strong()
        } else {
            theme.palette.text_muted.0
        };
        icons::draw(ui.painter(), r.shrink(6.0), icon, color);
        resp.on_hover_text(tip).clicked()
    };

    if btn(Icon::AddReaction, "Добавить реакцию", false) {
        if *reaction_picker_for == Some(message.id) {
            *reaction_picker_for = None;
        } else {
            *reaction_picker_for = Some(message.id);
        }
    }
    if btn(Icon::Reply, "Ответить", false) {
        action.reply = Some(message.clone());
    }
    if is_own && btn(Icon::Thread, "Редактировать", false) {
        action.edit = Some(message.clone());
    }
    if is_own && btn(Icon::Close, "Удалить сообщение", true) {
        action.delete = Some(message.id);
    }
    if btn(Icon::More, "Копировать текст", false) {
        ui.ctx().copy_text(message.content.clone());
    }
}

#[derive(Default)]
pub struct MessagesAction {
    pub reply: Option<Message>,
    pub edit: Option<Message>,
    pub delete: Option<Id>,
    pub toggle_reaction: Option<(Id, String, bool)>,
    pub preview_image: Option<String>,
    pub load_more: bool,
}

#[allow(clippy::too_many_arguments)]
fn message_row(
    ui: &mut Ui,
    theme: &Theme,
    message: &Message,
    grouped: bool,
    me: Option<&User>,
    channel_names: &HashMap<Id, String>,
    action: &mut MessagesAction,
    reaction_picker_for: &mut Option<Id>,
    show_avatars: bool,
    show_timestamps: bool,
    show_toolbar: bool,
    show_reactions: bool,
    highlight_mentions: bool,
    clock_24h: bool,
) {
    let m = &theme.metrics;
    let full_width = ui.available_width();
    let start = ui.cursor().min;
    let gutter = 72.0;
    let is_own = me.map(|u| u.id == message.author.id).unwrap_or(false);
    let mentions_me = highlight_mentions
        && me
            .map(|u| {
                message.mentions.iter().any(|x| x.id == u.id)
                    || message.content.contains(&format!("<@{}>", u.id.0))
            })
            .unwrap_or(false);

    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        if !grouped && show_avatars {
            let (rect, _) =
                ui.allocate_exact_size(Vec2::new(gutter, m.avatar_message), Sense::hover());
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
        } else {
            let w = if show_avatars { gutter } else { 16.0 };
            let _ = ui.allocate_exact_size(Vec2::new(w, 1.0), Sense::hover());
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
                            RichText::new(chat::format_time_fmt(&message.timestamp, clock_24h))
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
                    let (rect, _) = ui.allocate_exact_size(Vec2::new(3.0, 16.0), Sense::hover());
                    ui.painter().rect_filled(
                        rect,
                        theme.radius(2.0),
                        theme.palette.text_faint.alpha(0.5),
                    );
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
                chat::render_content(
                    ui,
                    theme,
                    &message.content,
                    &message.mentions,
                    channel_names,
                );
            }
            attachments(ui, theme, message, &mut action.preview_image);
            if show_reactions {
                reactions(ui, theme, message, me, &mut action.toggle_reaction);
            }
            if message.edited_timestamp.is_some() {
                ui.label(
                    RichText::new("(изменено)")
                        .size(11.0)
                        .color(theme.palette.text_faint.alpha(0.8)),
                );
            }

            if *reaction_picker_for == Some(message.id) {
                ui.add_space(4.0);
                egui::Frame::NONE
                    .fill(theme.floating())
                    .stroke(Stroke::new(1.0, theme.palette.border.0))
                    .corner_radius(theme.radius(6.0))
                    .inner_margin(egui::Margin::symmetric(6, 4))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            for emoji in QUICK_REACTIONS {
                                if ui
                                    .add(
                                        egui::Button::new(RichText::new(*emoji).size(15.0))
                                            .fill(Color32::TRANSPARENT)
                                            .stroke(Stroke::NONE),
                                    )
                                    .clicked()
                                {
                                    action.toggle_reaction =
                                        Some((message.id, (*emoji).to_string(), false));
                                    *reaction_picker_for = None;
                                }
                            }
                        });
                    });
            }
        });
    });

    let rect = Rect::from_min_max(
        Pos2::new(start.x, start.y),
        Pos2::new(start.x + full_width, ui.cursor().min.y),
    );
    if mentions_me {
        ui.painter().rect_filled(
            rect,
            CornerRadius::ZERO,
            theme.palette.mention_bg.alpha(0.28),
        );
        ui.painter().rect_filled(
            Rect::from_min_size(rect.min, Vec2::new(2.5, rect.height())),
            CornerRadius::ZERO,
            theme.palette.warning.0,
        );
    }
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
            hover_toolbar(
                ui,
                theme,
                rect,
                message,
                is_own,
                reaction_picker_for,
                action,
            );
        }
    }
    ui.add_space(m.message_gap.max(2.0));
}

/// The scrolling message list with day dividers, grouping and typing state.
#[allow(clippy::too_many_arguments)]
pub fn messages(
    ui: &mut Ui,
    theme: &Theme,
    me: Option<&User>,
    messages: &[Message],
    channel_names: &HashMap<Id, String>,
    typing: &[(String, std::time::Instant)],
    reaction_picker_for: &mut Option<Id>,
    grow: bool,
    show_avatars: bool,
    show_timestamps: bool,
    show_toolbar: bool,
    show_reactions: bool,
    highlight_mentions: bool,
    clock_24h: bool,
    is_filtered: bool,
) -> MessagesAction {
    let mut action = MessagesAction::default();
    let padding = theme.metrics.padding_chat;

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .stick_to_bottom(grow && !is_filtered)
        .id_salt("nexus-messages")
        .show(ui, |ui| {
            ui.add_space(8.0);
            if !messages.is_empty() && !is_filtered {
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
                ui.horizontal(|ui| {
                    ui.add_space(padding);
                    ui.vertical(|ui| {
                        message_row(
                            ui,
                            theme,
                            message,
                            grouped,
                            me,
                            channel_names,
                            &mut action,
                            reaction_picker_for,
                            show_avatars,
                            show_timestamps,
                            show_toolbar,
                            show_reactions,
                            highlight_mentions,
                            clock_24h,
                        );
                    });
                });
                previous = Some(message);
            }

            if !typing.is_empty() && !is_filtered {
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
                    let (dots, _) = ui.allocate_exact_size(Vec2::new(16.0, 12.0), Sense::hover());
                    for i in 0..3 {
                        let phase = ((t * 3.0 - i as f32 * 0.22).sin() * 0.5 + 0.5).clamp(0.0, 1.0);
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
        "января",
        "февраля",
        "марта",
        "апреля",
        "мая",
        "июня",
        "июля",
        "августа",
        "сентября",
        "октября",
        "ноября",
        "декабря",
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
    pub cancel_edit: bool,
    pub attach_files: bool,
    pub remove_file: Option<usize>,
    pub toggle_emoji_picker: bool,
}

const COMPOSER_EMOJIS: &[&str] = &[
    "😀", "😂", "🥹", "😍", "🤔", "😎", "😭", "👍", "👎", "❤️", "🔥", "🎉", "👀", "✅", "❌", "🚀",
];

/// Multiline rounded composer: attachments, reply/edit banner, emoji picker, Enter to send.
#[allow(clippy::too_many_arguments)]
pub fn composer(
    ui: &mut Ui,
    theme: &Theme,
    text: &mut String,
    placeholder: &str,
    reply: Option<&Message>,
    editing: Option<&Message>,
    pending_files: &[UploadFile],
    emoji_picker_open: &mut bool,
) -> ComposerAction {
    let mut action = ComposerAction::default();
    let m = &theme.metrics;
    let padding = m.padding_chat;

    if let Some(editing) = editing {
        ui.horizontal(|ui| {
            ui.add_space(padding);
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.label(
                RichText::new("Редактирование сообщения")
                    .size(12.0)
                    .color(theme.palette.accent.0),
            );
            let preview: String = editing.content.chars().take(50).collect();
            ui.label(
                RichText::new(preview)
                    .size(12.0)
                    .color(theme.palette.text_faint.0),
            );
            if ui
                .add(
                    egui::Button::new(
                        RichText::new("Отменить")
                            .size(11.0)
                            .color(theme.palette.text_muted.0),
                    )
                    .fill(Color32::TRANSPARENT)
                    .stroke(Stroke::NONE),
                )
                .clicked()
            {
                action.cancel_edit = true;
            }
        });
        ui.add_space(2.0);
    } else if let Some(reply) = reply {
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
                        RichText::new("Отменить")
                            .size(11.0)
                            .color(theme.palette.text_muted.0),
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

    if !pending_files.is_empty() {
        ui.horizontal_wrapped(|ui| {
            ui.add_space(padding);
            ui.spacing_mut().item_spacing.x = 6.0;
            for (idx, file) in pending_files.iter().enumerate() {
                egui::Frame::NONE
                    .fill(theme.palette.bg_elevated.0)
                    .stroke(Stroke::new(1.0, theme.palette.border.0))
                    .corner_radius(theme.radius(6.0))
                    .inner_margin(egui::Margin::symmetric(8, 3))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "{} ({})",
                                    file.filename,
                                    human_size(file.bytes.len() as u64)
                                ))
                                .size(11.5)
                                .color(theme.palette.text.0),
                            );
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("×").size(13.0).color(theme.palette.danger.0),
                                    )
                                    .fill(Color32::TRANSPARENT)
                                    .stroke(Stroke::NONE),
                                )
                                .clicked()
                            {
                                action.remove_file = Some(idx);
                            }
                        });
                    });
            }
        });
        ui.add_space(4.0);
    }

    let lines = text.lines().count().clamp(1, 5);
    let box_h = 44.0 + (lines - 1) as f32 * 18.0;

    let (outer, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), box_h), Sense::hover());
    let rect = Rect::from_min_max(
        Pos2::new(outer.min.x + padding, outer.min.y),
        Pos2::new(
            (outer.max.x - padding).max(outer.min.x + padding + 80.0),
            outer.max.y,
        ),
    );
    ui.painter().rect_filled(
        rect,
        theme.radius(m.radius_modal),
        theme.palette.bg_composer.0,
    );

    // Plus button (attach files).
    let plus_center = Pos2::new(rect.min.x + 16.0 + 12.0, rect.center().y);
    let plus_rect = Rect::from_center_size(plus_center, Vec2::splat(28.0));
    let plus_resp = ui.interact(
        plus_rect,
        ui.scope_id().with("composer-plus"),
        Sense::click(),
    );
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
    if plus_resp.on_hover_text("Прикрепить файл").clicked() {
        action.attach_files = true;
    }

    // Right-hand tools: emoji picker + visual buttons.
    let mut x = rect.max.x - 12.0;
    for icon in [Icon::Smile, Icon::Sticker, Icon::Gif, Icon::Gift] {
        x -= 24.0;
        let r = Rect::from_min_size(Pos2::new(x, rect.center().y - 12.0), Vec2::splat(24.0));
        let resp = ui.interact(r, ui.scope_id().with(icon as u8), Sense::click());
        let active = icon == Icon::Smile && *emoji_picker_open;
        icons::draw(
            ui.painter(),
            r,
            icon,
            if resp.hovered() || active {
                theme.text_strong()
            } else {
                theme.palette.text_muted.0
            },
        );
        if icon == Icon::Smile && resp.on_hover_text("Эмодзи").clicked() {
            *emoji_picker_open = !*emoji_picker_open;
            action.toggle_emoji_picker = true;
        }
        x -= 6.0;
    }

    if *emoji_picker_open {
        let picker_w = 236.0;
        let picker_rect = Rect::from_min_size(
            Pos2::new((rect.max.x - picker_w).max(rect.min.x), rect.min.y - 76.0),
            Vec2::new(picker_w, 70.0),
        );
        egui::Area::new(egui::Id::unique("composer-emoji-popup"))
            .fixed_pos(picker_rect.min)
            .order(egui::Order::Foreground)
            .show(ui.ctx(), |ui| {
                egui::Frame::NONE
                    .fill(theme.floating())
                    .stroke(Stroke::new(1.0, theme.palette.border.0))
                    .corner_radius(theme.radius(8.0))
                    .inner_margin(egui::Margin::same(8))
                    .show(ui, |ui| {
                        ui.set_max_width(picker_w - 16.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::splat(4.0);
                            for emoji in COMPOSER_EMOJIS {
                                if ui
                                    .add(
                                        egui::Button::new(RichText::new(*emoji).size(16.0))
                                            .fill(Color32::TRANSPARENT)
                                            .stroke(Stroke::NONE),
                                    )
                                    .clicked()
                                {
                                    text.push_str(emoji);
                                    *emoji_picker_open = false;
                                }
                            }
                        });
                    });
            });
    }

    // Intercept unmodified Enter before TextEdit::multiline inserts a newline.
    let edit_id = egui::Id::unique("nexus-composer-input");
    let has_focus = ui.ctx().memory(|m| m.has_focus(edit_id));
    let send_enter =
        has_focus && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));

    let edit_left = plus_rect.max.x + 8.0;
    let edit_rect = Rect::from_min_max(
        Pos2::new(edit_left, rect.min.y + 8.0),
        Pos2::new((x + 2.0).max(edit_left + 60.0), rect.max.y - 6.0),
    );
    let mut edit_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(edit_rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    let response = edit_ui.add(
        egui::TextEdit::multiline(text)
            .id(edit_id)
            .desired_rows(lines)
            .hint_text(RichText::new(placeholder).color(theme.palette.text_faint.alpha(0.9)))
            .desired_width(f32::INFINITY)
            .frame(egui::Frame::NONE)
            .text_color(theme.text_strong())
            .font(FontId::proportional(m.font_body)),
    );
    if response.changed() {
        action.typing = true;
    }
    if send_enter {
        action.send = true;
    }

    // Character counter once the message gets long.
    let len = text.chars().count();
    if len > 1800 {
        let center = Pos2::new(rect.max.x - 14.0, rect.min.y + 2.0);
        let frac = (len as f32 / 2000.0).clamp(0.0, 1.0);
        ui.painter()
            .circle_filled(center, 10.0, theme.palette.bg_composer.0);
        ui.painter()
            .circle_stroke(center, 8.5, Stroke::new(2.0, theme.overlay(0.25)));
        ui.painter().text(
            center,
            Align2::CENTER_CENTER,
            format!("{}", 2000i32 - len as i32),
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
