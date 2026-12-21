//! Bottom user panel: avatar with presence, name and handle, then the mic,
//! headset and settings buttons — plus the voice block above it.

use crate::chat;
use crate::theme::Theme;
use crate::ui::{icons, Icon, Status};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2,
};
use nexus_core::models::User;

#[derive(Default)]
pub struct UserPanelAction {
    pub toggle_mute: bool,
    pub toggle_deafen: bool,
    pub open_settings: bool,
    pub leave_voice: bool,
    pub voice_settings: bool,
    pub set_status: Option<String>,
}

/// The voice status block: connection state, channel, live RTT, E2EE status, and call controls.
#[allow(clippy::too_many_arguments)]
pub fn voice_block(
    ui: &mut Ui,
    theme: &Theme,
    channel: &str,
    guild: Option<&str>,
    ping_ms: u32,
    dave_active: bool,
    dave_version: u16,
    privacy_code: Option<&str>,
) -> UserPanelAction {
    let mut action = UserPanelAction::default();
    let full = ui.available_rect_before_wrap();
    ui.painter().rect_filled(
        full,
        CornerRadius::ZERO,
        theme
            .palette
            .bg_user_panel
            .lerp(crate::theme::Color(theme.text_strong()), 0.03),
    );
    ui.add_space(6.0);
    let (row, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 40.0), Sense::hover());
    let status_text = if dave_active {
        "Голос · E2EE"
    } else if dave_version > 0 {
        "Голос · DAVE..."
    } else {
        "Голос подключён"
    };
    let status_rect = Rect::from_min_size(
        Pos2::new(row.min.x + 10.0, row.min.y + 2.0),
        Vec2::new((row.width() - 108.0).max(60.0), 16.0),
    );
    let status_resp = ui.interact(
        status_rect,
        ui.scope_id().with("voice-status-badge"),
        Sense::hover(),
    );
    ui.painter().text(
        Pos2::new(row.min.x + 10.0, row.min.y + 10.0),
        Align2::LEFT_CENTER,
        status_text,
        crate::ui::bold(13.0),
        theme.palette.status_online.0,
    );
    if status_resp.hovered() {
        let tip = if dave_active {
            if let Some(code) = privacy_code {
                format!("DAVE v{dave_version} (MLS E2EE)\nКод конфиденциальности: {code}")
            } else {
                format!("DAVE v{dave_version} (MLS E2EE)")
            }
        } else if dave_version > 0 {
            format!("Согласование DAVE v{dave_version}...")
        } else {
            "Транспортное шифрование RTP (без E2EE DAVE)".to_string()
        };
        status_resp.on_hover_text(tip);
    }
    let painter = ui.painter();
    painter.text(
        Pos2::new(row.min.x + 10.0, row.min.y + 26.0),
        Align2::LEFT_CENTER,
        match guild {
            Some(g) => format!("{channel} / {g}"),
            None => channel.to_string(),
        },
        FontId::proportional(11.5),
        theme.palette.text_muted.0,
    );
    if ping_ms > 0 {
        painter.text(
            Pos2::new(row.max.x - 10.0, row.min.y + 26.0),
            Align2::RIGHT_CENTER,
            format!("{ping_ms} мс"),
            FontId::proportional(11.0),
            theme.palette.text_faint.0,
        );
    }

    let mut x = row.max.x - 6.0;
    for (icon, is_leave) in [
        (Icon::Hangup, true),
        (Icon::Video, false),
        (Icon::Screen, false),
    ] {
        x -= 30.0;
        let r = Rect::from_min_size(Pos2::new(x, row.center().y - 15.0), Vec2::splat(30.0));
        let resp = ui.interact(
            r,
            ui.scope_id().with("voice").with(icon as u8),
            Sense::click(),
        );
        if resp.hovered() {
            ui.painter()
                .rect_filled(r, theme.radius(4.0), theme.overlay(0.08));
        }
        icons::draw(
            ui.painter(),
            r.shrink(7.0),
            icon,
            if is_leave {
                theme.palette.danger.0
            } else if resp.hovered() {
                theme.text_strong()
            } else {
                theme.palette.text_muted.0
            },
        );
        if is_leave && resp.clicked() {
            action.leave_voice = true;
        }
        x -= 4.0;
    }
    ui.add_space(4.0);
    action
}

