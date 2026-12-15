//! Hand-drawn vector icons in Discord's 24×24 grid.
//!
//! The client must not depend on emoji fonts: colourful emoji glyphs are the
//! clearest tell that an interface is not the real thing. Every icon here is a
//! stroked path, so it inherits the token colours and stays crisp at any scale.

use eframe::egui::{
    self, Color32, CornerRadius, Pos2, Rect, Response, Sense, Shape, Stroke, Ui, Vec2,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    /// Text channel octothorpe.
    Hash,
    /// Voice channel speaker.
    Speaker,
    Mic,
    MicOff,
    Headphones,
    HeadphonesOff,
    Gear,
    Plus,
    Compass,
    Smile,
    AddReaction,
    Gift,
    Gif,
    Sticker,
    Reply,
    More,
    Search,
    Inbox,
    Help,
    Pin,
    Bell,
    Thread,
    Members,
    Friends,
    Close,
    ChevronRight,
    ChevronDown,
    Video,
    Screen,
    Hangup,
    Download,
    Check,
    Megaphone,
    Stage,
    /// Window chrome.
    Minimize,
    Maximize,
    Restore,
    /// The Nexus mark used by the home tile.
    Logo,
}

/// A tiny pen that maps 24×24 icon coordinates onto a target rectangle.
struct Pen<'a> {
    painter: &'a egui::Painter,
    rect: Rect,
    s: f32,
    color: Color32,
    w: f32,
}

impl<'a> Pen<'a> {
    fn new(painter: &'a egui::Painter, rect: Rect, color: Color32) -> Self {
        let s = rect.width().min(rect.height()) / 24.0;
        let w = (rect.width() / 12.0).clamp(1.2, 2.2);
        Pen {
            painter,
            rect: Rect::from_center_size(rect.center(), Vec2::splat(s * 24.0)),
            s,
            color,
            w,
        }
    }

    fn pos(&self, x: f32, y: f32) -> Pos2 {
        Pos2::new(self.rect.min.x + x * self.s, self.rect.min.y + y * self.s)
    }

    fn pts(&self, points: &[(f32, f32)]) -> Vec<Pos2> {
        points.iter().map(|(x, y)| self.pos(*x, *y)).collect()
    }

    fn stroke(&self, width: f32) -> Stroke {
        Stroke::new(width * self.w / 1.8, self.color)
    }

    fn line(&self, a: (f32, f32), b: (f32, f32)) {
        self.painter
            .line_segment([self.pos(a.0, a.1), self.pos(b.0, b.1)], self.stroke(1.8));
    }

    fn poly(&self, points: &[(f32, f32)]) {
        self.painter
            .add(Shape::line(self.pts(points), self.stroke(1.8)));
    }

    fn closed(&self, points: &[(f32, f32)]) {
        let mut pts = self.pts(points);
        if let Some(first) = pts.first().copied() {
            pts.push(first);
        }
        self.painter.add(Shape::line(pts, self.stroke(1.8)));
    }

    fn fill(&self, points: &[(f32, f32)]) {
        self.painter
            .add(Shape::convex_polygon(self.pts(points), self.color, Stroke::NONE));
    }

    fn circle(&self, c: (f32, f32), r: f32) {
        self.painter
            .circle_stroke(self.pos(c.0, c.1), r * self.s, self.stroke(1.8));
    }

    fn dot(&self, c: (f32, f32), r: f32) {
        self.painter
            .circle_filled(self.pos(c.0, c.1), r * self.s, self.color);
    }

    /// Arc in degrees, 0° pointing right, drawn clockwise on screen.
    fn arc(&self, c: (f32, f32), r: f32, from: f32, to: f32) {
        let steps = 18;
        let points: Vec<Pos2> = (0..=steps)
            .map(|i| {
                let t = from + (to - from) * i as f32 / steps as f32;
                let a = t.to_radians();
                Pos2::new(
                    self.rect.min.x + (c.0 + r * a.cos()) * self.s,
                    self.rect.min.y + (c.1 + r * a.sin()) * self.s,
                )
            })
            .collect();
        self.painter.add(Shape::line(points, self.stroke(1.8)));
    }

    fn rrect(&self, x: f32, y: f32, w: f32, h: f32, radius: f32) {
        let rect = Rect::from_min_size(self.pos(x, y), Vec2::new(w * self.s, h * self.s));
        self.painter.rect_stroke(
            rect,
            CornerRadius::same((radius * self.s) as u8),
            self.stroke(1.8),
            egui::StrokeKind::Inside,
        );
    }

