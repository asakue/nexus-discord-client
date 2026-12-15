//! Shared widgets for the Discord-style layout: fonts, avatars, presence dots,
//! glyphs that egui's default font does not carry, and small icon buttons.

pub mod chat;
pub mod customize;
pub mod editors;
pub mod icons;
pub mod images;
pub mod members;
pub mod rail;
pub mod settings;
pub mod titlebar;
pub mod sidebar;
pub mod userpanel;

pub use icons::Icon;

use crate::theme::Theme;
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Pos2,
    Rect, Response, RichText, Sense, Stroke, Ui, Vec2,
};

/// Family name of the semi-bold face (Segoe UI Semibold on Windows).
pub const BOLD_FONT: &str = "nexus-bold";

/// Load a Discord-like interface face. Falls back to egui's bundled font when
/// the system has no Segoe UI, so the client still starts on bare installs.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let mut loaded = false;

    let candidates: [(&str, &[&str]); 2] = [
        (
            "Segoe UI",
            &["C:/Windows/Fonts/segoeui.ttf", "C:/Windows/Fonts/segoeuil.ttf"],
        ),
        (
            "Segoe UI Semibold",
            &["C:/Windows/Fonts/seguisb.ttf", "C:/Windows/Fonts/segoeuib.ttf"],
        ),
    ];

    let mut names: Vec<Option<String>> = Vec::new();
    for (family, paths) in candidates {
        let mut got = None;
        for path in paths {
            if let Ok(bytes) = std::fs::read(path) {
                let key = format!("{family}#{}", path);
                fonts
                    .font_data
                    .insert(key.clone(), FontData::from_owned(bytes).into());
                got = Some(key);
                loaded = true;
                break;
            }
        }
        names.push(got);
    }

    if !loaded {
        // Still register the bold family with the bundled faces, otherwise
        // FontFamily::Name("nexus-bold") resolves to nothing and panics.
        let fallback = fonts
            .families
            .get(&FontFamily::Proportional)
            .cloned()
            .unwrap_or_default();
        fonts
            .families
            .insert(FontFamily::Name(BOLD_FONT.into()), fallback);
        ctx.set_fonts(fonts);
        return;
    }

    if let Some(regular) = &names[0] {
        let list = fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default();
        list.insert(0, regular.clone());
    }
    let bold = names[1].clone().or_else(|| names[0].clone());
    if let Some(bold) = bold {
        let mut list = vec![bold];
        if let Some(regular) = &names[0] {
            list.push(regular.clone());
        }
        // Keep the emoji fallbacks that egui ships with.
        if let Some(defaults) = fonts.families.get(&FontFamily::Proportional) {
            for name in defaults.iter().skip(1) {
                if !list.contains(name) {
                    list.push(name.clone());
                }
            }
        }
        fonts
            .families
            .insert(FontFamily::Name(BOLD_FONT.into()), list);
    }

    ctx.set_fonts(fonts);
}

/// Semi-bold face at `size`, used for names, headers and channel titles.
pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(BOLD_FONT.into()))
}

/// Presence of a user. Discord sends presences over the gateway; this client
/// shows everyone as online, except accounts we know we cannot see.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Online,
    Idle,
    Dnd,
    Offline,
}

impl Status {
    pub fn color(self, theme: &Theme) -> Color32 {
        let p = &theme.palette;
        match self {
            Status::Online => p.status_online.0,
            Status::Idle => p.status_idle.0,
            Status::Dnd => p.status_dnd.0,
            Status::Offline => p.status_offline.0,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Status::Online => "Online",
            Status::Idle => "Idle",
            Status::Dnd => "Do Not Disturb",
            Status::Offline => "Offline",
        }
    }
}

/// A two-letter monogram for avatar placeholders.
pub fn initials(name: &str) -> String {
    let mut out = String::new();
    for word in name.split([' ', '.', '_', '-']) {
        if let Some(ch) = word.chars().next() {
            if ch.is_alphanumeric() {
                out.extend(ch.to_uppercase());
                if out.chars().count() == 2 {
                    break;
                }
            }
        }
    }
    if out.is_empty() {
        "?".to_string()
    } else {
        out
    }
}

