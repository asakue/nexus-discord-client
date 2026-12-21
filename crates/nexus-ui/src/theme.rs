//! Theming: a TOML-driven token system compiled down to an `egui::Style`.
//!
//! A theme is a palette + metrics + effects. Built-in themes ship with the
//! binary, user themes live in the config directory as `*.toml` and are picked up
//! (and hot-reloaded) while the client runs.

use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Stroke, TextStyle, Vec2, Visuals,
};
use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Multiply a colour's channels (0.5 = half as bright).
fn shade(c: Color, f: f32) -> Color {
    let [r, g, b, a] = c.0.to_array();
    let q = |v: u8| ((v as f32 * f).clamp(0.0, 255.0)) as u8;
    Color(Color32::from_rgba_unmultiplied(q(r), q(g), q(b), a))
}

/// Blend `a` towards `b` (0 = a, 1 = b).
fn mix(a: Color, b: Color, t: f32) -> Color {
    let pa = a.0.to_array();
    let pb = b.0.to_array();
    let t = t.clamp(0.0, 1.0);
    let q = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t) as u8;
    Color(Color32::from_rgba_unmultiplied(
        q(pa[0], pb[0]),
        q(pa[1], pb[1]),
        q(pa[2], pb[2]),
        q(pa[3], pb[3]),
    ))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color(pub Color32);

impl Color {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Color(Color32::from_rgb(r, g, b))
    }

    pub fn hex(self) -> String {
        let [r, g, b, a] = self.0.to_array();
        if a == 255 {
            format!("#{r:02x}{g:02x}{b:02x}")
        } else {
            format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
        }
    }

    pub fn alpha(self, factor: f32) -> Color32 {
        let [r, g, b, a] = self.0.to_array();
        Color32::from_rgba_unmultiplied(r, g, b, (a as f32 * factor.clamp(0.0, 1.0)) as u8)
    }

    pub fn lerp(self, other: Color, t: f32) -> Color32 {
        let a = self.0.to_array();
        let b = other.0.to_array();
        let t = t.clamp(0.0, 1.0);
        let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t) as u8;
        Color32::from_rgba_unmultiplied(f(a[0], b[0]), f(a[1], b[1]), f(a[2], b[2]), f(a[3], b[3]))
    }
}

impl From<Color> for Color32 {
    fn from(c: Color) -> Color32 {
        c.0
    }
}

impl std::ops::Deref for Color {
    type Target = Color32;
    fn deref(&self) -> &Color32 {
        &self.0
    }
}

fn parse_hex(s: &str) -> Option<Color32> {
    let s = s.trim().trim_start_matches('#');
    let parse = |a: &str| u8::from_str_radix(a, 16).ok();
    match s.len() {
        6 => Some(Color32::from_rgb(
            parse(&s[0..2])?,
            parse(&s[2..4])?,
            parse(&s[4..6])?,
        )),
        8 => Some(Color32::from_rgba_unmultiplied(
            parse(&s[0..2])?,
            parse(&s[2..4])?,
            parse(&s[4..6])?,
            parse(&s[6..8])?,
        )),
        3 => {
            let d = |i: usize| parse(&s[i..i + 1].repeat(2));
            Some(Color32::from_rgb(d(0)?, d(1)?, d(2)?))
        }
        _ => None,
    }
}

impl Serialize for Color {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.hex())
    }
}

impl<'de> Deserialize<'de> for Color {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Color;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a hex colour like \"#1a1b26\" or an [r, g, b] array")
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Color, E> {
                parse_hex(v)
                    .map(Color)
                    .ok_or_else(|| E::custom(format!("bad colour {v:?}")))
            }
            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Color, A::Error> {
                let mut parts = [255u8; 4];
                let mut n = 0;
                while let Some(v) = seq.next_element::<u8>()? {
                    if n < 4 {
                        parts[n] = v;
                    }
                    n += 1;
                }
                if n < 3 {
                    return Err(de::Error::custom("need at least r, g, b"));
                }
                Ok(Color(Color32::from_rgba_unmultiplied(
                    parts[0], parts[1], parts[2], parts[3],
                )))
            }
        }
        d.deserialize_any(V)
    }
}

fn default_true() -> bool {
    true
}

fn default_schema_version() -> u32 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Palette {
    pub bg: Color,
    pub bg_panel: Color,
    pub bg_elevated: Color,
    pub bg_input: Color,
    pub hover: Color,
    pub active: Color,
    pub border: Color,
    pub text: Color,
    pub text_muted: Color,
    pub text_faint: Color,
    pub accent: Color,
    pub accent_hover: Color,
    pub on_accent: Color,
    pub success: Color,
    pub warning: Color,
    pub danger: Color,
    pub link: Color,
    pub mention_bg: Color,
    pub selection: Color,
    pub shadow: Color,

    // ---- surfaces (Discord's own layering) ----
    /// Server rail.
    pub bg_rail: Color,
    /// Channel sidebar and member list.
    pub bg_sidebar: Color,
    /// Message area.
    pub bg_chat: Color,
    /// Channel header.
    pub bg_header: Color,
    /// The rounded input inside the composer.
    pub bg_composer: Color,
    /// Bottom-left user panel.
    pub bg_user_panel: Color,
    /// Hairlines inside the sidebar and popups.
    pub divider: Color,
    pub scrollbar: Color,
    /// Reaction pill, and the one you pressed.
    pub reaction: Color,
    pub reaction_me: Color,
    /// Presence dots.
    pub status_online: Color,
    pub status_idle: Color,
    pub status_dnd: Color,
    pub status_offline: Color,
}

