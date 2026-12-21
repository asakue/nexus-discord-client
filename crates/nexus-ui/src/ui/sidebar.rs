//! Channel sidebar: guild header, collapsible categories, text and voice
//! channels, the direct-message list and the pinned user panel.

use crate::chat;
use crate::theme::Theme;
use crate::ui::{icons, Icon, Status};
use eframe::egui::{
    self, Align2, CornerRadius, FontId, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2,
};
use nexus_core::models::{Channel, ChannelKind, Guild, User};
use nexus_core::Id;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

pub type VoiceUsersMap = HashMap<Id, Vec<(String, Option<String>, Status)>>;

#[derive(Default)]
pub struct SidebarAction {
    pub select_channel: Option<Id>,
    pub toggle_category: Option<Id>,
    pub join_voice: Option<Id>,
    pub leave_voice: bool,
    pub open_guild_menu: bool,
    pub create_channel: bool,
    pub friends: bool,
    pub select_dm: Option<Id>,
    pub new_dm: bool,
}

fn guild_header(ui: &mut Ui, theme: &Theme, title: &str) -> egui::Response {
    let m = &theme.metrics;
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), m.header_height),
        Sense::click(),
    );
    let painter = ui.painter();
    if response.hovered() {
        painter.rect_filled(rect, CornerRadius::ZERO, theme.overlay(0.04));
    }
    painter
        .with_clip_rect(Rect::from_min_max(
            Pos2::new(rect.min.x + 16.0, rect.min.y),
            Pos2::new(rect.max.x - 34.0, rect.max.y),
        ))
        .text(
            Pos2::new(rect.min.x + 16.0, rect.center().y),
            Align2::LEFT_CENTER,
            title,
            crate::ui::bold(m.font_heading),
            theme.text_strong(),
        );
    icons::draw(
        painter,
        Rect::from_center_size(
            Pos2::new(rect.max.x - 20.0, rect.center().y),
            Vec2::splat(16.0),
        ),
        Icon::ChevronDown,
        theme.palette.text_muted.0,
    );
    response
}

fn channel_label<'a>(channel: &'a Channel, buf: &'a mut String) -> &'a str {
    if let Some(n) = channel.name.as_deref() {
        return n;
    }
    if channel.recipients.is_empty() {
        return "direct message";
    }
    buf.clear();
    for (i, u) in channel.recipients.iter().enumerate() {
        if i > 0 {
            buf.push_str(", ");
        }
        buf.push_str(u.display_name());
    }
    buf.as_str()
}

fn user_avatar_url<'a>(user: &User, buf: &'a mut String) -> Option<&'a str> {
    let hash = user.avatar.as_deref()?;
    let ext = if hash.starts_with("a_") { "gif" } else { "png" };
    buf.clear();
    let _ = write!(
        buf,
        "https://cdn.discordapp.com/avatars/{}/{}.{ext}?size=96",
        user.id, hash
    );
    Some(buf.as_str())
}

fn category_header(
    ui: &mut Ui,
    theme: &Theme,
    name: &str,
    open: bool,
    upper_buf: &mut String,
) -> (egui::Response, bool) {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 24.0), Sense::click());
    let painter = ui.painter();
    let color = if response.hovered() {
        theme.text_strong()
    } else {
        theme.palette.text_faint.0
    };
    icons::draw(
        painter,
        Rect::from_center_size(
            Pos2::new(rect.min.x + 13.0, rect.center().y),
            Vec2::splat(12.0),
        ),
        if open {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        },
        color,
    );
    upper_buf.clear();
    for ch in name.chars() {
        upper_buf.extend(ch.to_uppercase());
    }
    painter.text(
        Pos2::new(rect.min.x + 24.0, rect.center().y),
        Align2::LEFT_CENTER,
        upper_buf.as_str(),
        crate::ui::bold(12.0),
        color,
    );
    let clicked = response.clicked();
    (response, clicked)
}

struct RowStyle {
    icon: Icon,
    selected: bool,
    connected: bool,
    unread: bool,
    indent: f32,
}

