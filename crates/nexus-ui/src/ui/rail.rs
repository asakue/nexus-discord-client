//! The server rail: 72 px, 48 px icons, 8 px gaps, white pill indicator and the
//! squircle morph Discord uses on hover and selection.

use crate::theme::Theme;
use crate::ui::{icons, Icon};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, Pos2, Rect, Response, Sense, Stroke, Ui, Vec2,
};
use nexus_core::models::Guild;
use nexus_core::Id;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::Write as _;

#[derive(Default)]
pub struct RailAction {
    /// `Some(None)` selects the home tab, `Some(Some(id))` a guild.
    pub select: Option<Option<Id>>,
    pub add_server: bool,
    pub explore: bool,
}

struct Tile<'a> {
    fill: Color32,
    hover_fill: Option<Color32>,
    selected: bool,
    unread: bool,
    glyph: Option<&'static str>,
    icon: Option<Icon>,
    icon_color: Color32,
    icon_hover_color: Option<Color32>,
    mentions: u32,
    /// Server icon from the CDN, when the guild has one.
    url: Option<&'a str>,
    /// Name used for the initials fallback.
    name: &'a str,
    glow: bool,
}

/// One rail tile drawn by hand so the pill and the morph can be animated.
fn tile(ui: &mut Ui, theme: &Theme, id_salt: (u8, u64), tile: Tile<'_>) -> Response {
    let m = &theme.metrics;
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(m.rail_width, m.rail_icon), Sense::click());
    let base_id = ui.scope_id().with(id_salt);
    let hover_t = ui
        .ctx()
        .animate_bool(base_id.with("hover"), response.hovered());
    let sel_t = ui.ctx().animate_bool(base_id.with("sel"), tile.selected);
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
    let bg = if response.hovered() {
        tile.hover_fill.unwrap_or(tile.fill)
    } else {
        tile.fill
    };
    if tile.glow && tile.selected {
        ui.painter().rect_stroke(
            icon_rect.expand(2.0),
            theme.radius(radius + 2.0),
            Stroke::new(2.0, theme.palette.accent.alpha(0.55)),
            egui::StrokeKind::Outside,
        );
    }
    if tile.url.is_some() || (tile.glyph.is_none() && tile.icon.is_none()) {
        crate::ui::guild_face(ui, icon_rect, tile.name, bg, tile.url, radius);
    } else {
        ui.painter()
            .rect_filled(icon_rect, theme.radius(radius), bg);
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
        let fg = if response.hovered() {
            tile.icon_hover_color.unwrap_or(tile.icon_color)
        } else {
            tile.icon_color
        };
        icons::draw(painter, icon_rect.shrink(m.rail_icon * 0.28), icon, fg);
    }

    if tile.mentions > 0 {
        let mut stack_buf = [0u8; 16];
        let label: &str = if tile.mentions > 99 {
            "99+"
        } else {
            let mut cursor = std::io::Cursor::new(&mut stack_buf[..]);
            let _ = write!(cursor, "{}", tile.mentions);
            let len = cursor.position() as usize;
            std::str::from_utf8(&stack_buf[..len]).unwrap_or("?")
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

fn format_guild_icon_url<'a>(guild: &Guild, buf: &'a mut String) -> Option<&'a str> {
    let hash = guild.icon.as_deref()?;
    let ext = if hash.starts_with("a_") { "gif" } else { "png" };
    buf.clear();
    let _ = write!(
        buf,
        "https://cdn.discordapp.com/icons/{}/{}.{ext}?size=128",
        guild.id, hash
    );
    Some(buf.as_str())
}

