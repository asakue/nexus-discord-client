//! Custom window chrome: Discord draws its own title bar instead of leaving the
//! Windows frame on screen. This module draws the bar, its window buttons, and
//! handles dragging, double-click maximise and edge resizing.

use crate::theme::Theme;
use crate::ui::{icons, Icon};
use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Pos2, Rect, Sense, Ui, Vec2, ViewportCommand,
};

pub const HEIGHT: f32 = 28.0;
const BUTTON_W: f32 = 46.0;

#[derive(Default)]
pub struct ChromeAction {
    pub close: bool,
}

/// Draw the title bar. Returns whether the user asked to close the window.
pub fn titlebar(ui: &mut Ui, theme: &Theme) -> ChromeAction {
    let mut action = ChromeAction::default();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), HEIGHT), Sense::hover());
    let bar_color = if theme.dark {
        theme.palette.bg_rail.0
    } else {
        theme.palette.bg_sidebar.0
    };
    ui.painter()
        .rect_filled(rect, egui::CornerRadius::ZERO, bar_color);

    let maximized = ui.ctx().input(|i| i.viewport().maximized.unwrap_or(false));

    // ---- window buttons ----
    let mut x = rect.max.x;
    let mut button = |ui: &mut Ui, icon: Icon, danger: bool| -> bool {
        x -= BUTTON_W;
        let r = Rect::from_min_size(Pos2::new(x, rect.min.y), Vec2::new(BUTTON_W, HEIGHT));
        let resp = ui.interact(
            r,
            ui.scope_id().with("wbtn").with(icon as u8),
            Sense::click(),
        );
        let hovered = resp.hovered();
        if hovered {
            let bg = if danger {
                Color32::from_rgb(0xc4, 0x2b, 0x1c)
            } else {
                theme.overlay(0.09)
            };
            ui.painter().rect_filled(r, egui::CornerRadius::ZERO, bg);
        }
        let color = if hovered && danger {
            Color32::WHITE
        } else if hovered {
            theme.text_strong()
        } else {
            theme.palette.text_muted.0
        };
        icons::draw(
            ui.painter(),
            Rect::from_center_size(r.center(), Vec2::splat(13.0)),
            icon,
            color,
        );
        resp.clicked()
    };

    if button(ui, Icon::Close, true) {
        action.close = true;
    }
    if button(
        ui,
        if maximized {
            Icon::Restore
        } else {
            Icon::Maximize
        },
        false,
    ) {
        ui.ctx().send_viewport_cmd(if maximized {
            ViewportCommand::Maximized(false)
        } else {
            ViewportCommand::Maximized(true)
        });
    }
    let minimize_rect = Rect::from_min_size(
        Pos2::new(x - BUTTON_W, rect.min.y),
        Vec2::new(BUTTON_W, HEIGHT),
    );
    let min_resp = ui.interact(
        minimize_rect,
        ui.scope_id().with("wbtn-min"),
        Sense::click(),
    );
    if min_resp.hovered() {
        ui.painter()
            .rect_filled(minimize_rect, egui::CornerRadius::ZERO, theme.overlay(0.09));
    }
    let line_color = if min_resp.hovered() {
        theme.text_strong()
    } else {
        theme.palette.text_muted.0
    };
    icons::draw(
        ui.painter(),
        Rect::from_center_size(minimize_rect.center(), Vec2::splat(13.0)),
        Icon::Minimize,
        line_color,
    );
    if min_resp.clicked() {
        ui.ctx().send_viewport_cmd(ViewportCommand::Minimized(true));
    }
    x -= BUTTON_W;

    // ---- drag area (everything left of the buttons) ----
    let drag_rect = Rect::from_min_max(rect.min, Pos2::new(x, rect.max.y));
    let drag = ui.interact(
        drag_rect,
        ui.scope_id().with("titlebar-drag"),
        Sense::click_and_drag(),
    );
    if drag.drag_started() {
        ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
    }
    if drag.double_clicked() {
        ui.ctx().send_viewport_cmd(if maximized {
            ViewportCommand::Maximized(false)
        } else {
            ViewportCommand::Maximized(true)
        });
    }
    if drag.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::Default);
    }

    // A quiet wordmark, our one deliberate addition to the frame.
    ui.painter().text(
        Pos2::new(rect.min.x + 12.0, rect.center().y),
        Align2::LEFT_CENTER,
        "nexus",
        FontId::proportional(11.0),
        theme.palette.text_faint.alpha(0.75),
    );

    action
}

/// Resize the frameless window by dragging its edges.
pub fn edge_resize(ctx: &egui::Context) {
    let pointer = ctx.input(|i| i.pointer.press_origin().or(i.pointer.hover_pos()));
    let Some(pos) = pointer else {
        return;
    };
    let pressed = ctx.input(|i| i.pointer.any_pressed());
    let screen = ctx.content_rect();
    let band = 6.0;

    let left = pos.x <= screen.min.x + band;
    let right = pos.x >= screen.max.x - band;
    let top = pos.y <= screen.min.y + band;
    let bottom = pos.y >= screen.max.y - band;

    let direction = match (left, right, top, bottom) {
        (true, _, true, _) => Some(egui::ResizeDirection::NorthWest),
        (_, true, true, _) => Some(egui::ResizeDirection::NorthEast),
        (true, _, _, true) => Some(egui::ResizeDirection::SouthWest),
        (_, true, _, true) => Some(egui::ResizeDirection::SouthEast),
        (true, _, _, _) => Some(egui::ResizeDirection::West),
        (_, true, _, _) => Some(egui::ResizeDirection::East),
        (_, _, true, _) => Some(egui::ResizeDirection::North),
        (_, _, _, true) => Some(egui::ResizeDirection::South),
        _ => None,
    };

    if let Some(direction) = direction {
        let cursor = match direction {
            egui::ResizeDirection::NorthWest | egui::ResizeDirection::SouthEast => {
                CursorIcon::ResizeNwSe
            }
            egui::ResizeDirection::NorthEast | egui::ResizeDirection::SouthWest => {
                CursorIcon::ResizeNeSw
            }
            egui::ResizeDirection::East | egui::ResizeDirection::West => {
                CursorIcon::ResizeHorizontal
            }
            _ => CursorIcon::ResizeVertical,
        };
        ctx.set_cursor_icon(cursor);
        if pressed {
            ctx.send_viewport_cmd(ViewportCommand::BeginResize(direction));
        }
    }
}
