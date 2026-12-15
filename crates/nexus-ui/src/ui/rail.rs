//! The server rail: 72 px, 48 px icons, 8 px gaps, white pill indicator and the
//! squircle morph Discord uses on hover and selection.

use crate::theme::Theme;
use crate::ui::{icons, Icon};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, Pos2, Rect, Response, Sense, Ui, Vec2,
};
use nexus_core::models::Guild;
use nexus_core::Id;
use std::collections::HashMap;

#[derive(Default)]
pub struct RailAction {
    /// `Some(None)` selects the home tab, `Some(Some(id))` a guild.
    pub select: Option<Option<Id>>,
    pub add_server: bool,
    pub explore: bool,
}

struct Tile {
    fill: Color32,
    selected: bool,
    unread: bool,
    glyph: Option<&'static str>,
    icon: Option<Icon>,
    mentions: u32,
    /// Server icon from the CDN, when the guild has one.
    url: Option<String>,
    /// Name used for the initials fallback.
    name: String,
}

/// One rail tile drawn by hand so the pill and the morph can be animated.
fn tile(ui: &mut Ui, theme: &Theme, key: &str, tile: Tile) -> Response {
    let m = &theme.metrics;
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(m.rail_width, m.rail_icon),
        Sense::click(),
    );
    let hover_t = ui
        .ctx()
        .animate_bool(ui.id().with(format!("{key}-hover")), response.hovered());
    let sel_t = ui
        .ctx()
        .animate_bool(ui.id().with(format!("{key}-sel")), tile.selected);
    // Indicator: full height when selected, short on hover, a dot when unread.
    let pill_h = if tile.selected {
        m.rail_icon * 0.83
    } else if response.hovered() {
        m.rail_icon * 0.42
    } else if tile.unread {
        8.0
    } else {
        0.0
    };
    if pill_h > 0.5 {
        let pill = Rect::from_min_size(
            Pos2::new(rect.min.x, rect.center().y - pill_h * 0.5),
            Vec2::new(4.0, pill_h),
        );
        ui.painter().rect_filled(
            pill,
            CornerRadius {
                nw: 0,
                sw: 0,
                ne: 2,
                se: 2,
            },
            theme.text_strong(),
        );
    }

    // Circle at rest, squircle when hovered or selected.
    let morph = hover_t.max(sel_t);
    let radius = 24.0 - 8.0 * morph;
    let icon_rect = Rect::from_center_size(rect.center(), Vec2::splat(m.rail_icon));
    if tile.url.is_some() || (tile.glyph.is_none() && tile.icon.is_none()) {
        crate::ui::guild_face(
            ui,
            icon_rect,
            &tile.name,
            tile.fill,
            tile.url.as_deref(),
            radius,
        );
    } else {
        ui.painter().rect_filled(icon_rect, theme.radius(radius), tile.fill);
    }
    let painter = ui.painter();

    if let Some(glyph) = tile.glyph {
        painter.text(
            icon_rect.center(),
            Align2::CENTER_CENTER,
            glyph,
            crate::ui::bold(m.rail_icon * 0.34),
            Color32::WHITE,
        );
    }
    if let Some(icon) = tile.icon {
        icons::draw(
            painter,
            icon_rect.shrink(m.rail_icon * 0.28),
            icon,
            Color32::WHITE,
        );
    }

    if tile.mentions > 0 {
        let label = if tile.mentions > 99 {
            "99+".to_string()
        } else {
            tile.mentions.to_string()
        };
        let badge_center = Pos2::new(icon_rect.max.x - 2.0, icon_rect.max.y - 2.0);
        let w = 15.0 + label.len() as f32 * 3.4;
        let badge = Rect::from_center_size(badge_center, Vec2::new(w, 18.0));
        painter.rect_filled(badge, theme.radius(9.0), theme.palette.danger.0);
        painter.text(
            badge.center(),
            Align2::CENTER_CENTER,
            label,
            crate::ui::bold(12.0),
            Color32::WHITE,
        );
    }

    response
}

/// Draw the whole rail.
pub fn rail(
    ui: &mut Ui,
    theme: &Theme,
    guilds: &[Guild],
    selected: Option<Id>,
    unread: &HashMap<Id, u32>,
    mentions: &HashMap<Id, u32>,
) -> RailAction {
    let mut action = RailAction::default();
    let m = &theme.metrics;
    let full = ui.available_rect_before_wrap();
    ui.painter()
        .rect_filled(full, CornerRadius::ZERO, theme.palette.bg_rail.0);

    ui.vertical_centered(|ui| {
        ui.add_space(8.0);

        let home = tile(
            ui,
            theme,
            "home",
            Tile {
                fill: theme.palette.accent.0,
                selected: selected.is_none(),
                unread: false,
                glyph: None,
                icon: Some(Icon::Logo),
                mentions: 0,
                url: None,
                name: String::new(),
            },
        );
        if home.clicked() {
            action.select = Some(None);
        }
        home.on_hover_text("Личные сообщения");

        ui.add_space(4.0);
        let (sep_rect, _) =
            ui.allocate_exact_size(Vec2::new(m.rail_width, 4.0), Sense::hover());
        ui.painter().rect_filled(
            Rect::from_center_size(sep_rect.center(), Vec2::new(32.0, 2.0)),
            CornerRadius::ZERO,
            theme.overlay(0.06),
        );
        ui.add_space(4.0);

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .id_salt("nexus-rail-scroll")
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    for guild in guilds {
                        let color = crate::ui::name_color(&guild.name);
                        let response = tile(
                            ui,
                            theme,
                            &guild.id.0.to_string(),
                            Tile {
                                fill: color,
                                selected: selected == Some(guild.id),
                                unread: unread.get(&guild.id).copied().unwrap_or(0) > 0,
                                glyph: None,
                                icon: None,
                                mentions: mentions.get(&guild.id).copied().unwrap_or(0),
                                url: guild.icon_url(128),
                                name: guild.name.clone(),
                            },
                        );
                        if response.clicked() {
                            action.select = Some(Some(guild.id));
                        }
                        response.on_hover_text(&guild.name);
                        ui.add_space(8.0);
                    }

                    let add = tile(
                        ui,
                        theme,
                        "add",
                        Tile {
                            fill: theme.palette.bg_sidebar.0,
                            selected: false,
                            unread: false,
                            glyph: None,
                            icon: Some(Icon::Plus),
                            mentions: 0,
                            url: None,
                            name: String::new(),
                        },
                    );
                    if add.clicked() {
                        action.add_server = true;
                    }
                    add.on_hover_text("Добавить сервер");
                    ui.add_space(8.0);

                    let explore = tile(
                        ui,
                        theme,
                        "explore",
                        Tile {
                            fill: theme.palette.bg_sidebar.0,
                            selected: false,
                            unread: false,
                            glyph: None,
                            icon: Some(Icon::Compass),
                            mentions: 0,
                            url: None,
                            name: String::new(),
                        },
                    );
                    if explore.clicked() {
                        action.explore = true;
                    }
                    explore.on_hover_text("Обзор серверов");
                    ui.add_space(8.0);
                });
            });
    });

    action
}