fn channel_row(ui: &mut Ui, theme: &Theme, name: &str, style: RowStyle) -> (egui::Response, bool) {
    let m = &theme.metrics;
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), m.channel_row),
        Sense::click(),
    );
    let row = Rect::from_min_max(
        Pos2::new(rect.min.x + 8.0, rect.min.y + 1.0),
        Pos2::new(rect.max.x - 8.0, rect.max.y - 1.0),
    );
    let painter = ui.painter();
    if style.selected {
        painter.rect_filled(row, theme.radius(4.0), theme.palette.active.0);
    } else if response.hovered() {
        painter.rect_filled(row, theme.radius(4.0), theme.overlay(0.05));
    }

    let bright = style.selected || style.connected || style.unread;
    if style.unread && !style.selected {
        let pill = Rect::from_min_size(
            Pos2::new(rect.min.x, row.center().y - 4.0),
            Vec2::new(4.0, 8.0),
        );
        painter.rect_filled(
            pill,
            CornerRadius {
                nw: 0,
                sw: 0,
                ne: 3,
                se: 3,
            },
            theme.text_strong(),
        );
    }
    let color = if bright {
        theme.text_strong()
    } else {
        theme.palette.text_faint.0
    };

    let icon_center = Pos2::new(row.min.x + 8.0 + 10.0 + style.indent, row.center().y);
    icons::draw(
        painter,
        Rect::from_center_size(icon_center, Vec2::splat(20.0)),
        style.icon,
        color,
    );

    painter.with_clip_rect(row).text(
        Pos2::new(row.min.x + 36.0 + style.indent, row.center().y),
        Align2::LEFT_CENTER,
        name,
        FontId::proportional(m.font_channel),
        color,
    );

    if style.connected {
        let dot = Pos2::new(row.max.x - 12.0, row.center().y);
        painter.circle_filled(dot, 3.5, theme.palette.status_online.0);
    }
    let clicked = response.clicked();
    (response, clicked)
}

#[allow(clippy::too_many_arguments)]
fn dm_row(
    ui: &mut Ui,
    theme: &Theme,
    channel: &Channel,
    selected: bool,
    me: Option<&User>,
    presences: &HashMap<Id, Status>,
    unread: bool,
    label_buf: &mut String,
    sub_buf: &mut String,
    url_buf: &mut String,
) -> (egui::Response, bool) {
    let m = &theme.metrics;
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 42.0), Sense::click());
    let row = Rect::from_min_max(
        Pos2::new(rect.min.x + 8.0, rect.min.y + 1.0),
        Pos2::new(rect.max.x - 8.0, rect.max.y - 1.0),
    );
    if selected {
        ui.painter()
            .rect_filled(row, theme.radius(4.0), theme.palette.active.0);
    } else if response.hovered() {
        ui.painter()
            .rect_filled(row, theme.radius(4.0), theme.overlay(0.05));
    }
    if unread && !selected {
        let pill = Rect::from_min_size(
            Pos2::new(rect.min.x, row.center().y - 4.0),
            Vec2::new(4.0, 8.0),
        );
        ui.painter().rect_filled(
            pill,
            CornerRadius {
                nw: 0,
                sw: 0,
                ne: 3,
                se: 3,
            },
            theme.text_strong(),
        );
    }
    let name = channel_label(channel, label_buf);
    let other = channel
        .recipients
        .iter()
        .find(|u| me.map(|m| m.id) != Some(u.id))
        .or_else(|| channel.recipients.first());
    let color = other
        .map(|u| chat::user_color(theme, u))
        .unwrap_or_else(|| crate::ui::name_color(name));

    let avatar_center = Pos2::new(row.min.x + 16.0, row.center().y);
    let avatar_url = other.and_then(|u| user_avatar_url(u, url_buf));
    crate::ui::face(
        ui,
        Rect::from_center_size(avatar_center, Vec2::splat(32.0)),
        name,
        color,
        avatar_url,
    );
    let status = other
        .and_then(|u| presences.get(&u.id).copied())
        .unwrap_or(Status::Offline);
    let painter = ui.painter();
    // Presence badge cut out of the avatar, like Discord's.
    let dot = Pos2::new(avatar_center.x + 11.0, avatar_center.y + 11.0);
    painter.circle_filled(dot, 7.0, theme.palette.bg_sidebar.0);
    painter.circle_filled(dot, 5.0, status.color(theme));

    painter.with_clip_rect(row).text(
        Pos2::new(row.min.x + 42.0, row.center().y),
        Align2::LEFT_CENTER,
        name,
        FontId::proportional(m.font_channel - 1.0),
        if selected || response.hovered() || unread {
            theme.text_strong()
        } else {
            theme.palette.text_muted.0
        },
    );
    if channel.recipients.len() > 1 {
        sub_buf.clear();
        for (i, u) in channel.recipients.iter().enumerate() {
            if i > 0 {
                sub_buf.push_str(", ");
            }
            sub_buf.push_str(u.display_name());
        }
        painter.with_clip_rect(row).text(
            Pos2::new(row.min.x + 42.0, row.center().y + 11.0),
            Align2::LEFT_CENTER,
            sub_buf.as_str(),
            FontId::proportional(11.0),
            theme.palette.text_faint.0,
        );
    }
    let clicked = response.clicked();
    (response, clicked)
}