/// The user strip at the very bottom of the sidebar.
pub fn user_panel(
    ui: &mut Ui,
    theme: &Theme,
    me: Option<&User>,
    muted: bool,
    deafened: bool,
    current_status: &str,
    status_menu_open: &mut bool,
) -> UserPanelAction {
    let mut action = UserPanelAction::default();
    let m = &theme.metrics;
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), m.user_panel_height),
        Sense::hover(),
    );
    ui.painter()
        .rect_filled(rect, CornerRadius::ZERO, theme.palette.bg_user_panel.0);

    let name = me
        .map(|u| u.display_name().to_string())
        .unwrap_or_else(|| "Вход не выполнен".into());
    let sub = me.map(|u| u.handle()).unwrap_or_default();
    let color = me
        .map(|u| chat::user_color(theme, u))
        .unwrap_or_else(|| crate::ui::name_color(&name));

    let profile_rect = Rect::from_min_max(
        rect.min,
        Pos2::new((rect.max.x - 104.0).max(rect.min.x + 60.0), rect.max.y),
    );
    let profile_resp = ui.interact(
        profile_rect.shrink(3.0),
        ui.scope_id().with("up-profile"),
        Sense::click(),
    );
    if profile_resp.hovered() {
        ui.painter().rect_filled(
            profile_rect.shrink(3.0),
            theme.radius(4.0),
            theme.overlay(0.06),
        );
    }
    let mut just_opened = false;
    if profile_resp.clicked() {
        *status_menu_open = !*status_menu_open;
        just_opened = *status_menu_open;
    }

    let avatar_center = Pos2::new(rect.min.x + 8.0 + 16.0, rect.center().y);
    let avatar_url = me.and_then(|u| u.avatar_url(96));
    crate::ui::face(
        ui,
        Rect::from_center_size(avatar_center, Vec2::splat(32.0)),
        &name,
        color,
        avatar_url.as_deref(),
    );
    let status = match current_status {
        "idle" => Status::Idle,
        "dnd" => Status::Dnd,
        "invisible" | "offline" => Status::Offline,
        _ => Status::Online,
    };
    let dot = Pos2::new(avatar_center.x + 11.0, avatar_center.y + 11.0);
    ui.painter()
        .circle_filled(dot, 7.0, theme.palette.bg_user_panel.0);
    ui.painter().circle_filled(dot, 5.0, status.color(theme));

    let text_x = rect.min.x + 8.0 + 40.0;
    let text_right = rect.max.x - 104.0;
    let clipped = ui.painter().with_clip_rect(Rect::from_min_max(
        Pos2::new(text_x, rect.min.y),
        Pos2::new(text_right.max(text_x + 20.0), rect.max.y),
    ));
    clipped.text(
        Pos2::new(text_x, rect.center().y - 8.0),
        Align2::LEFT_CENTER,
        &name,
        crate::ui::bold(14.0),
        theme.text_strong(),
    );
    clipped.text(
        Pos2::new(text_x, rect.center().y + 8.0),
        Align2::LEFT_CENTER,
        &sub,
        FontId::proportional(11.5),
        theme.palette.text_muted.0,
    );

    if *status_menu_open {
        let screen = ui.ctx().content_rect();
        let popup_x = (rect.min.x + 6.0).clamp(
            screen.min.x + 4.0,
            (screen.max.x - 196.0).max(screen.min.x + 4.0),
        );
        let popup_y = (rect.min.y - 6.0).clamp(
            (screen.min.y + 132.0).min(screen.max.y - 4.0),
            screen.max.y - 4.0,
        );
        let area_resp = egui::Area::new(egui::Id::unique("user-status-popup"))
            .pivot(Align2::LEFT_BOTTOM)
            .fixed_pos(Pos2::new(popup_x, popup_y))
            .order(egui::Order::Foreground)
            .show(ui.ctx(), |ui| {
                egui::Frame::NONE
                    .fill(theme.floating())
                    .stroke(Stroke::new(1.0, theme.palette.border.0))
                    .corner_radius(theme.radius(6.0))
                    .inner_margin(egui::Margin::same(6))
                    .show(ui, |ui| {
                        ui.set_width(176.0);
                        for (code, label, st) in [
                            ("online", "В сети", Status::Online),
                            ("idle", "Не активен", Status::Idle),
                            ("dnd", "Не беспокоить", Status::Dnd),
                            ("invisible", "Невидимый", Status::Offline),
                        ] {
                            let active = current_status == code;
                            let (r, resp) =
                                ui.allocate_exact_size(Vec2::new(164.0, 26.0), Sense::click());
                            if resp.hovered() || active {
                                ui.painter()
                                    .rect_filled(r, theme.radius(4.0), theme.overlay(0.08));
                            }
                            ui.painter().circle_filled(
                                Pos2::new(r.min.x + 12.0, r.center().y),
                                5.0,
                                st.color(theme),
                            );
                            ui.painter().text(
                                Pos2::new(r.min.x + 26.0, r.center().y),
                                Align2::LEFT_CENTER,
                                label,
                                FontId::proportional(13.0),
                                theme.text_strong(),
                            );
                            if resp.clicked() {
                                action.set_status = Some(code.to_string());
                                *status_menu_open = false;
                            }
                        }
                    });
            })
            .response;

        if !just_opened && area_resp.clicked_elsewhere() {
            *status_menu_open = false;
        }
        if *status_menu_open
            && !egui::Popup::is_any_open(ui.ctx())
            && ui
                .ctx()
                .input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            *status_menu_open = false;
        }
    }

    let mut x = rect.max.x - 6.0;
    let mut slot = |ui: &mut Ui, icon: Icon, active: bool, tint: Option<Color32>| -> bool {
        x -= 32.0;
        let r = Rect::from_min_size(Pos2::new(x, rect.center().y - 16.0), Vec2::splat(32.0));
        let resp = ui.interact(r, ui.scope_id().with("up").with(icon as u8), Sense::click());
        if resp.hovered() {
            ui.painter()
                .rect_filled(r.shrink(2.0), theme.radius(4.0), theme.overlay(0.08));
        }
        let color = tint.unwrap_or(if resp.hovered() || active {
            theme.text_strong()
        } else {
            theme.palette.text_muted.0
        });
        icons::draw(ui.painter(), r.shrink(8.0), icon, color);
        resp.clicked()
    };

    if slot(ui, Icon::Gear, false, None) {
        action.open_settings = true;
    }
    if slot(
        ui,
        if deafened {
            Icon::HeadphonesOff
        } else {
            Icon::Headphones
        },
        deafened,
        if deafened {
            Some(theme.palette.danger.0)
        } else {
            None
        },
    ) {
        action.toggle_deafen = true;
    }
    if slot(
        ui,
        if muted { Icon::MicOff } else { Icon::Mic },
        muted,
        if muted {
            Some(theme.palette.danger.0)
        } else {
            None
        },
    ) {
        action.toggle_mute = true;
    }

    let _ = RichText::new("");
    action
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_user_panel(
        ctx: &egui::Context,
        raw_input: egui::RawInput,
        theme: &Theme,
        me: &User,
        status: &str,
        status_menu_open: &mut bool,
    ) -> (UserPanelAction, Option<Rect>) {
        let mut action = UserPanelAction::default();
        let mut popup_rect = None;
        let mut out = ctx.run_ui(raw_input, |ui| {
            egui::Panel::bottom("test-bottom")
                .exact_size(theme.metrics.user_panel_height)
                .show(ui, |ui| {
                    action =
                        user_panel(ui, theme, Some(me), false, false, status, status_menu_open);
                });
        });
        out.textures_delta.clear();
        if let Some(layer) = ctx.memory(|m| {
            m.areas()
                .visible_layer_ids()
                .into_iter()
                .find(|l| l.id == egui::Id::unique("user-status-popup"))
        }) {
            popup_rect = ctx.memory(|m| m.area_rect(layer.id));
        }
        (action, popup_rect)
    }

    #[test]
    fn status_popup_clamped_dismisses_on_outside_click_and_esc_and_emits_set_status() {
        let ctx = egui::Context::default();
        crate::ui::install_fonts(&ctx);
        let theme = crate::theme::builtin_themes().into_iter().next().unwrap();
        let me = User {
            id: nexus_core::Id(1),
            username: "tester".into(),
            ..Default::default()
        };
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 300.0));
        let mut open = true;

        // Frame 1: popup opens cleanly and stays inside screen bounds.
        let (act1, rect1) = run_user_panel(
            &ctx,
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            &theme,
            &me,
            "online",
            &mut open,
        );
        assert!(open);
        assert!(act1.set_status.is_none());
        let popup = rect1.expect("status popup area should exist");
        assert!(popup.min.x >= screen.min.x && popup.max.x <= screen.max.x);
        assert!(popup.min.y >= screen.min.y && popup.max.y <= screen.max.y);

        // Frame 2: Escape closes popup.
        let mut esc_input = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        esc_input.events.push(egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        run_user_panel(&ctx, esc_input, &theme, &me, "online", &mut open);
        assert!(!open, "Escape should close status popup");

        // Re-open and test outside click dismissal.
        open = true;
        let (_, rect2) = run_user_panel(
            &ctx,
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            &theme,
            &me,
            "online",
            &mut open,
        );
        let popup2 = rect2.expect("status popup should reopen");

        // Click far outside the popup.
        let outside = Pos2::new(350.0, 20.0);
        for pressed in [true, false] {
            let mut click = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            click.events.push(egui::Event::PointerMoved(outside));
            click.events.push(egui::Event::PointerButton {
                pos: outside,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            run_user_panel(&ctx, click, &theme, &me, "online", &mut open);
        }
        assert!(!open, "clicking outside should close status popup");

        // Re-open and click the second option ("idle").
        open = true;
        run_user_panel(
            &ctx,
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            &theme,
            &me,
            "online",
            &mut open,
        );
        let idle_pos = Pos2::new(popup2.center().x, popup2.min.y + 6.0 + 26.0 + 13.0);
        let mut set_status = None;
        for pressed in [true, false] {
            let mut click = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            click.events.push(egui::Event::PointerMoved(idle_pos));
            click.events.push(egui::Event::PointerButton {
                pos: idle_pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            let (act, _) = run_user_panel(&ctx, click, &theme, &me, "online", &mut open);
            if act.set_status.is_some() {
                set_status = act.set_status;
            }
        }
        assert_eq!(set_status.as_deref(), Some("idle"));
        assert!(!open);
    }
}