    fn rrect_fill(&self, x: f32, y: f32, w: f32, h: f32, radius: f32) {
        let rect = Rect::from_min_size(self.pos(x, y), Vec2::new(w * self.s, h * self.s));
        self.painter
            .rect_filled(rect, CornerRadius::same((radius * self.s) as u8), self.color);
    }

    fn text(&self, text: &str, size: f32, font: eframe::egui::FontId) {
        self.painter
            .text(self.pos(12.0, 12.0), egui::Align2::CENTER_CENTER, text, font, self.color);
        let _ = size;
    }
}

/// Draw `icon` inside `rect` in `color`.
pub fn draw(painter: &egui::Painter, rect: Rect, icon: Icon, color: Color32) {
    let p = Pen::new(painter, rect, color);
    match icon {
        Icon::Hash => {
            p.line((9.0, 4.5), (7.6, 19.5));
            p.line((15.4, 4.5), (14.0, 19.5));
            p.line((4.8, 9.2), (19.2, 9.2));
            p.line((4.4, 14.8), (18.8, 14.8));
        }
        Icon::Speaker => {
            p.fill(&[
                (4.5, 9.2),
                (8.6, 9.2),
                (13.0, 4.8),
                (13.0, 19.2),
                (8.6, 14.8),
                (4.5, 14.8),
            ]);
            p.arc((13.0, 12.0), 4.6, -55.0, 55.0);
            p.arc((13.0, 12.0), 8.2, -55.0, 55.0);
        }
        Icon::Mic => {
            p.rrect(9.0, 3.6, 6.0, 10.4, 3.0);
            p.poly(&[(6.2, 11.4), (6.2, 12.4)]);
            p.arc((12.0, 12.2), 5.8, 0.0, 180.0);
            p.line((12.0, 18.0), (12.0, 20.6));
            p.line((8.6, 20.6), (15.4, 20.6));
        }
        Icon::MicOff => {
            p.rrect(9.0, 3.6, 6.0, 10.4, 3.0);
            p.arc((12.0, 12.2), 5.8, 0.0, 180.0);
            p.line((12.0, 18.0), (12.0, 20.6));
            p.line((8.6, 20.6), (15.4, 20.6));
            p.line((4.5, 20.0), (19.5, 4.0));
        }
        Icon::Headphones => {
            p.arc((12.0, 12.6), 8.2, 180.0, 360.0);
            p.rrect(3.8, 12.2, 4.2, 6.4, 1.8);
            p.rrect(16.0, 12.2, 4.2, 6.4, 1.8);
        }
        Icon::HeadphonesOff => {
            p.arc((12.0, 12.6), 8.2, 180.0, 360.0);
            p.rrect(3.8, 12.2, 4.2, 6.4, 1.8);
            p.rrect(16.0, 12.2, 4.2, 6.4, 1.8);
            p.line((4.5, 20.0), (19.5, 4.0));
        }
        Icon::Gear => {
            p.circle((12.0, 12.0), 4.2);
            for i in 0..8 {
                let a = (i as f32) * 45.0_f32.to_radians();
                let inner = 6.4;
                let outer = 9.6;
                p.line(
                    (12.0 + a.cos() * inner, 12.0 + a.sin() * inner),
                    (12.0 + a.cos() * outer, 12.0 + a.sin() * outer),
                );
            }
        }
        Icon::Plus => {
            p.line((12.0, 5.0), (12.0, 19.0));
            p.line((5.0, 12.0), (19.0, 12.0));
        }
        Icon::Compass => {
            p.circle((12.0, 12.0), 8.6);
            p.fill(&[(12.0, 5.2), (14.2, 9.8), (12.0, 12.0), (9.8, 9.8)]);
            p.fill(&[(12.0, 18.8), (14.2, 14.2), (12.0, 12.0), (9.8, 14.2)]);
        }
        Icon::Smile => {
            p.circle((12.0, 12.0), 8.6);
            p.dot((9.0, 10.0), 1.15);
            p.dot((15.0, 10.0), 1.15);
            p.arc((12.0, 12.6), 4.6, 20.0, 160.0);
        }
        Icon::AddReaction => {
            p.circle((11.0, 12.6), 7.8);
            p.dot((8.4, 10.8), 1.05);
            p.dot((13.6, 10.8), 1.05);
            p.arc((11.0, 13.2), 4.0, 20.0, 160.0);
            p.line((18.4, 3.6), (18.4, 9.6));
            p.line((15.4, 6.6), (21.4, 6.6));
        }
        Icon::Gift => {
            p.rrect(4.4, 9.6, 15.2, 10.4, 1.4);
            p.rrect(3.4, 6.6, 17.2, 3.4, 1.2);
            p.line((12.0, 6.6), (12.0, 20.0));
            p.arc((9.6, 4.6), 2.5, 20.0, 200.0);
            p.arc((14.4, 4.6), 2.5, 340.0, 160.0);
        }
        Icon::Gif => {
            p.rrect(2.8, 6.0, 18.4, 12.0, 2.4);
            p.painter.text(
                p.pos(12.0, 12.0),
                egui::Align2::CENTER_CENTER,
                "GIF",
                eframe::egui::FontId::proportional(7.5 * p.s),
                color,
            );
        }
        Icon::Sticker => {
            p.poly(&[
                (4.4, 6.4),
                (4.4, 17.6),
                (6.4, 19.6),
                (16.2, 19.6),
                (19.6, 16.2),
                (19.6, 6.4),
                (17.6, 4.4),
                (6.4, 4.4),
                (4.4, 6.4),
            ]);
            p.line((16.2, 19.6), (16.2, 16.2));
            p.line((16.2, 16.2), (19.6, 16.2));
            p.dot((9.0, 10.4), 1.0);
            p.dot((14.4, 10.4), 1.0);
            p.arc((11.7, 12.8), 3.2, 25.0, 155.0);
        }
        Icon::Reply => {
            p.poly(&[
                (9.0, 6.4),
                (4.2, 10.6),
                (9.0, 14.8),
            ]);
            p.poly(&[(4.2, 10.6), (14.6, 10.6)]);
            p.arc((15.0, 14.4), 4.0, 270.0, 360.0);
            p.poly(&[(19.0, 14.4), (19.0, 18.0)]);
        }
        Icon::More => {
            p.dot((6.0, 12.0), 1.5);
            p.dot((12.0, 12.0), 1.5);
            p.dot((18.0, 12.0), 1.5);
        }
        Icon::Search => {
            p.circle((10.8, 10.8), 6.4);
            p.line((15.6, 15.6), (19.6, 19.6));
        }
        Icon::Inbox => {
            p.poly(&[(4.2, 13.0), (4.2, 17.4), (19.8, 17.4), (19.8, 13.0)]);
            p.line((12.0, 4.6), (12.0, 13.4));
            p.poly(&[(8.8, 10.2), (12.0, 13.4), (15.2, 10.2)]);
        }
        Icon::Help => {
            p.circle((12.0, 12.0), 8.6);
            p.arc((12.0, 9.4), 3.2, 200.0, 400.0);
            p.line((12.0, 12.6), (12.0, 13.6));
            p.dot((12.0, 16.6), 1.2);
        }
        Icon::Pin => {
            p.line((6.6, 7.0), (17.4, 7.0));
            p.line((12.0, 7.0), (12.0, 13.4));
            p.poly(&[(9.0, 13.4), (15.0, 13.4), (12.0, 18.4), (9.0, 13.4)]);
        }
        Icon::Bell => {
            p.poly(&[
                (6.2, 16.2),
                (6.2, 11.0),
                (7.6, 8.0),
                (10.0, 6.0),
                (14.0, 6.0),
                (16.4, 8.0),
                (17.8, 11.0),
                (17.8, 16.2),
            ]);
            p.line((5.0, 16.2), (19.0, 16.2));
            p.arc((12.0, 17.6), 2.2, 0.0, 180.0);
        }
        Icon::Thread => {
            p.poly(&[
                (4.6, 8.4),
                (4.6, 6.4),
                (6.6, 4.4),
                (19.4, 4.4),
                (19.4, 14.4),
                (17.4, 16.4),
                (11.0, 16.4),
            ]);
            p.poly(&[(11.0, 16.4), (7.2, 19.6), (7.2, 16.4)]);
            p.line((8.4, 8.4), (15.6, 8.4));
            p.line((8.4, 12.0), (13.2, 12.0));
        }
        Icon::Members => {
            p.circle((9.4, 9.0), 3.4);
            p.arc((9.4, 18.6), 5.6, 190.0, 350.0);
            p.arc((16.6, 9.4), 2.8, 250.0, 400.0);
            p.arc((17.0, 17.6), 4.2, 200.0, 340.0);
        }
        Icon::Friends => {
            p.circle((9.0, 8.6), 3.2);
            p.arc((9.0, 18.0), 5.2, 190.0, 350.0);
            p.arc((16.2, 9.6), 2.6, 260.0, 400.0);
            p.arc((16.6, 17.4), 4.0, 200.0, 340.0);
        }
        Icon::Close => {
            p.line((6.0, 6.0), (18.0, 18.0));
            p.line((18.0, 6.0), (6.0, 18.0));
        }
        Icon::ChevronRight => {
            p.poly(&[(9.4, 5.4), (15.6, 12.0), (9.4, 18.6)]);
        }
        Icon::ChevronDown => {
            p.poly(&[(5.4, 9.4), (12.0, 15.6), (18.6, 9.4)]);
        }
        Icon::Video => {
            p.rrect(3.0, 6.6, 12.6, 10.8, 2.2);
            p.fill(&[(15.6, 12.0), (20.8, 8.4), (20.8, 15.6)]);
        }
        Icon::Screen => {
            p.rrect(3.4, 5.4, 17.2, 11.2, 1.8);
            p.line((12.0, 16.6), (12.0, 19.6));
            p.line((8.4, 19.6), (15.6, 19.6));
        }
        Icon::Hangup => {
            p.arc((12.0, 16.0), 6.4, 200.0, 340.0);
            p.rrect(3.4, 11.6, 4.0, 4.4, 1.6);
            p.rrect(16.6, 11.6, 4.0, 4.4, 1.6);
            p.line((6.0, 5.4), (18.0, 17.4));
        }
        Icon::Download => {
            p.line((12.0, 4.6), (12.0, 14.4));
            p.poly(&[(7.8, 10.4), (12.0, 14.6), (16.2, 10.4)]);
            p.poly(&[(4.4, 16.4), (4.4, 19.4), (19.6, 19.4), (19.6, 16.4)]);
        }
        Icon::Check => {
            p.poly(&[(5.0, 12.4), (9.8, 17.2), (19.0, 6.8)]);
        }
        Icon::Megaphone => {
            p.fill(&[(4.4, 9.0), (14.6, 4.2), (14.6, 19.8), (4.4, 15.0)]);
            p.line((17.6, 8.4), (20.4, 7.2));
            p.line((17.6, 12.0), (21.0, 12.0));
            p.line((17.6, 15.6), (20.4, 16.8));
        }
        Icon::Stage => {
            p.poly(&[(4.2, 19.4), (19.8, 19.4)]);
            p.circle((12.0, 7.4), 2.8);
            p.poly(&[(7.0, 19.4), (7.0, 14.0), (12.0, 11.6), (17.0, 14.0), (17.0, 19.4)]);
        }
        Icon::Minimize => {
            p.line((5.0, 12.0), (19.0, 12.0));
        }
        Icon::Maximize => {
            p.rrect(5.5, 5.5, 13.0, 13.0, 1.0);
        }
        Icon::Restore => {
            p.rrect(4.0, 7.6, 12.4, 12.4, 1.0);
            p.poly(&[(17.0, 7.6), (20.0, 7.6), (20.0, 16.4)]);
        }
        Icon::Logo => {
            // A geometric N: two stems and a diagonal, set on a squircle.
            p.rrect(3.2, 3.2, 17.6, 17.6, 5.4);
            p.line((8.6, 17.2), (8.6, 6.8));
            p.line((8.6, 6.8), (15.4, 17.2));
            p.line((15.4, 17.2), (15.4, 6.8));
        }
    }
}

/// A square icon button with Discord's hover wash.
pub fn button(
    ui: &mut Ui,
    theme: &crate::theme::Theme,
    icon: Icon,
    size: f32,
    active: bool,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    let hovered = response.hovered();
    if hovered || active {
        let bg = if active {
            theme.palette.active.0
        } else {
            theme.overlay(0.08)
        };
        ui.painter()
            .rect_filled(rect.shrink(2.0), theme.radius(4.0), bg);
    }
    let color = if hovered || active {
        theme.text_strong()
    } else {
        theme.palette.text_muted.0
    };
    draw(ui.painter(), rect.shrink(size * 0.22), icon, color);
    response
}

/// Icon drawn without a button frame, for use inside custom rows.
pub fn plain(ui: &Ui, rect: Rect, icon: Icon, color: Color32) {
    draw(ui.painter(), rect, icon, color);
}