/// Draw the whole rail.
pub fn rail(
    ui: &mut Ui,
    theme: &Theme,
    guilds: &[Guild],
    selected: Option<Id>,
    unread: &HashMap<Id, u32>,
    mentions: &HashMap<Id, u32>,
    rail_glow: bool,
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
            (0u8, 0u64),
            Tile {
                fill: theme.palette.accent.0,
                hover_fill: Some(theme.palette.accent_hover.0),
                selected: selected.is_none(),
                unread: false,
                glyph: None,
                icon: Some(Icon::Logo),
                icon_color: theme.palette.on_accent.0,
                icon_hover_color: None,
                mentions: 0,
                url: None,
                name: "",
                glow: rail_glow,
            },
        );
        if home.clicked() {
            action.select = Some(None);
        }
        if home.hovered() {
            home.on_hover_text("Личные сообщения");
        }

        ui.add_space(4.0);
        let (sep_rect, _) = ui.allocate_exact_size(Vec2::new(m.rail_width, 4.0), Sense::hover());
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
                    let mut url_buf = String::new();
                    for guild in guilds {
                        let color = crate::ui::name_color(&guild.name);
                        let icon_url = format_guild_icon_url(guild, &mut url_buf);
                        let response = tile(
                            ui,
                            theme,
                            (1u8, guild.id.0),
                            Tile {
                                fill: color,
                                hover_fill: None,
                                selected: selected == Some(guild.id),
                                unread: unread.get(&guild.id).copied().unwrap_or(0) > 0,
                                glyph: None,
                                icon: None,
                                icon_color: Color32::WHITE,
                                icon_hover_color: None,
                                mentions: mentions.get(&guild.id).copied().unwrap_or(0),
                                url: icon_url,
                                name: &guild.name,
                                glow: rail_glow,
                            },
                        );
                        if response.clicked() {
                            action.select = Some(Some(guild.id));
                        }
                        if response.hovered() {
                            response.on_hover_text(&guild.name);
                        }
                        ui.add_space(m.rail_gap);
                    }

                    let add = tile(
                        ui,
                        theme,
                        (0u8, 1u64),
                        Tile {
                            fill: theme.palette.bg_sidebar.0,
                            hover_fill: Some(theme.palette.success.0),
                            selected: false,
                            unread: false,
                            glyph: None,
                            icon: Some(Icon::Plus),
                            icon_color: theme.palette.success.0,
                            icon_hover_color: Some(Color32::WHITE),
                            mentions: 0,
                            url: None,
                            name: "",
                            glow: false,
                        },
                    );
                    if add.clicked() {
                        action.add_server = true;
                    }
                    if add.hovered() {
                        add.on_hover_text("Добавить сервер");
                    }
                    ui.add_space(m.rail_gap);

                    let explore = tile(
                        ui,
                        theme,
                        (0u8, 2u64),
                        Tile {
                            fill: theme.palette.bg_sidebar.0,
                            hover_fill: Some(theme.palette.success.0),
                            selected: false,
                            unread: false,
                            glyph: None,
                            icon: Some(Icon::Compass),
                            icon_color: theme.palette.success.0,
                            icon_hover_color: Some(Color32::WHITE),
                            mentions: 0,
                            url: None,
                            name: "",
                            glow: false,
                        },
                    );
                    if explore.clicked() {
                        action.explore = true;
                    }
                    if explore.hovered() {
                        explore.on_hover_text("Обзор серверов");
                    }
                    ui.add_space(8.0);
                });
            });
    });

    action
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rail_renders_guilds_and_badges_headless() {
        let ctx = egui::Context::default();
        crate::ui::install_fonts(&ctx);
        let theme = crate::theme::builtin_themes().into_iter().next().unwrap();
        let guilds = vec![
            Guild {
                id: Id(101),
                name: "Rustaceans".into(),
                ..Default::default()
            },
            Guild {
                id: Id(202),
                name: "Nexus Dev".into(),
                ..Default::default()
            },
        ];
        let mut unread = HashMap::new();
        unread.insert(Id(101), 1);
        let mut mentions = HashMap::new();
        mentions.insert(Id(202), 120);

        let raw_input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(80.0, 480.0))),
            ..Default::default()
        };
        let mut action = RailAction::default();
        let mut output = ctx.run_ui(raw_input, |ui| {
            action = rail(ui, &theme, &guilds, Some(Id(202)), &unread, &mentions, true);
        });
        output.textures_delta.clear();
        assert!(action.select.is_none());
        assert!(!output.shapes.is_empty());
    }
}