/// A flat navigation row used for "Friends".
fn nav_row(ui: &mut Ui, theme: &Theme, label: &str, icon: Icon, selected: bool) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 32.0), Sense::click());
    let row = Rect::from_min_max(
        Pos2::new(rect.min.x + 8.0, rect.min.y + 1.0),
        Pos2::new(rect.max.x - 8.0, rect.max.y - 1.0),
    );
    let painter = ui.painter();
    if selected {
        painter.rect_filled(row, theme.radius(4.0), theme.palette.active.0);
    } else if response.hovered() {
        painter.rect_filled(row, theme.radius(4.0), theme.overlay(0.05));
    }
    let color = if selected || response.hovered() {
        theme.text_strong()
    } else {
        theme.palette.text_muted.0
    };
    icons::draw(
        painter,
        Rect::from_center_size(
            Pos2::new(row.min.x + 18.0, row.center().y),
            Vec2::splat(20.0),
        ),
        icon,
        color,
    );
    painter.text(
        Pos2::new(row.min.x + 36.0, row.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(15.0),
        color,
    );
    response.clicked()
}

/// Draw the sidebar for the current tab.
#[allow(clippy::too_many_arguments)]
pub fn sidebar(
    ui: &mut Ui,
    theme: &Theme,
    guild: Option<&Guild>,
    channels: &[Channel],
    dms: &[Channel],
    selected: Option<Id>,
    collapsed: &HashSet<Id>,
    unread: &HashSet<Id>,
    me: Option<&User>,
    presences: &HashMap<Id, Status>,
    voice_channel: Option<Id>,
    voice_users: &VoiceUsersMap,
) -> SidebarAction {
    let mut action = SidebarAction::default();
    let full = ui.available_rect_before_wrap();
    ui.painter()
        .rect_filled(full, CornerRadius::ZERO, theme.palette.bg_sidebar.0);

    ui.vertical(|ui| {
        ui.set_width(ui.available_width());
        let title = guild.map(|g| g.name.as_str()).unwrap_or("Личные сообщения");
        if guild_header(ui, theme, title).clicked() {
            action.open_guild_menu = true;
        }

        let mut label_buf = String::new();
        let mut sub_buf = String::new();
        let mut url_buf = String::new();
        let mut upper_buf = String::new();

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .id_salt("nexus-channels-scroll")
            .show(ui, |ui| {
                if guild.is_none() {
                    ui.add_space(8.0);
                    if nav_row(ui, theme, "Друзья", Icon::Friends, selected.is_none()) {
                        action.friends = true;
                    }

                    ui.add_space(12.0);
                    let (label_rect, _) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 20.0), Sense::hover());
                    ui.painter().text(
                        Pos2::new(label_rect.min.x + 16.0, label_rect.center().y),
                        Align2::LEFT_CENTER,
                        "ЛИЧНЫЕ СООБЩЕНИЯ",
                        crate::ui::bold(11.0),
                        theme.palette.text_faint.0,
                    );
                    let plus_rect = Rect::from_center_size(
                        Pos2::new(label_rect.max.x - 22.0, label_rect.center().y),
                        Vec2::splat(20.0),
                    );
                    let plus = ui.interact(plus_rect, egui::Id::unique("dm-plus"), Sense::click());
                    icons::draw(
                        ui.painter(),
                        plus_rect.shrink(4.0),
                        Icon::Plus,
                        if plus.hovered() {
                            theme.text_strong()
                        } else {
                            theme.palette.text_faint.0
                        },
                    );
                    if plus.clicked() {
                        action.new_dm = true;
                    }
                    ui.add_space(2.0);

                    for channel in dms {
                        let (response, clicked) = dm_row(
                            ui,
                            theme,
                            channel,
                            selected == Some(channel.id),
                            me,
                            presences,
                            unread.contains(&channel.id),
                            &mut label_buf,
                            &mut sub_buf,
                            &mut url_buf,
                        );
                        if response.hovered() {
                            if let Some(name) = channel.name.as_deref() {
                                response.on_hover_text(name);
                            }
                        }
                        if clicked {
                            action.select_dm = Some(channel.id);
                        }
                    }
                    if dms.is_empty() {
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.add_space(16.0);
                            ui.label(
                                RichText::new("Пока нет личных сообщений")
                                    .size(13.0)
                                    .color(theme.palette.text_faint.0),
                            );
                        });
                    }
                } else {
                    ui.add_space(8.0);
                    for channel in channels {
                        match channel.kind() {
                            ChannelKind::Category => {
                                ui.add_space(12.0);
                                let open = !collapsed.contains(&channel.id);
                                let label = channel_label(channel, &mut label_buf);
                                let (resp, clicked) =
                                    category_header(ui, theme, label, open, &mut upper_buf);
                                if clicked {
                                    action.toggle_category = Some(channel.id);
                                }
                                if resp.hovered() {
                                    resp.on_hover_text(if open {
                                        "Свернуть"
                                    } else {
                                        "Развернуть"
                                    });
                                }
                            }
                            ChannelKind::News | ChannelKind::Text | ChannelKind::Forum => {
                                if channel
                                    .parent_id
                                    .map(|id| collapsed.contains(&id))
                                    .unwrap_or(false)
                                {
                                    continue;
                                }
                                let is_unread = unread.contains(&channel.id);
                                let label = channel_label(channel, &mut label_buf);
                                let (resp, clicked) = channel_row(
                                    ui,
                                    theme,
                                    label,
                                    RowStyle {
                                        icon: if matches!(channel.kind(), ChannelKind::News) {
                                            Icon::Megaphone
                                        } else {
                                            Icon::Hash
                                        },
                                        selected: selected == Some(channel.id),
                                        connected: false,
                                        unread: is_unread,
                                        indent: 0.0,
                                    },
                                );
                                if clicked {
                                    action.select_channel = Some(channel.id);
                                }
                                if resp.hovered() {
                                    resp.on_hover_text(label);
                                }
                                // Active threads belonging to this text channel.
                                for thread in channels.iter().filter(|t| {
                                    matches!(t.kind(), ChannelKind::Thread)
                                        && t.parent_id == Some(channel.id)
                                }) {
                                    let t_label = channel_label(thread, &mut label_buf);
                                    let (t_resp, t_clicked) = channel_row(
                                        ui,
                                        theme,
                                        t_label,
                                        RowStyle {
                                            icon: Icon::Thread,
                                            selected: selected == Some(thread.id),
                                            connected: false,
                                            unread: unread.contains(&thread.id),
                                            indent: 14.0,
                                        },
                                    );
                                    if t_clicked {
                                        action.select_channel = Some(thread.id);
                                    }
                                    if t_resp.hovered() {
                                        t_resp.on_hover_text(t_label);
                                    }
                                }
                            }
                            ChannelKind::Voice | ChannelKind::Stage => {
                                if channel
                                    .parent_id
                                    .map(|id| collapsed.contains(&id))
                                    .unwrap_or(false)
                                {
                                    continue;
                                }
                                let connected = voice_channel == Some(channel.id);
                                let label = channel_label(channel, &mut label_buf);
                                let (resp, clicked) = channel_row(
                                    ui,
                                    theme,
                                    label,
                                    RowStyle {
                                        icon: if matches!(channel.kind(), ChannelKind::Stage) {
                                            Icon::Stage
                                        } else {
                                            Icon::Speaker
                                        },
                                        selected: false,
                                        connected,
                                        unread: false,
                                        indent: 0.0,
                                    },
                                );
                                if clicked {
                                    action.join_voice = Some(channel.id);
                                }
                                if resp.hovered() {
                                    resp.on_hover_text(if connected {
                                        "Подключено"
                                    } else {
                                        "Войти в канал"
                                    });
                                }

                                let participants = voice_users
                                    .get(&channel.id)
                                    .map(|v| v.as_slice())
                                    .unwrap_or(&[]);
                                if connected || !participants.is_empty() {
                                    for (name, avatar_url, status) in participants {
                                        let (rect, _) = ui.allocate_exact_size(
                                            Vec2::new(ui.available_width(), 28.0),
                                            Sense::hover(),
                                        );
                                        let avatar_center =
                                            Pos2::new(rect.min.x + 40.0, rect.center().y);
                                        crate::ui::face(
                                            ui,
                                            Rect::from_center_size(
                                                avatar_center,
                                                Vec2::splat(20.0),
                                            ),
                                            name,
                                            crate::ui::name_color(name),
                                            avatar_url.as_deref(),
                                        );
                                        let painter = ui.painter();
                                        painter.circle_filled(
                                            Pos2::new(avatar_center.x + 7.5, avatar_center.y + 7.5),
                                            4.0,
                                            status.color(theme),
                                        );
                                        painter.with_clip_rect(rect).text(
                                            Pos2::new(rect.min.x + 58.0, rect.center().y),
                                            Align2::LEFT_CENTER,
                                            name,
                                            FontId::proportional(14.0),
                                            theme.palette.text_muted.0,
                                        );
                                    }
                                }
                            }
                            _ => {}
                        }
                    }

                    ui.add_space(10.0);
                    let (rect, response) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 32.0), Sense::click());
                    let row = Rect::from_min_max(
                        Pos2::new(rect.min.x + 8.0, rect.min.y + 1.0),
                        Pos2::new(rect.max.x - 8.0, rect.max.y - 1.0),
                    );
                    if response.hovered() {
                        ui.painter()
                            .rect_filled(row, theme.radius(4.0), theme.overlay(0.05));
                    }
                    let color = if response.hovered() {
                        theme.text_strong()
                    } else {
                        theme.palette.text_faint.0
                    };
                    icons::draw(
                        ui.painter(),
                        Rect::from_center_size(
                            Pos2::new(row.min.x + 18.0, row.center().y),
                            Vec2::splat(20.0),
                        ),
                        Icon::Plus,
                        color,
                    );
                    ui.painter().text(
                        Pos2::new(row.min.x + 36.0, row.center().y),
                        Align2::LEFT_CENTER,
                        "Создать канал",
                        FontId::proportional(15.0),
                        color,
                    );
                    if response.clicked() {
                        action.create_channel = true;
                    }
                }
                ui.add_space(8.0);
            });
    });

    let _ = Stroke::NONE;
    action
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidebar_renders_guild_and_dms_headless() {
        let ctx = egui::Context::default();
        crate::ui::install_fonts(&ctx);
        let theme = crate::theme::builtin_themes().into_iter().next().unwrap();
        let guild = Guild {
            id: Id(1),
            name: "Nexus".into(),
            ..Default::default()
        };
        let channels = vec![
            Channel {
                id: Id(10),
                kind_code: 4,
                name: Some("Текстовые".into()),
                ..Default::default()
            },
            Channel {
                id: Id(11),
                kind_code: 0,
                name: Some("general".into()),
                parent_id: Some(Id(10)),
                ..Default::default()
            },
            Channel {
                id: Id(12),
                kind_code: 2,
                name: Some("voice".into()),
                parent_id: Some(Id(10)),
                ..Default::default()
            },
        ];
        let dms = vec![Channel {
            id: Id(20),
            kind_code: 1,
            recipients: vec![User {
                id: Id(50),
                username: "alice".into(),
                ..Default::default()
            }],
            ..Default::default()
        }];
        let collapsed = HashSet::new();
        let mut unread = HashSet::new();
        unread.insert(Id(11));
        let presences = HashMap::new();
        let mut voice_users: VoiceUsersMap = HashMap::new();
        voice_users.insert(Id(12), vec![("Alice".into(), None, Status::Online)]);

        let raw_input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(240.0, 480.0))),
            ..Default::default()
        };

        let mut out_guild = ctx.run_ui(raw_input.clone(), |ui| {
            sidebar(
                ui,
                &theme,
                Some(&guild),
                &channels,
                &dms,
                Some(Id(11)),
                &collapsed,
                &unread,
                None,
                &presences,
                Some(Id(12)),
                &voice_users,
            );
        });
        out_guild.textures_delta.clear();
        assert!(!out_guild.shapes.is_empty());

        let mut out_dm = ctx.run_ui(raw_input, |ui| {
            sidebar(
                ui,
                &theme,
                None,
                &[],
                &dms,
                Some(Id(20)),
                &collapsed,
                &unread,
                None,
                &presences,
                None,
                &voice_users,
            );
        });
        out_dm.textures_delta.clear();
        assert!(!out_dm.shapes.is_empty());
    }
}