/// Colour for an avatar without an image, stable per name.
pub fn name_color(name: &str) -> Color32 {
    let mut h: u32 = 2166136261;
    for b in name.as_bytes() {
        h ^= *b as u32;
        h = h.wrapping_mul(16777619);
    }
    const BASE: [(u8, u8, u8); 7] = [
        (0x58, 0x65, 0xf2),
        (0x3b, 0xa5, 0x5d),
        (0xf0, 0xa1, 0x3e),
        (0xe0, 0x4f, 0x67),
        (0x9b, 0x59, 0xe3),
        (0x2f, 0xa8, 0xc9),
        (0xc2, 0x7a, 0x3d),
    ];
    let c = BASE[(h as usize) % BASE.len()];
    Color32::from_rgb(c.0, c.1, c.2)
}

/// Draw a round avatar: the real CDN image when it has arrived, initials
/// otherwise (the same fallback Discord uses).
pub fn face(ui: &mut Ui, rect: Rect, name: &str, color: Color32, url: Option<&str>) {
    if let Some(url) = url {
        if let Some(texture) = images::texture(ui.ctx(), url) {
            let radius = (rect.width() * 0.5) as u8;
            ui.put(
                rect,
                egui::Image::new(&texture)
                    .corner_radius(CornerRadius::same(radius))
                    .fit_to_exact_size(rect.size()),
            );
            return;
        }
    }
    ui.painter()
        .circle_filled(rect.center(), rect.width() * 0.5, color);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        initials(name),
        bold(rect.width() * 0.36),
        Color32::WHITE,
    );
}

/// Square avatar for a server icon: image when available, initials otherwise.
pub fn guild_face(ui: &mut Ui, rect: Rect, name: &str, color: Color32, url: Option<&str>, radius: f32) {
    if let Some(url) = url {
        if let Some(texture) = images::texture(ui.ctx(), url) {
            ui.put(
                rect,
                egui::Image::new(&texture)
                    .corner_radius(CornerRadius::same(radius as u8))
                    .fit_to_exact_size(rect.size()),
            );
            return;
        }
    }
    ui.painter()
        .rect_filled(rect, CornerRadius::same(radius as u8), color);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        initials(name),
        bold(rect.width() * 0.32),
        Color32::WHITE,
    );
}

/// Round avatar with optional presence badge. Returns the response of the
/// whole avatar square so callers can attach a tooltip or a click.
pub fn avatar(
    ui: &mut Ui,
    name: &str,
    color: Color32,
    size: f32,
    status: Option<Status>,
    theme: &Theme,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    let painter = ui.painter();
    painter.circle_filled(rect.center(), size * 0.5, color);
    let text = initials(name);
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        bold(size * 0.38),
        Color32::WHITE,
    );
    if let Some(status) = status {
        let r = size * 0.29;
        let center = Pos2::new(rect.max.x - r * 0.85, rect.max.y - r * 0.85);
        let ring = if theme.dark {
            theme.palette.bg_sidebar.0
        } else {
            theme.palette.bg_sidebar.0
        };
        painter.circle_filled(center, r + 2.5, ring);
        painter.circle_filled(center, r, status.color(theme));
        if status == Status::Idle {
            // The last quarter of the circle is cut out, like Discord's moon.
            painter.circle_filled(
                Pos2::new(center.x + r * 0.55, center.y - r * 0.55),
                r * 0.72,
                ring,
            );
        }
        if status == Status::Dnd {
            let bar = Rect::from_center_size(center, Vec2::new(r * 1.15, r * 0.42));
            painter.rect_filled(bar, CornerRadius::same(2), ring);
        }
    }
    response
}

