//! Discord-style Friends view shown on the Home tab when no DM is selected.

use crate::chat;
use crate::theme::Theme;
use crate::ui::{icons, Icon, Status};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2,
};
use nexus_core::models::{Relationship, RelationshipKind};
use nexus_core::Id;
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FriendsTab {
    #[default]
    Online,
    All,
    Pending,
    Blocked,
    Add,
}

impl FriendsTab {
    pub const ALL: [FriendsTab; 5] = [
        FriendsTab::Online,
        FriendsTab::All,
        FriendsTab::Pending,
        FriendsTab::Blocked,
        FriendsTab::Add,
    ];

    fn label(self) -> &'static str {
        match self {
            FriendsTab::Online => "В сети",
            FriendsTab::All => "Все",
            FriendsTab::Pending => "Ожидание",
            FriendsTab::Blocked => "Заблокированные",
            FriendsTab::Add => "Добавить в друзья",
        }
    }
}

#[derive(Default)]
pub struct FriendsAction {
    pub open_dm: Option<Id>,
    pub accept_friend: Option<Id>,
    pub remove_friend: Option<Id>,
    pub send_request: Option<String>,
}

#[allow(clippy::too_many_arguments)]
pub fn friends_view(
    ui: &mut Ui,
    theme: &Theme,
    relationships: &[Relationship],
    presences: &HashMap<Id, Status>,
    tab: &mut FriendsTab,
    filter: &mut String,
    add_username: &mut String,
) -> FriendsAction {
    let mut action = FriendsAction::default();
    let full = ui.available_rect_before_wrap();
    ui.painter()
        .rect_filled(full, CornerRadius::ZERO, theme.palette.bg_chat.0);

    let m = &theme.metrics;
    let header_h = m.header_height.min(full.height() * 0.3);
    let header_rect = Rect::from_min_size(full.min, Vec2::new(full.width(), header_h));
    let body_rect = Rect::from_min_max(Pos2::new(full.min.x, full.min.y + header_h), full.max);

    // Header bar with tab pills.
    ui.painter()
        .rect_filled(header_rect, CornerRadius::ZERO, theme.palette.bg_header.0);
    ui.painter().rect_filled(
        Rect::from_min_size(
            Pos2::new(header_rect.min.x, header_rect.max.y - 1.0),
            Vec2::new(header_rect.width(), 1.0),
        ),
        CornerRadius::ZERO,
        Color32::from_black_alpha(40),
    );

    let mut header_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(header_rect.shrink2(Vec2::new(16.0, 0.0)))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    header_ui.spacing_mut().item_spacing.x = 8.0;
    let (icon_r, _) = header_ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
    icons::draw(
        header_ui.painter(),
        icon_r,
        Icon::Friends,
        theme.palette.text_muted.0,
    );
    header_ui.label(
        RichText::new("Друзья")
            .font(crate::ui::bold(m.font_heading))
            .color(theme.text_strong()),
    );
    header_ui.add_space(6.0);

    for t in FriendsTab::ALL {
        let selected = *tab == t;
        let is_add = t == FriendsTab::Add;
        let fill = if is_add {
            if selected {
                theme.palette.success.alpha(0.25)
            } else {
                theme.palette.success.0
            }
        } else if selected {
            theme.palette.active.0
        } else {
            Color32::TRANSPARENT
        };
        let fg = if is_add {
            if selected {
                theme.palette.success.0
            } else {
                Color32::WHITE
            }
        } else if selected {
            theme.text_strong()
        } else {
            theme.palette.text_muted.0
        };
        if header_ui
            .add(
                egui::Button::new(RichText::new(t.label()).size(13.0).color(fg))
                    .fill(fill)
                    .stroke(Stroke::NONE)
                    .corner_radius(theme.radius(4.0)),
            )
            .clicked()
        {
            *tab = t;
        }
    }

    let mut body_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(body_rect.shrink2(Vec2::new(24.0, 16.0)))
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    body_ui.set_clip_rect(body_rect);

    if *tab == FriendsTab::Add {
        body_ui.label(
            RichText::new("ДОБАВИТЬ В ДРУЗЬЯ")
                .font(crate::ui::bold(15.0))
                .color(theme.text_strong()),
        );
        body_ui.add_space(4.0);
        body_ui.label(
            RichText::new("Введите имя пользователя Discord (например: alice или alice#1234).")
                .size(13.0)
                .color(theme.palette.text_muted.0),
        );
        body_ui.add_space(12.0);
        egui::Frame::NONE
            .fill(theme.palette.bg_input.0)
            .stroke(Stroke::new(1.0, theme.palette.border.0))
            .corner_radius(theme.radius(8.0))
            .inner_margin(egui::Margin::symmetric(12, 8))
            .show(&mut body_ui, |ui| {
                ui.horizontal(|ui| {
                    let resp = ui.add(
                        egui::TextEdit::singleline(add_username)
                            .id(egui::Id::unique("friends-add-input"))
                            .hint_text("Имя пользователя")
                            .frame(egui::Frame::NONE)
                            .desired_width((ui.available_width() - 190.0).max(120.0)),
                    );
                    let can_send = !add_username.trim().is_empty();
                    let enter = can_send
                        && resp.lost_focus()
                        && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let clicked = ui
                        .add_enabled(
                            can_send,
                            egui::Button::new(
                                RichText::new("Отправить запрос")
                                    .size(13.0)
                                    .color(theme.palette.on_accent.0),
                            )
                            .fill(theme.palette.accent.0)
                            .corner_radius(theme.radius(4.0)),
                        )
                        .clicked();
                    if can_send && (clicked || enter) {
                        action.send_request = Some(add_username.trim().to_string());
                        add_username.clear();
                    }
                });
            });
        return action;
    }

    // Search bar for list tabs.
    body_ui.add(
        egui::TextEdit::singleline(filter)
            .id(egui::Id::unique("friends-search-input"))
            .hint_text("Поиск")
            .desired_width(body_ui.available_width().min(480.0)),
    );
    body_ui.add_space(12.0);

    let q = filter.trim().to_lowercase();
    let filtered: Vec<&Relationship> = relationships
        .iter()
        .filter(|rel| {
            let status = presences.get(&rel.id).copied().unwrap_or(Status::Offline);
            let kind_ok = match *tab {
                FriendsTab::Online => {
                    rel.kind() == RelationshipKind::Friend && status != Status::Offline
                }
                FriendsTab::All => rel.kind() == RelationshipKind::Friend,
                FriendsTab::Pending => matches!(
                    rel.kind(),
                    RelationshipKind::IncomingPending | RelationshipKind::OutgoingPending
                ),
                FriendsTab::Blocked => rel.kind() == RelationshipKind::Blocked,
                FriendsTab::Add => false,
            };
            if !kind_ok {
                return false;
            }
            if q.is_empty() {
                return true;
            }
            let name = rel
                .nickname
                .as_deref()
                .or_else(|| rel.user.as_ref().map(|u| u.display_name()))
                .unwrap_or("");
            name.to_lowercase().contains(&q)
                || rel
                    .user
                    .as_ref()
                    .is_some_and(|u| u.username.to_lowercase().contains(&q))
        })
        .collect();

    body_ui.label(
        RichText::new(format!(
            "{} — {}",
            tab.label().to_uppercase(),
            filtered.len()
        ))
        .font(crate::ui::bold(11.5))
        .color(theme.palette.text_faint.0),
    );
    body_ui.add_space(8.0);

    egui::ScrollArea::vertical()
        .id_salt("nexus-friends-scroll")
        .auto_shrink([false, false])
        .show(&mut body_ui, |ui| {
            if filtered.is_empty() {
                ui.add_space(24.0);
                ui.label(
                    RichText::new("Здесь пока пусто.")
                        .size(14.0)
                        .color(theme.palette.text_muted.0),
                );
                return;
            }
            for rel in filtered {
                let name = rel
                    .nickname
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .or_else(|| rel.user.as_ref().map(|u| u.display_name()))
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("Пользователь {}", rel.id.0));
                let handle = rel.user.as_ref().map(|u| u.handle()).unwrap_or_default();
                let avatar_url = rel.user.as_ref().and_then(|u| u.avatar_url(96));
                let color = rel
                    .user
                    .as_ref()
                    .map(|u| chat::user_color(theme, u))
                    .unwrap_or_else(|| crate::ui::name_color(&name));
                let status = presences.get(&rel.id).copied().unwrap_or(Status::Offline);
                let sub = match rel.kind() {
                    RelationshipKind::IncomingPending => "Входящий запрос".to_string(),
                    RelationshipKind::OutgoingPending => "Исходящий запрос".to_string(),
                    RelationshipKind::Blocked => "Заблокирован".to_string(),
                    _ => format!("{} · {handle}", status.label()),
                };

                let (row, resp) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 56.0), Sense::hover());
                ui.painter().rect_filled(
                    Rect::from_min_size(row.min, Vec2::new(row.width(), 1.0)),
                    CornerRadius::ZERO,
                    theme.palette.divider.alpha(0.35),
                );
                if resp.hovered() {
                    ui.painter().rect_filled(
                        row.shrink(2.0),
                        theme.radius(6.0),
                        theme.overlay(0.05),
                    );
                }

                let avatar_center = Pos2::new(row.min.x + 24.0, row.center().y);
                crate::ui::face(
                    ui,
                    Rect::from_center_size(avatar_center, Vec2::splat(34.0)),
                    &name,
                    color,
                    avatar_url.as_deref(),
                );
                let dot = Pos2::new(avatar_center.x + 12.0, avatar_center.y + 12.0);
                ui.painter()
                    .circle_filled(dot, 6.5, theme.palette.bg_chat.0);
                ui.painter().circle_filled(dot, 4.5, status.color(theme));

                let text_x = row.min.x + 52.0;
                ui.painter().text(
                    Pos2::new(text_x, row.center().y - 9.0),
                    Align2::LEFT_CENTER,
                    &name,
                    crate::ui::bold(14.5),
                    theme.text_strong(),
                );
                ui.painter().text(
                    Pos2::new(text_x, row.center().y + 10.0),
                    Align2::LEFT_CENTER,
                    &sub,
                    FontId::proportional(12.0),
                    theme.palette.text_muted.0,
                );

                let mut bx = row.max.x - 10.0;
                let mut action_btn = |label: &str, id_tag: &str, danger: bool| -> bool {
                    let w = 88.0;
                    bx -= w;
                    let r = Rect::from_min_size(
                        Pos2::new(bx, row.center().y - 14.0),
                        Vec2::new(w, 28.0),
                    );
                    bx -= 8.0;
                    let b_resp =
                        ui.interact(r, ui.scope_id().with(id_tag).with(rel.id.0), Sense::click());
                    let bg = if b_resp.hovered() {
                        if danger {
                            theme.palette.danger.alpha(0.25)
                        } else {
                            theme.overlay(0.12)
                        }
                    } else {
                        theme.palette.bg_elevated.0
                    };
                    ui.painter().rect_filled(r, theme.radius(4.0), bg);
                    ui.painter().text(
                        r.center(),
                        Align2::CENTER_CENTER,
                        label,
                        FontId::proportional(12.0),
                        if danger {
                            theme.palette.danger.0
                        } else {
                            theme.text_strong()
                        },
                    );
                    b_resp.clicked()
                };

                match rel.kind() {
                    RelationshipKind::Friend => {
                        if action_btn("Удалить", "fr-del", true) {
                            action.remove_friend = Some(rel.id);
                        }
                        if action_btn("Написать", "fr-dm", false) {
                            action.open_dm = Some(rel.id);
                        }
                    }
                    RelationshipKind::IncomingPending => {
                        if action_btn("Отклонить", "fr-rej", true) {
                            action.remove_friend = Some(rel.id);
                        }
                        if action_btn("Принять", "fr-acc", false) {
                            action.accept_friend = Some(rel.id);
                        }
                    }
                    RelationshipKind::OutgoingPending => {
                        if action_btn("Отменить", "fr-can", true) {
                            action.remove_friend = Some(rel.id);
                        }
                    }
                    RelationshipKind::Blocked => {
                        if action_btn("Разблок.", "fr-unblk", false) {
                            action.remove_friend = Some(rel.id);
                        }
                    }
                    RelationshipKind::Other(_) => {}
                }
            }
        });

    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use nexus_core::models::User;

    #[test]
    fn friends_view_renders_all_tabs_headless() {
        let ctx = egui::Context::default();
        crate::ui::install_fonts(&ctx);
        let theme = crate::theme::builtin_themes().into_iter().next().unwrap();
        let rels = vec![
            Relationship {
                id: Id(10),
                kind_code: 1,
                nickname: None,
                user: Some(User {
                    id: Id(10),
                    username: "alice".into(),
                    ..Default::default()
                }),
            },
            Relationship {
                id: Id(11),
                kind_code: 3,
                nickname: None,
                user: Some(User {
                    id: Id(11),
                    username: "bob".into(),
                    ..Default::default()
                }),
            },
            Relationship {
                id: Id(12),
                kind_code: 2,
                nickname: None,
                user: Some(User {
                    id: Id(12),
                    username: "eve".into(),
                    ..Default::default()
                }),
            },
        ];
        let mut presences = HashMap::new();
        presences.insert(Id(10), Status::Online);
        let mut filter = String::new();
        let mut add_user = String::new();

        for mut tab in FriendsTab::ALL {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 500.0))),
                    ..Default::default()
                },
                |ui| {
                    let _ = friends_view(
                        ui,
                        &theme,
                        &rels,
                        &presences,
                        &mut tab,
                        &mut filter,
                        &mut add_user,
                    );
                },
            );
            out.textures_delta.clear();
            assert!(!out.shapes.is_empty());
        }
    }
}