impl Default for Palette {
    fn default() -> Self {
        Palette {
            bg: Color::rgb(0x1a, 0x1b, 0x26),
            bg_panel: Color::rgb(0x16, 0x17, 0x21),
            bg_elevated: Color::rgb(0x24, 0x26, 0x36),
            bg_input: Color::rgb(0x1f, 0x21, 0x2e),
            hover: Color::rgb(0x2c, 0x2f, 0x42),
            active: Color::rgb(0x36, 0x3a, 0x52),
            border: Color::rgb(0x2a, 0x2d, 0x3e),
            text: Color::rgb(0xe6, 0xe8, 0xf2),
            text_muted: Color::rgb(0x9a, 0xa1, 0xbc),
            text_faint: Color::rgb(0x64, 0x6b, 0x88),
            accent: Color::rgb(0x7c, 0x8c, 0xff),
            accent_hover: Color::rgb(0x98, 0xa5, 0xff),
            on_accent: Color::rgb(0x0d, 0x0e, 0x16),
            success: Color::rgb(0x5f, 0xd1, 0x8b),
            warning: Color::rgb(0xe8, 0xb3, 0x55),
            danger: Color::rgb(0xf0, 0x6b, 0x6b),
            link: Color::rgb(0x7c, 0xa8, 0xff),
            mention_bg: Color::rgb(0x39, 0x3d, 0x5c),
            selection: Color::rgb(0x3a, 0x40, 0x63),
            shadow: Color::rgb(0x05, 0x06, 0x0a),
            bg_rail: Color::rgb(0x0f, 0x10, 0x16),
            bg_sidebar: Color::rgb(0x16, 0x17, 0x21),
            bg_chat: Color::rgb(0x1a, 0x1b, 0x26),
            bg_header: Color::rgb(0x1a, 0x1b, 0x26),
            bg_composer: Color::rgb(0x24, 0x26, 0x36),
            bg_user_panel: Color::rgb(0x12, 0x13, 0x1c),
            divider: Color::rgb(0x2a, 0x2d, 0x3e),
            scrollbar: Color::rgb(0x2c, 0x2f, 0x42),
            reaction: Color::rgb(0x24, 0x26, 0x36),
            reaction_me: Color::rgb(0x39, 0x3d, 0x5c),
            status_online: Color::rgb(0x23, 0xa5, 0x5a),
            status_idle: Color::rgb(0xf0, 0xb2, 0x32),
            status_dnd: Color::rgb(0xf2, 0x3f, 0x43),
            status_offline: Color::rgb(0x80, 0x84, 0x8e),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Metrics {
    /// Main corner radius. `0` gives a sharp, brutalist look.
    pub radius: f32,
    pub radius_small: f32,
    pub border_width: f32,
    /// Gap between stacked widgets.
    pub spacing: f32,
    pub padding: f32,
    pub row_height: f32,
    pub font_body: f32,
    pub font_small: f32,
    pub font_heading: f32,
    pub font_title: f32,
    pub avatar: f32,
    pub rail_width: f32,
    pub sidebar_width: f32,
    pub member_width: f32,
    /// Vertical gap between messages.
    pub message_gap: f32,

    // ---- Discord layout ----
    /// Height of one channel row.
    pub channel_row: f32,
    /// Space above a channel category.
    pub category_gap: f32,
    /// Channel header height.
    pub header_height: f32,
    /// Bottom-left user panel height.
    pub user_panel_height: f32,
    /// Avatar size next to a message.
    pub avatar_message: f32,
    /// Server icon size in the rail.
    pub rail_icon: f32,
    /// Gap between server icons.
    pub rail_gap: f32,
    /// Radius of a channel row / member row.
    pub radius_channel: f32,
    /// Radius of dialogs and the settings panel.
    pub radius_modal: f32,
    /// Left/right padding of the message column.
    pub padding_chat: f32,
    /// Channel name size in the sidebar.
    pub font_channel: f32,
    /// Message body line height multiplier.
    pub message_line: f32,
}

impl Default for Metrics {
    fn default() -> Self {
        Metrics {
            radius: 10.0,
            radius_small: 6.0,
            border_width: 1.0,
            spacing: 8.0,
            padding: 10.0,
            row_height: 26.0,
            font_body: 14.5,
            font_small: 11.5,
            font_heading: 17.0,
            font_title: 22.0,
            avatar: 36.0,
            rail_width: 72.0,
            sidebar_width: 236.0,
            member_width: 208.0,
            message_gap: 10.0,
            channel_row: 32.0,
            category_gap: 16.0,
            header_height: 48.0,
            user_panel_height: 52.0,
            avatar_message: 40.0,
            rail_icon: 48.0,
            rail_gap: 8.0,
            radius_channel: 4.0,
            radius_modal: 8.0,
            padding_chat: 16.0,
            font_channel: 16.0,
            message_line: 1.375,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Effects {
    /// Draw soft shadows under windows and popups.
    pub shadows: bool,
    /// Animated hover/selection transitions.
    pub animations: bool,
    /// Extra glow ring on the speaking indicator.
    pub glow: bool,
    /// 0 = fully opaque, 1 = most translucent panels.
    pub transparency: f32,
    /// Gradient wash on the active channel / selected row.
    pub gradient: bool,
    /// 0.0 .. 1.0 multiplier on every text colour.
    pub text_contrast: f32,
}

impl Default for Effects {
    fn default() -> Self {
        Effects {
            shadows: true,
            animations: true,
            glow: true,
            transparency: 0.0,
            gradient: true,
            text_contrast: 1.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Theme {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub name: String,
    pub author: String,
    pub dark: bool,
    #[serde(default = "default_true")]
    pub builtin: bool,
    pub palette: Palette,
    pub metrics: Metrics,
    pub effects: Effects,
}

impl Theme {
    /// Fill the surface tokens that a theme file never mentioned.
    ///
    /// Themes written before the Discord-accurate tokens existed only carry
    /// `bg`, `bg_panel`, `text` and friends; serde fills the rest with the dark
    /// defaults, which made light themes draw dark rails and dark composers.
    /// Anything still equal to the default is derived from the theme's own
    /// colours, so both old files and hand-written themes look right.
    pub fn normalise(&mut self) {
        let base = Palette::default();
        let dark = self.dark;
        let p = &mut self.palette;
        let bg = p.bg;
        let panel = p.bg_panel;
        let text = p.text;

        let fill = |token: &mut Color, default: Color, value: Color| {
            if *token == default {
                *token = value;
            }
        };

        let rail = if dark {
            shade(panel, 0.86)
        } else {
            shade(panel, 0.97)
        };
        fill(&mut p.bg_rail, base.bg_rail, rail);
        fill(&mut p.bg_sidebar, base.bg_sidebar, panel);
        fill(&mut p.bg_chat, base.bg_chat, bg);
        fill(&mut p.bg_header, base.bg_header, bg);
        let composer = if dark {
            mix(bg, text, 0.07)
        } else {
            shade(bg, 0.94)
        };
        fill(&mut p.bg_composer, base.bg_composer, composer);
        let user_panel = if dark {
            shade(panel, 0.93)
        } else {
            shade(panel, 0.97)
        };
        fill(&mut p.bg_user_panel, base.bg_user_panel, user_panel);
        let divider = if dark {
            mix(bg, text, 0.09)
        } else {
            shade(bg, 0.88)
        };
        fill(&mut p.divider, base.divider, divider);
        fill(
            &mut p.scrollbar,
            base.scrollbar,
            if dark { panel } else { shade(bg, 0.86) },
        );
        fill(&mut p.bg_elevated, base.bg_elevated, bg);
        fill(
            &mut p.bg_input,
            base.bg_input,
            if dark {
                shade(panel, 0.88)
            } else {
                shade(bg, 0.93)
            },
        );
        fill(
            &mut p.hover,
            base.hover,
            if dark {
                mix(panel, text, 0.08)
            } else {
                shade(bg, 0.94)
            },
        );
        fill(
            &mut p.active,
            base.active,
            if dark {
                mix(panel, text, 0.14)
            } else {
                shade(bg, 0.88)
            },
        );
        fill(
            &mut p.selection,
            base.selection,
            if dark {
                mix(panel, text, 0.14)
            } else {
                shade(bg, 0.88)
            },
        );
        fill(&mut p.border, base.border, divider);
        fill(
            &mut p.reaction,
            base.reaction,
            if dark {
                mix(bg, text, 0.03)
            } else {
                shade(bg, 0.94)
            },
        );
        fill(
            &mut p.reaction_me,
            base.reaction_me,
            mix(if dark { panel } else { bg }, p.accent, 0.18),
        );
        fill(
            &mut p.mention_bg,
            base.mention_bg,
            mix(if dark { panel } else { bg }, p.accent, 0.16),
        );
        fill(
            &mut p.shadow,
            base.shadow,
            if dark {
                Color::rgb(0, 0, 0)
            } else {
                Color::rgb(0x8a, 0x8f, 0x99)
            },
        );

        if !dark {
            fill(&mut p.text, base.text, Color::rgb(0x31, 0x33, 0x38));
            fill(
                &mut p.text_muted,
                base.text_muted,
                Color::rgb(0x4e, 0x50, 0x58),
            );
            fill(
                &mut p.text_faint,
                base.text_faint,
                Color::rgb(0x80, 0x84, 0x8e),
            );
            fill(
                &mut p.status_online,
                base.status_online,
                Color::rgb(0x24, 0x8f, 0x4d),
            );
            fill(
                &mut p.status_idle,
                base.status_idle,
                Color::rgb(0xc7, 0x8b, 0x1e),
            );
            fill(
                &mut p.status_dnd,
                base.status_dnd,
                Color::rgb(0xd8, 0x3c, 0x3f),
            );
            fill(
                &mut p.status_offline,
                base.status_offline,
                Color::rgb(0x80, 0x84, 0x8e),
            );
        }
    }
}

impl Theme {
    pub fn new(name: &str, dark: bool, palette: Palette) -> Self {
        Theme {
            schema_version: default_schema_version(),
            name: name.to_string(),
            author: "nexus".into(),
            dark,
            builtin: true,
            palette,
            metrics: Metrics::default(),
            effects: Effects::default(),
        }
    }

    /// Export this theme as a standalone TOML file.
    pub fn export_to_path(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        std::fs::write(path, self.to_toml())
    }

    /// Brightest text colour of the theme (Discord's `#f2f3f5` on dark).
    pub fn text_strong(&self) -> Color32 {
        if self.dark {
            Color32::from_rgb(0xf2, 0xf3, 0xf5)
        } else {
            Color32::from_rgb(0x06, 0x06, 0x07)
        }
    }

    /// Hover wash that works on both light and dark surfaces.
    pub fn overlay(&self, alpha: f32) -> Color32 {
        if self.dark {
            Color32::from_rgba_unmultiplied(255, 255, 255, (alpha * 255.0) as u8)
        } else {
            Color32::from_rgba_unmultiplied(0, 0, 0, (alpha * 255.0) as u8)
        }
    }

    /// Fill for floating surfaces (hover toolbars, menus).
    pub fn floating(&self) -> Color32 {
        if self.dark {
            Color32::from_rgb(0x11, 0x12, 0x14)
        } else {
            Color32::from_rgb(0xff, 0xff, 0xff)
        }
    }

    /// Text colour for mock previews: strong text with a little fade.
    pub fn text_faint(&self) -> Color32 {
        self.palette.text_faint.0
    }

    pub fn radius(&self, px: f32) -> CornerRadius {
        CornerRadius::same(px.clamp(0.0, 32.0) as u8)
    }

    /// Scale a colour by the theme's text contrast effect.
    fn tint(&self, c: Color) -> Color32 {
        let t = self.effects.text_contrast.clamp(0.4, 1.6);
        if (t - 1.0).abs() < 1e-3 {
            return c.0;
        }
        let [r, g, b, a] = c.0.to_array();
        let f = |v: u8| ((v as f32 * t).min(255.0)) as u8;
        Color32::from_rgba_unmultiplied(f(r), f(g), f(b), a)
    }

    fn panel_alpha(&self) -> f32 {
        1.0 - self.effects.transparency.clamp(0.0, 0.85)
    }

    pub fn visuals(&self) -> Visuals {
        let p = &self.palette;
        let m = &self.metrics;
        let mut v = if self.dark {
            Visuals::dark()
        } else {
            Visuals::light()
        };

        let radius = CornerRadius::same(m.radius.clamp(0.0, 40.0) as u8);
        let radius_small = CornerRadius::same(m.radius_small.clamp(0.0, 40.0) as u8);
        let border = Stroke::new(m.border_width.max(0.0), p.border.0);
        let faded = p.bg_panel.alpha(self.panel_alpha());

        v.dark_mode = self.dark;
        v.panel_fill = faded;
        v.window_fill = p.bg_elevated.alpha(self.panel_alpha().max(0.75));
        v.window_stroke = border;
        v.window_corner_radius = radius;
        v.menu_corner_radius = radius_small;
        v.extreme_bg_color = p.bg_input.0;
        v.faint_bg_color = p.bg_elevated.alpha(0.55);
        v.text_edit_bg_color = Some(p.bg_input.0);
        v.hyperlink_color = p.link.0;
        v.warn_fg_color = p.warning.0;
        v.error_fg_color = p.danger.0;
        v.override_text_color = Some(self.tint(p.text));
        v.weak_text_alpha = 0.75;
        v.selection = egui::style::Selection {
            bg_fill: p.selection.0,
            stroke: Stroke::new(1.0, p.accent.0),
        };
        v.button_frame = true;
        v.slider_trailing_fill = true;
        v.window_shadow = if self.effects.shadows {
            egui::epaint::Shadow {
                offset: [0, 6],
                blur: 24,
                spread: 0,
                color: p.shadow.alpha(0.65),
            }
        } else {
            egui::epaint::Shadow::NONE
        };
        v.popup_shadow = v.window_shadow;

        let noninteractive = &mut v.widgets.noninteractive;
        noninteractive.bg_fill = p.bg_panel.0;
        noninteractive.weak_bg_fill = p.bg_panel.0;
        noninteractive.bg_stroke = border;
        noninteractive.fg_stroke = Stroke::new(1.0, self.tint(p.text_muted));
        noninteractive.corner_radius = radius_small;

        let inactive = &mut v.widgets.inactive;
        inactive.bg_fill = p.hover.alpha(0.55);
        inactive.weak_bg_fill = p.bg_elevated.alpha(0.75);
        inactive.bg_stroke = Stroke::new(m.border_width.max(0.0), p.border.alpha(0.8));
        inactive.fg_stroke = Stroke::new(1.0, self.tint(p.text));
        inactive.corner_radius = radius_small;
        inactive.expansion = if self.effects.glow { 0.5 } else { 0.0 };

        let hovered = &mut v.widgets.hovered;
        hovered.bg_fill = p.hover.0;
        hovered.weak_bg_fill = p.hover.0;
        hovered.bg_stroke = Stroke::new(1.0, p.accent.alpha(0.7));
        hovered.fg_stroke = Stroke::new(1.5, self.tint(p.text));
        hovered.corner_radius = radius_small;
        hovered.expansion = if self.effects.glow { 1.0 } else { 0.0 };

        let active = &mut v.widgets.active;
        active.bg_fill = p.active.0;
        active.weak_bg_fill = p.active.0;
        active.bg_stroke = Stroke::new(1.0, p.accent.0);
        active.fg_stroke = Stroke::new(1.5, self.tint(p.text));
        active.corner_radius = radius_small;
        active.expansion = 0.0;

        let open = &mut v.widgets.open;
        open.bg_fill = p.active.0;
        open.weak_bg_fill = p.bg_elevated.0;
        open.bg_stroke = Stroke::new(1.0, p.accent.alpha(0.8));
        open.fg_stroke = Stroke::new(1.0, self.tint(p.text));
        open.corner_radius = radius_small;

        v
    }

    /// Compile this theme onto an egui context.
    pub fn apply(&self, ctx: &egui::Context) {
        let mut style = (*ctx.global_style()).clone();
        style.visuals = self.visuals();
        style.spacing.item_spacing = Vec2::new(self.metrics.spacing, self.metrics.spacing);
        style.spacing.button_padding = Vec2::new(self.metrics.padding, self.metrics.padding * 0.55);
        style.spacing.interact_size.y = self.metrics.row_height.max(18.0);
        style.spacing.scroll.bar_width = 9.0;
        style.animation_time = if self.effects.animations { 0.12 } else { 0.0 };

        let m = &self.metrics;
        let mut text: BTreeMap<TextStyle, FontId> = BTreeMap::new();
        text.insert(
            TextStyle::Body,
            FontId::new(m.font_body, FontFamily::Proportional),
        );
        text.insert(
            TextStyle::Button,
            FontId::new(m.font_body, FontFamily::Proportional),
        );
        text.insert(
            TextStyle::Small,
            FontId::new(m.font_small, FontFamily::Proportional),
        );
        text.insert(
            TextStyle::Heading,
            FontId::new(m.font_heading, FontFamily::Proportional),
        );
        text.insert(
            TextStyle::Monospace,
            FontId::new(m.font_body - 0.5, FontFamily::Monospace),
        );
        text.insert(
            TextStyle::Name("Title".into()),
            FontId::new(m.font_title, FontFamily::Proportional),
        );
        style.text_styles = text;

        ctx.set_global_style(style);
    }

    pub fn to_toml(&self) -> String {
        toml::to_string_pretty(self).unwrap_or_else(|e| format!("# failed to serialise: {e}\n"))
    }

    pub fn from_toml(src: &str) -> Result<Theme, String> {
        let mut theme = toml::from_str::<Theme>(src).map_err(|e| e.to_string())?;
        theme.normalise();
        Ok(theme)
    }

    /// A colour sample row used by the theme picker.
    pub fn swatches(&self) -> [Color32; 5] {
        [
            self.palette.bg.0,
            self.palette.bg_panel.0,
            self.palette.accent.0,
            self.palette.text.0,
            self.palette.danger.0,
        ]
    }
}

/// The six themes shipped with the client. Each one is a different design
/// direction, not just a recolour.
// The built-in palettes name every token explicitly, one per line: reading
// them as a table is the point, so the struct-update form clippy prefers
// would make them harder to compare against the Discord reference.
#[allow(clippy::field_reassign_with_default)]
pub fn builtin_themes() -> Vec<Theme> {
    let mut out = Vec::new();

    // 0. Discord Dark — the real client's palette and metrics, used as the
    // reference layout. Everything else is a variation on these tokens.
    let mut p = Palette::default();
    p.bg = Color::rgb(0x31, 0x33, 0x38);
    p.bg_chat = Color::rgb(0x31, 0x33, 0x38);
    p.bg_header = Color::rgb(0x31, 0x33, 0x38);
    p.bg_panel = Color::rgb(0x2b, 0x2d, 0x31);
    p.bg_sidebar = Color::rgb(0x2b, 0x2d, 0x31);
    p.bg_elevated = Color::rgb(0x31, 0x33, 0x38);
    p.bg_input = Color::rgb(0x1e, 0x1f, 0x22);
    p.bg_rail = Color::rgb(0x1e, 0x1f, 0x22);
    p.bg_composer = Color::rgb(0x38, 0x3a, 0x40);
    p.bg_user_panel = Color::rgb(0x23, 0x24, 0x28);
    p.hover = Color::rgb(0x35, 0x37, 0x3c);
    p.active = Color::rgb(0x40, 0x42, 0x49);
    p.selection = Color::rgb(0x40, 0x42, 0x49);
    p.border = Color::rgb(0x3f, 0x41, 0x47);
    p.divider = Color::rgb(0x3f, 0x41, 0x47);
    p.scrollbar = Color::rgb(0x1a, 0x1b, 0x1e);
    p.text = Color::rgb(0xdb, 0xde, 0xe1);
    p.text_muted = Color::rgb(0xb5, 0xba, 0xc1);
    p.text_faint = Color::rgb(0x94, 0x9b, 0xa4);
    p.accent = Color::rgb(0x58, 0x65, 0xf2);
    p.accent_hover = Color::rgb(0x47, 0x52, 0xc4);
    p.on_accent = Color::rgb(0xff, 0xff, 0xff);
    p.link = Color::rgb(0x00, 0xa8, 0xfc);
    p.success = Color::rgb(0x23, 0xa5, 0x5a);
    p.warning = Color::rgb(0xf0, 0xb2, 0x32);
    p.danger = Color::rgb(0xf2, 0x3f, 0x43);
    p.mention_bg = Color::rgb(0x40, 0x46, 0x75);
    p.reaction = Color::rgb(0x2b, 0x2d, 0x31);
    p.reaction_me = Color::rgb(0x3c, 0x42, 0x78);
    p.status_online = Color::rgb(0x23, 0xa5, 0x5a);
    p.status_idle = Color::rgb(0xf0, 0xb2, 0x32);
    p.status_dnd = Color::rgb(0xf2, 0x3f, 0x43);
    p.status_offline = Color::rgb(0x80, 0x84, 0x8e);
    p.shadow = Color::rgb(0x00, 0x00, 0x00);
    let mut t = Theme::new("Discord Dark", true, p);
    t.metrics.radius = 8.0;
    t.metrics.radius_small = 4.0;
    t.metrics.border_width = 0.0;
    t.metrics.spacing = 8.0;
    t.metrics.padding = 12.0;
    t.metrics.row_height = 32.0;
    t.metrics.font_body = 16.0;
    t.metrics.font_small = 12.0;
    t.metrics.font_heading = 16.0;
    t.metrics.font_title = 20.0;
    t.metrics.avatar = 40.0;
    t.metrics.rail_width = 72.0;
    t.metrics.sidebar_width = 240.0;
    t.metrics.member_width = 240.0;
    t.metrics.message_gap = 0.0;
    t.metrics.channel_row = 32.0;
    t.metrics.category_gap = 16.0;
    t.metrics.header_height = 48.0;
    t.metrics.user_panel_height = 52.0;
    t.metrics.avatar_message = 40.0;
    t.metrics.rail_icon = 48.0;
    t.metrics.rail_gap = 8.0;
    t.metrics.radius_channel = 4.0;
    t.metrics.radius_modal = 8.0;
    t.metrics.padding_chat = 16.0;
    t.metrics.font_channel = 16.0;
    t.metrics.message_line = 1.375;
    t.effects.glow = false;
    t.effects.gradient = false;
    t.effects.text_contrast = 1.0;
    out.push(t);

    // 0b. Discord Light.
    let mut p = Palette::default();
    p.bg = Color::rgb(0xff, 0xff, 0xff);
    p.bg_chat = Color::rgb(0xff, 0xff, 0xff);
    p.bg_header = Color::rgb(0xff, 0xff, 0xff);
    p.bg_panel = Color::rgb(0xf2, 0xf3, 0xf5);
    p.bg_sidebar = Color::rgb(0xf2, 0xf3, 0xf5);
    p.bg_elevated = Color::rgb(0xff, 0xff, 0xff);
    p.bg_input = Color::rgb(0xeb, 0xed, 0xef);
    p.bg_rail = Color::rgb(0xe3, 0xe5, 0xe8);
    p.bg_composer = Color::rgb(0xeb, 0xed, 0xef);
    p.bg_user_panel = Color::rgb(0xe9, 0xea, 0xeb);
    p.hover = Color::rgb(0xe7, 0xe9, 0xeb);
    p.active = Color::rgb(0xdc, 0xde, 0xe1);
    p.selection = Color::rgb(0xdc, 0xde, 0xe1);
    p.border = Color::rgb(0xdc, 0xde, 0xe1);
    p.divider = Color::rgb(0xdc, 0xde, 0xe1);
    p.scrollbar = Color::rgb(0xd4, 0xd7, 0xdc);
    p.text = Color::rgb(0x31, 0x33, 0x38);
    p.text_muted = Color::rgb(0x4e, 0x50, 0x58);
    p.text_faint = Color::rgb(0x80, 0x84, 0x8e);
    p.accent = Color::rgb(0x58, 0x65, 0xf2);
    p.accent_hover = Color::rgb(0x47, 0x52, 0xc4);
    p.on_accent = Color::rgb(0xff, 0xff, 0xff);
    p.link = Color::rgb(0x00, 0x6c, 0xdc);
    p.success = Color::rgb(0x24, 0x8f, 0x4d);
    p.danger = Color::rgb(0xd8, 0x3c, 0x3f);
    p.mention_bg = Color::rgb(0xdd, 0xe2, 0xff);
    p.reaction = Color::rgb(0xf2, 0xf3, 0xf5);
    p.reaction_me = Color::rgb(0xdf, 0xe3, 0xff);
    p.shadow = Color::rgb(0x8a, 0x8f, 0x99);
    let mut t = Theme::new("Discord Light", false, p);
    t.metrics = builtin_themes_ref_metrics();
    t.effects.glow = false;
    t.effects.gradient = false;
    out.push(t);

    // 1. Midnight — the default. Deep indigo, soft radii, glow on.
    let mut t = Theme::new("Midnight", true, Palette::default());
    t.author = "nexus".into();
    t.metrics.radius = 10.0;
    t.effects.glow = true;
    out.push(t);

    // 2. Graphite — neutral dark, tighter, no glow, squared corners.
    let mut p = Palette::default();
    p.bg = Color::rgb(0x12, 0x12, 0x13);
    p.bg_panel = Color::rgb(0x18, 0x18, 0x1a);
    p.bg_elevated = Color::rgb(0x22, 0x22, 0x25);
    p.bg_input = Color::rgb(0x1c, 0x1c, 0x1f);
    p.hover = Color::rgb(0x2a, 0x2a, 0x2e);
    p.active = Color::rgb(0x35, 0x35, 0x3a);
    p.border = Color::rgb(0x2c, 0x2c, 0x31);
    p.text = Color::rgb(0xed, 0xed, 0xef);
    p.text_muted = Color::rgb(0xa0, 0xa0, 0xa8);
    p.text_faint = Color::rgb(0x6a, 0x6a, 0x72);
    p.accent = Color::rgb(0xd6, 0xd6, 0xdc);
    p.accent_hover = Color::rgb(0xf0, 0xf0, 0xf4);
    p.on_accent = Color::rgb(0x11, 0x11, 0x12);
    p.mention_bg = Color::rgb(0x3a, 0x3a, 0x40);
    p.selection = Color::rgb(0x3c, 0x3c, 0x44);
    let mut t = Theme::new("Graphite", true, p);
    t.metrics.radius = 4.0;
    t.metrics.radius_small = 3.0;
    t.metrics.spacing = 6.0;
    t.effects.glow = false;
    t.effects.gradient = false;
    out.push(t);

    // 3. Terminal — brutalist monospace, sharp corners, CRT green.
    let mut p = Palette::default();
    p.bg = Color::rgb(0x05, 0x0a, 0x06);
    p.bg_panel = Color::rgb(0x06, 0x0d, 0x07);
    p.bg_elevated = Color::rgb(0x0b, 0x16, 0x0c);
    p.bg_input = Color::rgb(0x04, 0x09, 0x05);
    p.hover = Color::rgb(0x10, 0x22, 0x12);
    p.active = Color::rgb(0x16, 0x2e, 0x18);
    p.border = Color::rgb(0x1d, 0x3d, 0x20);
    p.text = Color::rgb(0x9d, 0xf7, 0xa8);
    p.text_muted = Color::rgb(0x5f, 0xac, 0x69);
    p.text_faint = Color::rgb(0x38, 0x6b, 0x3f);
    p.accent = Color::rgb(0x45, 0xff, 0x6c);
    p.accent_hover = Color::rgb(0x7d, 0xff, 0x9b);
    p.on_accent = Color::rgb(0x02, 0x08, 0x03);
    p.link = Color::rgb(0x62, 0xd8, 0xff);
    p.danger = Color::rgb(0xff, 0x5f, 0x56);
    p.success = Color::rgb(0x45, 0xff, 0x6c);
    p.mention_bg = Color::rgb(0x14, 0x33, 0x18);
    p.selection = Color::rgb(0x1b, 0x4a, 0x24);
    let mut t = Theme::new("Terminal", true, p);
    t.metrics.radius = 0.0;
    t.metrics.radius_small = 0.0;
    t.metrics.font_body = 13.5;
    t.metrics.message_gap = 4.0;
    t.effects.shadows = false;
    t.effects.glow = false;
    t.effects.gradient = false;
    out.push(t);

    // 4. Glacier — cool light theme with crisp blue accents.
    let mut p = Palette::default();
    p.bg = Color::rgb(0xf7, 0xf9, 0xfc);
    p.bg_panel = Color::rgb(0xef, 0xf3, 0xf9);
    p.bg_elevated = Color::rgb(0xff, 0xff, 0xff);
    p.bg_input = Color::rgb(0xff, 0xff, 0xff);
    p.hover = Color::rgb(0xe3, 0xea, 0xf5);
    p.active = Color::rgb(0xd3, 0xdf, 0xf0);
    p.border = Color::rgb(0xd6, 0xdf, 0xea);
    p.text = Color::rgb(0x1c, 0x25, 0x33);
    p.text_muted = Color::rgb(0x54, 0x64, 0x78);
    p.text_faint = Color::rgb(0x8b, 0x99, 0xab);
    p.accent = Color::rgb(0x1f, 0x6f, 0xe0);
    p.accent_hover = Color::rgb(0x3d, 0x86, 0xf0);
    p.on_accent = Color::rgb(0xff, 0xff, 0xff);
    p.link = Color::rgb(0x14, 0x5c, 0xc4);
    p.mention_bg = Color::rgb(0xdd, 0xe8, 0xfa);
    p.selection = Color::rgb(0xc9, 0xdd, 0xf7);
    p.shadow = Color::rgb(0x9a, 0xac, 0xc4);
    let mut t = Theme::new("Glacier", false, p);
    t.metrics.radius = 12.0;
    t.effects.shadows = true;
    out.push(t);

    // 5. Sakura — warm paper light theme, generous spacing.
    let mut p = Palette::default();
    p.bg = Color::rgb(0xfd, 0xf7, 0xf5);
    p.bg_panel = Color::rgb(0xf7, 0xee, 0xec);
    p.bg_elevated = Color::rgb(0xff, 0xfd, 0xfc);
    p.bg_input = Color::rgb(0xff, 0xff, 0xff);
    p.hover = Color::rgb(0xf6, 0xe4, 0xe6);
    p.active = Color::rgb(0xef, 0xd3, 0xd8);
    p.border = Color::rgb(0xe8, 0xd5, 0xd6);
    p.text = Color::rgb(0x2f, 0x22, 0x26);
    p.text_muted = Color::rgb(0x6d, 0x5a, 0x60);
    p.text_faint = Color::rgb(0x9c, 0x8b, 0x90);
    p.accent = Color::rgb(0xd6, 0x4a, 0x72);
    p.accent_hover = Color::rgb(0xe6, 0x62, 0x88);
    p.on_accent = Color::rgb(0xff, 0xf8, 0xf9);
    p.link = Color::rgb(0xb8, 0x3a, 0x5e);
    p.success = Color::rgb(0x2f, 0x9d, 0x6b);
    p.mention_bg = Color::rgb(0xf6, 0xdd, 0xe4);
    p.selection = Color::rgb(0xf2, 0xcd, 0xd8);
    p.shadow = Color::rgb(0xc9, 0xae, 0xb3);
    let mut t = Theme::new("Sakura", false, p);
    t.metrics.radius = 16.0;
    t.metrics.spacing = 10.0;
    t.metrics.message_gap = 12.0;
    out.push(t);

    // 6. Amber — dark warm theme, orange accents, high contrast.
    let mut p = Palette::default();
    p.bg = Color::rgb(0x1a, 0x14, 0x10);
    p.bg_panel = Color::rgb(0x14, 0x10, 0x0d);
    p.bg_elevated = Color::rgb(0x26, 0x1d, 0x17);
    p.bg_input = Color::rgb(0x20, 0x19, 0x14);
    p.hover = Color::rgb(0x32, 0x25, 0x1c);
    p.active = Color::rgb(0x40, 0x2f, 0x22);
    p.border = Color::rgb(0x38, 0x2a, 0x20);
    p.text = Color::rgb(0xf6, 0xea, 0xdd);
    p.text_muted = Color::rgb(0xbf, 0xa8, 0x92);
    p.text_faint = Color::rgb(0x85, 0x71, 0x60);
    p.accent = Color::rgb(0xf5, 0x9d, 0x3d);
    p.accent_hover = Color::rgb(0xff, 0xb4, 0x63);
    p.on_accent = Color::rgb(0x1a, 0x11, 0x07);
    p.link = Color::rgb(0xff, 0xc4, 0x7a);
    p.mention_bg = Color::rgb(0x4a, 0x33, 0x1e);
    p.selection = Color::rgb(0x5a, 0x3d, 0x20);
    p.success = Color::rgb(0x9e, 0xd1, 0x6a);
    let mut t = Theme::new("Amber", true, p);
    t.metrics.radius = 8.0;
    t.effects.glow = true;
    out.push(t);

    // Invariant: every theme in memory is normalised, so
    // `from_toml(to_toml(t)) == t` holds for anything we hand out.
    for theme in &mut out {
        theme.normalise();
    }

    // Every theme ships Discord's layout; themes differ in colour, and the
    // metrics stay editable per theme in the client settings.
    for theme in &mut out {
        let custom = theme.name != "Discord Dark" && theme.name != "Discord Light";
        if custom {
            let keep = theme.metrics.clone();
            theme.metrics = builtin_themes_ref_metrics();
            // Preserve an explicitly sharper or rounder feel.
            theme.metrics.radius = keep.radius.clamp(0.0, 16.0);
            theme.metrics.radius_small = keep.radius_small.clamp(0.0, 10.0);
        }
    }

    out
}

/// Discord's layout metrics, shared by the reference themes.
#[allow(clippy::field_reassign_with_default)]
fn builtin_themes_ref_metrics() -> Metrics {
    let mut m = Metrics::default();
    m.radius = 8.0;
    m.radius_small = 4.0;
    m.border_width = 0.0;
    m.padding = 12.0;
    m.row_height = 32.0;
    m.font_body = 16.0;
    m.font_small = 12.0;
    m.font_heading = 16.0;
    m.font_title = 20.0;
    m.avatar = 40.0;
    m.rail_width = 72.0;
    m.sidebar_width = 240.0;
    m.member_width = 240.0;
    m.message_gap = 0.0;
    m.channel_row = 32.0;
    m.category_gap = 16.0;
    m.header_height = 48.0;
    m.user_panel_height = 52.0;
    m.avatar_message = 40.0;
    m.rail_icon = 48.0;
    m.rail_gap = 8.0;
    m.radius_channel = 4.0;
    m.radius_modal = 8.0;
    m.padding_chat = 16.0;
    m.font_channel = 16.0;
    m.message_line = 1.375;
    m
}

/// Owns every loaded theme and keeps them in sync with the theme directory.
pub struct ThemeManager {
    pub themes: Vec<Theme>,
    pub active: usize,
    pub dir: PathBuf,
    /// Name -> mtime of the last load, for hot reload.
    mtimes: std::collections::HashMap<String, SystemTime>,
    pub last_reload: SystemTime,
}

impl ThemeManager {
    pub fn new(dir: PathBuf) -> Self {
        let mut manager = ThemeManager {
            themes: builtin_themes(),
            active: 0,
            dir,
            mtimes: Default::default(),
            last_reload: SystemTime::now(),
        };
        manager.ensure_dir();
        manager.write_builtins();
        manager.reload();
        manager
    }

    pub fn ensure_dir(&self) {
        let _ = std::fs::create_dir_all(&self.dir);
    }

    pub fn active_theme(&self) -> &Theme {
        &self.themes[self.active.min(self.themes.len().saturating_sub(1))]
    }

    pub fn active_theme_mut(&mut self) -> &mut Theme {
        let idx = self.active.min(self.themes.len().saturating_sub(1));
        &mut self.themes[idx]
    }

    pub fn select_by_name(&mut self, name: &str) {
        if let Some(idx) = self.themes.iter().position(|t| t.name == name) {
            self.active = idx;
        }
    }

    /// Write the built-in themes to disk once, so users have something to copy.
    pub fn write_builtins(&self) {
        for theme in builtin_themes() {
            let path = self.dir.join(format!("{}.toml", slug(&theme.name)));
            if !path.exists() {
                let _ = std::fs::write(&path, theme.to_toml());
            }
        }
    }

    /// Reload every `*.toml` in the theme directory. Returns how many changed.
    pub fn reload(&mut self) -> usize {
        if !self.dir.exists() {
            self.ensure_dir();
        }
        let mut changed = 0;
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return 0;
        };
        let mut seen: Vec<String> = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("toml") {
                continue;
            }
            let key = path.to_string_lossy().to_string();
            let mtime = entry.metadata().and_then(|m| m.modified()).ok();
            if let Some(prev) = self.mtimes.get(&key) {
                if Some(*prev) == mtime {
                    seen.push(key);
                    continue;
                }
            }
            match std::fs::read_to_string(&path)
                .map_err(|e| e.to_string())
                .and_then(|s| Theme::from_toml(&s))
            {
                Ok(mut theme) => {
                    theme.builtin = false;
                    if theme.name.trim().is_empty() {
                        theme.name = path
                            .file_stem()
                            .map(|s| s.to_string_lossy().to_string())
                            .unwrap_or_else(|| "unnamed".into());
                    }
                    // Replace a theme with the same name, otherwise append.
                    match self.themes.iter().position(|t| t.name == theme.name) {
                        Some(idx) => {
                            let active_name = self.themes[self.active].name.clone();
                            self.themes[idx] = theme;
                            if let Some(i) = self.themes.iter().position(|t| t.name == active_name)
                            {
                                self.active = i;
                            }
                        }
                        None => self.themes.push(theme),
                    }
                    changed += 1;
                }
                Err(e) => {
                    tracing::warn!(path = %path.display(), %e, "failed to load theme");
                }
            }
            if let Some(m) = mtime {
                self.mtimes.insert(key.clone(), m);
            }
            seen.push(key);
        }
        self.mtimes.retain(|k, _| seen.iter().any(|s| s == k));
        self.last_reload = SystemTime::now();
        changed
    }

    /// Save the active theme back to its file.
    pub fn save_active(&self) -> std::io::Result<PathBuf> {
        self.ensure_dir();
        let theme = self.active_theme();
        let path = self.dir.join(format!("{}.toml", slug(&theme.name)));
        std::fs::write(&path, theme.to_toml())?;
        Ok(path)
    }

    /// Duplicate the active theme under a new name and make it active.
    pub fn duplicate_active(&mut self, new_name: &str) -> std::io::Result<PathBuf> {
        let mut theme = self.active_theme().clone();
        theme.name = new_name.to_string();
        theme.builtin = false;
        theme.author = whoami();
        self.themes.push(theme.clone());
        self.active = self.themes.len() - 1;
        self.ensure_dir();
        let path = self.dir.join(format!("{}.toml", slug(&theme.name)));
        std::fs::write(&path, theme.to_toml())?;
        Ok(path)
    }

    pub fn delete_active(&mut self) -> Option<std::io::Result<()>> {
        let theme = self.active_theme().clone();
        if theme.builtin {
            return None;
        }
        let path = self.dir.join(format!("{}.toml", slug(&theme.name)));
        self.themes.remove(self.active);
        self.active = self.active.min(self.themes.len().saturating_sub(1));
        Some(std::fs::remove_file(path))
    }

    /// Import a theme TOML file into the theme directory and select it.
    pub fn import_from_path(&mut self, src: &Path) -> Result<String, String> {
        let content = std::fs::read_to_string(src).map_err(|e| e.to_string())?;
        let mut theme = Theme::from_toml(&content)?;
        theme.builtin = false;
        if theme.name.trim().is_empty() {
            theme.name = src
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "Imported".into());
        }
        self.ensure_dir();
        let dest = self.dir.join(format!("{}.toml", slug(&theme.name)));
        std::fs::write(&dest, theme.to_toml()).map_err(|e| e.to_string())?;
        let name = theme.name.clone();
        match self.themes.iter().position(|t| t.name == name) {
            Some(idx) => {
                self.themes[idx] = theme;
                self.active = idx;
            }
            None => {
                self.themes.push(theme);
                self.active = self.themes.len() - 1;
            }
        }
        Ok(name)
    }
}

/// WCAG 2.1 relative luminance contrast ratio between two colours (`1.0..=21.0`).
pub fn contrast_ratio(a: Color32, b: Color32) -> f32 {
    fn channel(c: u8) -> f32 {
        let s = c as f32 / 255.0;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    }
    fn lum(c: Color32) -> f32 {
        0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b())
    }
    let l1 = lum(a);
    let l2 = lum(b);
    let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    (hi + 0.05) / (lo + 0.05)
}

fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if (c.is_whitespace() || c == '-' || c == '_')
            && !out.ends_with('-')
            && !out.is_empty()
        {
            out.push('-');
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        let mut hash: u32 = 0x811c9dc5;
        for b in name.as_bytes() {
            hash ^= *b as u32;
            hash = hash.wrapping_mul(0x01000193);
        }
        format!("theme-{hash:08x}")
    } else {
        trimmed
    }
}

pub fn whoami() -> String {
    std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_else(|_| "you".into())
}

/// Where user themes are read from: `$NEXUS_THEME_DIR`, else `<config>/themes`.
pub fn theme_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("NEXUS_THEME_DIR") {
        return PathBuf::from(dir);
    }
    config_dir().join("themes")
}

pub fn config_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("NEXUS_CONFIG_DIR") {
        return PathBuf::from(dir);
    }
    let base = std::env::var("APPDATA")
        .or_else(|_| std::env::var("XDG_CONFIG_HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir());
    base.join("Nexus")
}

pub fn ensure_config_dir() -> PathBuf {
    let dir = config_dir();
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Load a theme from a path, for the `--theme path.toml` CLI flag.
pub fn load_theme_file(path: &Path) -> Result<Theme, String> {
    let src = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    Theme::from_toml(&src)
}

/// A lightweight HTTP-free preview of a theme, used in the picker.
pub fn theme_preview_list(themes: &[Theme]) -> Vec<(String, String, [Color32; 5])> {
    themes
        .iter()
        .map(|t| {
            (
                t.name.clone(),
                if t.dark {
                    "dark".to_string()
                } else {
                    "light".to_string()
                },
                t.swatches(),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtins_are_distinct() {
        let themes = builtin_themes();
        assert!(themes.len() >= 6);
        for (i, a) in themes.iter().enumerate() {
            for b in themes.iter().skip(i + 1) {
                assert_ne!(
                    a.palette.bg, b.palette.bg,
                    "{} and {} share a background",
                    a.name, b.name
                );
            }
        }
    }

    #[test]
    fn toml_roundtrip() {
        for theme in builtin_themes() {
            let text = theme.to_toml();
            let back = Theme::from_toml(&text).expect("parse");
            assert_eq!(back.palette, theme.palette, "{} palette", theme.name);
            assert_eq!(back.metrics, theme.metrics, "{} metrics", theme.name);
            assert_eq!(back.effects, theme.effects, "{} effects", theme.name);
        }
    }

    #[test]
    fn normalise_is_idempotent() {
        for theme in builtin_themes() {
            let mut once = theme.clone();
            once.normalise();
            let mut twice = once.clone();
            twice.normalise();
            assert_eq!(once.palette, twice.palette, "{} stays stable", theme.name);
        }
    }

    #[test]
    fn partial_toml_uses_defaults() {
        let t = Theme::from_toml(
            r##"
name = "Tiny"
dark = true
[palette]
accent = "#ff0000"
"##,
        )
        .expect("parse");
        assert_eq!(t.palette.accent, Color::rgb(255, 0, 0));
        assert_eq!(t.palette.bg, Palette::default().bg);
        assert_eq!(t.metrics.radius, Metrics::default().radius);
    }

    #[test]
    fn colour_formats() {
        assert_eq!(
            parse_hex("#1a1b26"),
            Some(Color32::from_rgb(0x1a, 0x1b, 0x26))
        );
        assert_eq!(
            parse_hex("1a1b26"),
            Some(Color32::from_rgb(0x1a, 0x1b, 0x26))
        );
        assert_eq!(parse_hex("#fff"), Some(Color32::from_rgb(255, 255, 255)));
        assert_eq!(Color::rgb(1, 2, 3).hex(), "#010203".to_string());
        assert!(parse_hex("zzz").is_none());
    }

    #[test]
    fn non_ascii_theme_names_produce_valid_slugs() {
        let s = slug("Ночная тема");
        assert!(s.starts_with("theme-"));
        assert!(!s.is_empty());
        assert_eq!(slug("Discord Dark"), "discord-dark");
    }

    #[test]
    fn writes_and_reloads_user_themes() {
        let dir = std::env::temp_dir().join(format!("nexus-themes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut manager = ThemeManager::new(dir.clone());
        let before = manager.themes.len();
        std::fs::write(
            dir.join("custom.toml"),
            "name = \"Custom\"\ndark = true\n[palette]\naccent = \"#123456\"\n",
        )
        .unwrap();
        manager.reload();
        assert!(manager.themes.len() > before);
        let custom = manager
            .themes
            .iter()
            .find(|t| t.name == "Custom")
            .expect("loaded");
        assert_eq!(custom.palette.accent, Color::rgb(0x12, 0x34, 0x56));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn builtins_meet_wcag_aa_contrast_and_schema_export_import() {
        for t in builtin_themes() {
            assert_eq!(t.schema_version, 1, "{} schema_version", t.name);
            let chat_cr = contrast_ratio(t.palette.text.0, t.palette.bg_chat.0);
            let panel_cr = contrast_ratio(t.palette.text.0, t.palette.bg_panel.0);
            assert!(
                chat_cr >= 4.5,
                "{} text/bg_chat contrast {:.2} < 4.5",
                t.name,
                chat_cr
            );
            assert!(
                panel_cr >= 4.5,
                "{} text/bg_panel contrast {:.2} < 4.5",
                t.name,
                panel_cr
            );
        }

        // Legacy TOML without schema_version still parses cleanly and gets v1 default.
        let legacy = Theme::from_toml("name = \"Legacy\"\ndark = true\n").unwrap();
        assert_eq!(legacy.schema_version, 1);

        // Export -> import roundtrip.
        let dir = std::env::temp_dir().join(format!("nexus-exp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let export_path = dir.join("exported.toml");
        let mut src_theme = builtin_themes()[0].clone();
        src_theme.name = "ExportedTest".into();
        src_theme.export_to_path(&export_path).unwrap();

        let mut mgr = ThemeManager::new(dir.join("themes"));
        let imported = mgr.import_from_path(&export_path).unwrap();
        assert_eq!(imported, "ExportedTest");
        assert_eq!(mgr.active_theme().name, "ExportedTest");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod reload_tests {
    use super::*;
    use std::thread::sleep;

    #[test]
    fn detects_an_edited_file() {
        let dir = std::env::temp_dir().join(format!("nexus-reload-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("live.toml");
        std::fs::write(&path, "name = \"Live\"\n[palette]\naccent = \"#111111\"\n").unwrap();

        let mut manager = ThemeManager::new(dir.clone());
        manager.select_by_name("Live");
        assert_eq!(
            manager.active_theme().palette.accent,
            Color::rgb(0x11, 0x11, 0x11)
        );

        sleep(std::time::Duration::from_millis(1100));
        std::fs::write(&path, "name = \"Live\"\n[palette]\naccent = \"#00ff00\"\n").unwrap();

        let changed = manager.reload();
        assert_eq!(changed, 1, "the edited theme should be reloaded");
        manager.select_by_name("Live");
        assert_eq!(
            manager.active_theme().palette.accent,
            Color::rgb(0x00, 0xff, 0x00),
            "reloaded palette should be visible"
        );
        // Calling reload again immediately when nothing changed returns 0.
        assert_eq!(manager.reload(), 0);
        // If directory is removed, reload recreates it cleanly without panicking.
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(manager.reload(), 0);
        assert!(dir.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