/// Draw Discord's octothorpe for a text channel.
pub fn hash_icon(painter: &egui::Painter, rect: Rect, color: Color32, stroke: f32) {
    let c = rect.center();
    let h = rect.height() * 0.62;
    let w = rect.width() * 0.46;
    let stroke = Stroke::new(stroke, color);
    for dx in [-w * 0.45, w * 0.45] {
        let x = c.x + dx;
        painter.line_segment(
            [
                Pos2::new(x - w * 0.16, c.y - h * 0.5),
                Pos2::new(x + w * 0.16, c.y + h * 0.5),
            ],
            stroke,
        );
    }
    for dy in [-h * 0.24, h * 0.24] {
        let y = c.y + dy;
        painter.line_segment(
            [
                Pos2::new(c.x - w * 0.62, y),
                Pos2::new(c.x + w * 0.62, y),
            ],
            stroke,
        );
    }
}

/// Speaker glyph for a voice channel.
pub fn speaker_icon(painter: &egui::Painter, rect: Rect, color: Color32, stroke: f32) {
    let c = rect.center();
    let s = rect.height();
    let stroke = Stroke::new(stroke, color);
    let body = [
        Pos2::new(c.x - s * 0.30, c.y - s * 0.13),
        Pos2::new(c.x - s * 0.14, c.y - s * 0.13),
        Pos2::new(c.x + s * 0.04, c.y - s * 0.30),
        Pos2::new(c.x + s * 0.04, c.y + s * 0.30),
        Pos2::new(c.x - s * 0.14, c.y + s * 0.13),
        Pos2::new(c.x - s * 0.30, c.y + s * 0.13),
    ];
    painter.add(egui::Shape::convex_polygon(
        body.to_vec(),
        color,
        Stroke::NONE,
    ));
    for (i, r) in [0.22f32, 0.34].iter().enumerate() {
        painter.add(egui::Shape::line(
            (0..=10)
                .map(|k| {
                    let a = -0.9 + 1.8 * k as f32 / 10.0;
                    Pos2::new(
                        c.x + s * 0.06 + a.cos() * s * r,
                        c.y + a.sin() * s * r,
                    )
                })
                .collect::<Vec<_>>(),
            Stroke::new(stroke.width * if i == 0 { 1.6 } else { 1.2 }, color),
        ));
    }
}

/// A chevron pointing down (open) or right (closed).
pub fn chevron(painter: &egui::Painter, center: Pos2, size: f32, color: Color32, open: bool) {
    let stroke = Stroke::new(1.8, color);
    let (dx, dy) = if open {
        (size, size * 0.5)
    } else {
        (size * 0.5, size)
    };
    let pts = if open {
        vec![
            Pos2::new(center.x - dx * 0.6, center.y - dy * 0.35),
            Pos2::new(center.x, center.y + dy * 0.45),
            Pos2::new(center.x + dx * 0.6, center.y - dy * 0.35),
        ]
    } else {
        vec![
            Pos2::new(center.x - dy * 0.35, center.y - dx * 0.6),
            Pos2::new(center.x + dy * 0.45, center.y),
            Pos2::new(center.x - dy * 0.35, center.y + dx * 0.6),
        ]
    };
    painter.add(egui::Shape::line(pts, stroke));
}

/// Square icon button with a hover wash, the way Discord's header tools behave.
pub fn icon_btn(
    ui: &mut Ui,
    glyph: &str,
    theme: &Theme,
    size: f32,
    active: bool,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    let hovered = response.hovered();
    if hovered || active {
        let bg = if active {
            theme.palette.active.0
        } else {
            theme.palette.hover.alpha(0.65)
        };
        ui.painter()
            .rect_filled(rect.shrink(2.0), CornerRadius::same(4), bg);
    }
    let color = if hovered || active {
        theme.palette.text.0
    } else {
        theme.palette.text_muted.0
    };
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        glyph,
        FontId::proportional(size * 0.48),
        color,
    );
    response
}

/// Small label in Discord's muted colour.
pub fn muted(text: impl Into<String>, size: f32, theme: &Theme) -> RichText {
    RichText::new(text.into())
        .size(size)
        .color(theme.palette.text_faint.0)
}

/// Bold section label used above channel groups and member groups.
pub fn section_label(text: &str, theme: &Theme) -> RichText {
    RichText::new(text.to_uppercase())
        .font(bold(theme.metrics.font_small))
        .color(theme.palette.text_faint.0)
}
