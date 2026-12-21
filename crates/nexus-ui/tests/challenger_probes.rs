use eframe::egui::{self, Pos2, Rect, Vec2};
use nexus_audio::{AudioHandle, EngineConfig};
use nexus_core::models::{ConnectionStatus, Message, User};
use nexus_core::Id;
use nexus_ui::chat as chat_fmt;
use nexus_ui::theme::ThemeManager;
use nexus_ui::ui::{chat as ui_chat, settings, userpanel};
use nexus_ui::Prefs;
use std::collections::HashMap;
use std::time::{Duration, Instant};

fn run_ui_cleared(
    ctx: &egui::Context,
    raw_input: egui::RawInput,
    f: impl FnMut(&mut egui::Ui),
) -> egui::FullOutput {
    let mut out = ctx.run_ui(raw_input, f);
    out.textures_delta.clear();
    out
}

fn click_at(ctx: &egui::Context, screen: Rect, pos: Pos2, mut f: impl FnMut(&mut egui::Ui)) {
    for pressed in [true, false] {
        let mut raw = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        raw.events.push(egui::Event::PointerMoved(pos));
        raw.events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        let _ = run_ui_cleared(ctx, raw, &mut f);
    }
}

fn key_press(
    ctx: &egui::Context,
    screen: Rect,
    key: egui::Key,
    modifiers: egui::Modifiers,
    f: impl FnMut(&mut egui::Ui),
) {
    let mut raw = egui::RawInput {
        screen_rect: Some(screen),
        ..Default::default()
    };
    raw.events.push(egui::Event::ModifiersChanged(modifiers));
    raw.events.push(egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    });
    let _ = run_ui_cleared(ctx, raw, f);
}

#[test]
fn probe_settings_color_picker_and_combobox_escape_two_step() {
    let ctx = egui::Context::default();
    nexus_ui::ui::install_fonts(&ctx);
    let dir = std::env::temp_dir().join(format!("nexus-probe-themes-{}", std::process::id()));
    let mut themes = ThemeManager::new(dir);
    let theme = themes.active_theme().clone();
    let mut prefs = Prefs::default();
    let audio = AudioHandle::spawn(EngineConfig::default());
    let mut state = settings::SettingsState::default();
    state.open_tab(settings::Tab::ClientTheme);

    let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1100.0, 760.0));

    // Render frame to populate layout.
    for _ in 0..2 {
        let mut logout = false;
        let mut theme_changed = false;
        let mut edit_profile = None;
        let mut args = settings::Args {
            theme: theme.clone(),
            themes: &mut themes,
            prefs: &mut prefs,
            audio: &audio,
            me: None,
            connection: &ConnectionStatus::Ready,
            logout: &mut logout,
            theme_changed: &mut theme_changed,
            edit_profile: &mut edit_profile,
            rate_limit_hits: 0,
        };
        let _ = run_ui_cleared(
            &ctx,
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                let _ = settings::window(ui.ctx(), &mut state, &mut args);
            },
        );
    }

    // Open a color picker popup via its egui Popup API or locate color button.
    // Let's also test Tab::Language ComboBox WITHOUT manually calling close_all!
    state.open_tab(settings::Tab::Language);
    for _ in 0..2 {
        let mut logout = false;
        let mut theme_changed = false;
        let mut edit_profile = None;
        let mut args = settings::Args {
            theme: theme.clone(),
            themes: &mut themes,
            prefs: &mut prefs,
            audio: &audio,
            me: None,
            connection: &ConnectionStatus::Ready,
            logout: &mut logout,
            theme_changed: &mut theme_changed,
            edit_profile: &mut edit_profile,
            rate_limit_hits: 0,
        };
        let _ = run_ui_cleared(
            &ctx,
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                let _ = settings::window(ui.ctx(), &mut state, &mut args);
            },
        );
    }
    let combo_id = egui::Id::unique("language");
    egui::Popup::open_id(&ctx, combo_id);
    {
        let mut logout = false;
        let mut theme_changed = false;
        let mut edit_profile = None;
        let mut args = settings::Args {
            theme: theme.clone(),
            themes: &mut themes,
            prefs: &mut prefs,
            audio: &audio,
            me: None,
            connection: &ConnectionStatus::Ready,
            logout: &mut logout,
            theme_changed: &mut theme_changed,
            edit_profile: &mut edit_profile,
            rate_limit_hits: 0,
        };
        let _ = run_ui_cleared(
            &ctx,
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                let _ = settings::window(ui.ctx(), &mut state, &mut args);
            },
        );
    }
    assert!(egui::Popup::is_any_open(&ctx));

    // First Escape: must close popup, MUST NOT close Settings!
    key_press(
        &ctx,
        screen,
        egui::Key::Escape,
        egui::Modifiers::NONE,
        |ui| {
            let mut logout = false;
            let mut theme_changed = false;
            let mut edit_profile = None;
            let mut args = settings::Args {
                theme: theme.clone(),
                themes: &mut themes,
                prefs: &mut prefs,
                audio: &audio,
                me: None,
                connection: &ConnectionStatus::Ready,
                logout: &mut logout,
                theme_changed: &mut theme_changed,
                edit_profile: &mut edit_profile,
                rate_limit_hits: 0,
            };
            let _ = settings::window(ui.ctx(), &mut state, &mut args);
        },
    );
    assert!(state.open, "First Escape must keep Settings open");
    assert!(
        !egui::Popup::is_any_open(&ctx),
        "First Escape must close the ComboBox popup naturally"
    );

    // Second Escape: must close Settings!
    key_press(
        &ctx,
        screen,
        egui::Key::Escape,
        egui::Modifiers::NONE,
        |ui| {
            let mut logout = false;
            let mut theme_changed = false;
            let mut edit_profile = None;
            let mut args = settings::Args {
                theme: theme.clone(),
                themes: &mut themes,
                prefs: &mut prefs,
                audio: &audio,
                me: None,
                connection: &ConnectionStatus::Ready,
                logout: &mut logout,
                theme_changed: &mut theme_changed,
                edit_profile: &mut edit_profile,
                rate_limit_hits: 0,
            };
            let _ = settings::window(ui.ctx(), &mut state, &mut args);
        },
    );
    assert!(!state.open, "Second Escape must close Settings");
}

#[test]
fn probe_color_edit_button_opens_egui_popup_and_blocks_settings_close() {
    let ctx = egui::Context::default();
    nexus_ui::ui::install_fonts(&ctx);
    let dir = std::env::temp_dir().join(format!("nexus-probe-col-{}", std::process::id()));
    let mut themes = ThemeManager::new(dir);
    let theme = themes.active_theme().clone();
    let mut prefs = Prefs::default();
    let audio = AudioHandle::spawn(EngineConfig::default());
    let mut state = settings::SettingsState::default();
    state.open_tab(settings::Tab::ClientTheme);

    let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1100.0, 760.0));
    // Render ClientTheme and verify color_edit_button_srgba behavior.
    for _ in 0..2 {
        let mut logout = false;
        let mut theme_changed = false;
        let mut edit_profile = None;
        let mut args = settings::Args {
            theme: theme.clone(),
            themes: &mut themes,
            prefs: &mut prefs,
            audio: &audio,
            me: None,
            connection: &ConnectionStatus::Ready,
            logout: &mut logout,
            theme_changed: &mut theme_changed,
            edit_profile: &mut edit_profile,
            rate_limit_hits: 0,
        };
        let _ = run_ui_cleared(
            &ctx,
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                let _ = settings::window(ui.ctx(), &mut state, &mut args);
            },
        );
    }

    // Also test a standalone color_edit_button_srgba to check if egui::Popup::is_any_open becomes true!
    let mut rgba = egui::Color32::RED;
    let mut btn_rect = Rect::NOTHING;
    let _ = run_ui_cleared(
        &ctx,
        egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        },
        |ui| {
            btn_rect = ui.color_edit_button_srgba(&mut rgba).rect;
        },
    );
    click_at(&ctx, screen, btn_rect.center(), |ui| {
        let _ = ui.color_edit_button_srgba(&mut rgba);
    });
    assert!(
        egui::Popup::is_any_open(&ctx),
        "color_edit_button_srgba must register under egui::Popup::is_any_open"
    );
    // Press Escape once -> popup closes
    key_press(
        &ctx,
        screen,
        egui::Key::Escape,
        egui::Modifiers::NONE,
        |ui| {
            let popup_was_open = egui::Popup::is_any_open(ui.ctx());
            let _ = ui.color_edit_button_srgba(&mut rgba);
            assert!(popup_was_open);
        },
    );
    assert!(!egui::Popup::is_any_open(&ctx));
}

#[test]
fn probe_composer_utf8_midstring_cursor_emoji_insertion_preserves_cursor_and_focus() {
    let ctx = egui::Context::default();
    nexus_ui::ui::install_fonts(&ctx);
    let theme = nexus_ui::theme::builtin_themes()
        .into_iter()
        .next()
        .unwrap();
    let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(700.0, 400.0));
    let mut text = "привет мир".to_string(); // 10 chars, 19 bytes (cyrillic = 2 bytes/char)
    let mut emoji_open = false;
    let edit_id = egui::Id::unique("nexus-composer-input");

    // Frame 1: draw composer and place cursor at char 6 ("привет| мир") and focus it.
    let mut composer_rect = Rect::NOTHING;
    let _ = run_ui_cleared(
        &ctx,
        egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        },
        |ui| {
            egui::Panel::bottom("c").exact_size(70.0).show(ui, |ui| {
                composer_rect = ui.available_rect_before_wrap();
                let _ = ui_chat::composer(
                    ui,
                    &theme,
                    &mut text,
                    "msg",
                    None,
                    None,
                    &[],
                    &mut emoji_open,
                    false,
                    true,
                );
            });
        },
    );
    ctx.memory_mut(|m| m.request_focus(edit_id));
    if let Some(mut st) = egui::TextEdit::load_state(&ctx, edit_id) {
        st.cursor.set_char_range(Some(egui::text::CCursorRange::one(
            egui::text::CCursor::new(6),
        )));
        st.store(&ctx, edit_id);
    }

    // Frame 2: click the Smile icon button to open emoji picker realistically!
    // Smile icon is the leftmost of 4 icons on the right: x starts at rect.max.x - 12 - (24 + 6)*3 - 24
    // Let's find Smile icon rect from composer_rect: padding=16, rect.max.x = composer_rect.max.x - 16.
    let padding = theme.metrics.padding_chat;
    let box_rect_max_x = composer_rect.max.x - padding;
    let smile_center = Pos2::new(
        box_rect_max_x - 12.0 - 12.0,
        composer_rect.min.y + 6.0 + 22.0,
    );
    click_at(&ctx, screen, smile_center, |ui| {
        egui::Panel::bottom("c").exact_size(70.0).show(ui, |ui| {
            let _ = ui_chat::composer(
                ui,
                &theme,
                &mut text,
                "msg",
                None,
                None,
                &[],
                &mut emoji_open,
                false,
                true,
            );
        });
    });
    assert!(emoji_open, "Clicking smile button must open emoji picker");

    // Layout one more frame so popup area has final rect.
    let _ = run_ui_cleared(
        &ctx,
        egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        },
        |ui| {
            egui::Panel::bottom("c").exact_size(70.0).show(ui, |ui| {
                let _ = ui_chat::composer(
                    ui,
                    &theme,
                    &mut text,
                    "msg",
                    None,
                    None,
                    &[],
                    &mut emoji_open,
                    false,
                    true,
                );
            });
        },
    );

    let popup_layer = ctx
        .memory(|m| {
            m.areas()
                .visible_layer_ids()
                .into_iter()
                .find(|l| l.id == egui::Id::unique("composer-emoji-popup"))
        })
        .expect("emoji popup area");
    let popup_rect = ctx.memory(|m| m.area_rect(popup_layer.id)).unwrap();
    let first_emoji_pos = Pos2::new(popup_rect.min.x + 18.0, popup_rect.min.y + 18.0);

    click_at(&ctx, screen, first_emoji_pos, |ui| {
        egui::Panel::bottom("c").exact_size(70.0).show(ui, |ui| {
            let _ = ui_chat::composer(
                ui,
                &theme,
                &mut text,
                "msg",
                None,
                None,
                &[],
                &mut emoji_open,
                false,
                true,
            );
        });
    });

    assert!(!emoji_open, "Clicking emoji closes picker");
    assert_eq!(
        text, "привет😀 мир",
        "Emoji must insert at UTF-8 char index 6"
    );
    assert!(
        ctx.memory(|m| m.has_focus(edit_id)),
        "Composer must retain focus after inserting emoji"
    );

    // Now run one more frame and type "!" to verify the cursor stayed at index 7 (after 😀, before " мир")!
    let mut raw_type = egui::RawInput {
        screen_rect: Some(screen),
        ..Default::default()
    };
    raw_type.events.push(egui::Event::Text("!".into()));
    let _ = run_ui_cleared(&ctx, raw_type, |ui| {
        egui::Panel::bottom("c").exact_size(70.0).show(ui, |ui| {
            let _ = ui_chat::composer(
                ui,
                &theme,
                &mut text,
                "msg",
                None,
                None,
                &[],
                &mut emoji_open,
                false,
                true,
            );
        });
    });
    assert_eq!(
        text, "привет😀! мир",
        "Typing after emoji insertion must continue at cursor index 7, got {text:?}"
    );
}

#[test]
fn probe_1000_messages_markdown_and_filtered_chat_timing() {
    let ctx = egui::Context::default();
    nexus_ui::ui::install_fonts(&ctx);
    let theme = nexus_ui::theme::builtin_themes()
        .into_iter()
        .next()
        .unwrap();
    let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 700.0));
    let channel_names = HashMap::new();

    let mut msgs = Vec::with_capacity(1200);
    for i in 0..1200u64 {
        msgs.push(Message {
            id: Id(i + 1),
            channel_id: Id(100),
            author: User {
                id: Id((i % 10) + 1),
                username: format!("user{}", i % 10),
                ..Default::default()
            },
            content: format!(
                "Message #{i} with **bold**, `code`, and https://example.com/{i} keyword"
            ),
            timestamp: "2026-01-01T12:00:00.000Z".into(),
            ..Default::default()
        });
    }
    let filtered: Vec<usize> = (0..1200).collect();

    // Unfiltered (capped at 200 rendered rows)
    let t0 = Instant::now();
    for _ in 0..5 {
        let mut rp = None;
        let mut cm = None;
        let _ = run_ui_cleared(
            &ctx,
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                let _ = ui_chat::messages(
                    ui,
                    &theme,
                    None,
                    &msgs,
                    None,
                    &channel_names,
                    &[],
                    &mut rp,
                    &mut cm,
                    false,
                    false,
                    true,
                    true,
                    true,
                    true,
                    true,
                    true,
                );
            },
        );
    }
    let unfiltered_dt = t0.elapsed();

    // Filtered with 1200 matches (no viewport culling or cap!)
    let t1 = Instant::now();
    for _ in 0..5 {
        let mut rp = None;
        let mut cm = None;
        let _ = run_ui_cleared(
            &ctx,
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                let _ = ui_chat::messages(
                    ui,
                    &theme,
                    None,
                    &msgs,
                    Some(&filtered),
                    &channel_names,
                    &[],
                    &mut rp,
                    &mut cm,
                    false,
                    false,
                    true,
                    true,
                    true,
                    true,
                    true,
                    true,
                );
            },
        );
    }
    let filtered_dt = t1.elapsed();
    eprintln!(
        "1200 msgs x5 frames: unfiltered={unfiltered_dt:?}, filtered_all_1200={filtered_dt:?}"
    );
    assert!(
        unfiltered_dt < Duration::from_secs(2),
        "unfiltered 5 frames took {unfiltered_dt:?}"
    );
    let _ = run_ui_cleared(
        &ctx,
        egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        },
        |ui| {
            chat_fmt::render_content(
                ui,
                &theme,
                "https://example.com **bold**",
                &[],
                &channel_names,
            );
        },
    );
    let _ = userpanel::UserPanelAction::default();
}

#[test]
fn probe_quick_switcher_backdrop_click_inside_frame_label_repro() {
    // Reproduces the exact Area + Frame::NONE structure of NexusApp::draw_quick_switcher
    // in crates/nexus-ui/src/app.rs:1601-1634.
    let ctx = egui::Context::default();
    nexus_ui::ui::install_fonts(&ctx);
    let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1200.0, 800.0));
    let mut open = true;
    let mut query = String::new();
    let mut label_rect = Rect::NOTHING;

    fn draw_modal(
        ui: &mut egui::Ui,
        screen: Rect,
        open: &mut bool,
        query: &mut String,
        label_rect: &mut Rect,
    ) {
        if !*open {
            return;
        }
        let mut close_from_backdrop = false;
        egui::Area::new(egui::Id::unique("probe-qs-backdrop"))
            .fixed_pos(screen.min)
            .order(egui::Order::Foreground)
            .show(ui.ctx(), |ui| {
                let (_bg, resp) = ui.allocate_exact_size(screen.size(), egui::Sense::click());
                if resp.clicked() {
                    close_from_backdrop = true;
                }
            });
        if close_from_backdrop {
            *open = false;
            return;
        }
        egui::Area::new(egui::Id::unique("probe-qs-box"))
            .anchor(egui::Align2::CENTER_TOP, Vec2::new(0.0, 96.0))
            .order(egui::Order::Foreground)
            .show(ui.ctx(), |ui| {
                egui::Frame::NONE
                    .inner_margin(egui::Margin::same(14))
                    .show(ui, |ui| {
                        ui.set_width(480.0);
                        *label_rect = ui.label("Быстрый переход к каналу").rect;
                        ui.text_edit_singleline(query);
                    });
            });
    }

    for _ in 0..2 {
        let _ = run_ui_cleared(
            &ctx,
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| draw_modal(ui, screen, &mut open, &mut query, &mut label_rect),
        );
    }
    assert!(open);
    assert_ne!(label_rect, Rect::NOTHING);

    // Click directly on the title label INSIDE Quick Switcher!
    click_at(&ctx, screen, label_rect.center(), |ui| {
        draw_modal(ui, screen, &mut open, &mut query, &mut label_rect);
    });
    eprintln!("After clicking title label INSIDE Quick Switcher: open={open}");
}

#[test]
fn probe_clicked_elsewhere_on_secondary_click() {
    let ctx = egui::Context::default();
    let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
    let mut elsewhere_on_right_click = false;

    let mut draw = |ui: &mut egui::Ui| {
        let resp = egui::Area::new(egui::Id::unique("probe-popup"))
            .fixed_pos(Pos2::new(100.0, 100.0))
            .order(egui::Order::Foreground)
            .show(ui.ctx(), |ui| {
                ui.allocate_exact_size(Vec2::new(100.0, 100.0), egui::Sense::click());
            })
            .response;
        if resp.clicked_elsewhere() {
            elsewhere_on_right_click = true;
        }
    };

    for _ in 0..2 {
        let _ = run_ui_cleared(
            &ctx,
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            &mut draw,
        );
    }

    let outside = Pos2::new(500.0, 500.0);
    for pressed in [true, false] {
        let mut raw = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        raw.events.push(egui::Event::PointerMoved(outside));
        raw.events.push(egui::Event::PointerButton {
            pos: outside,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        let _ = run_ui_cleared(&ctx, raw, &mut draw);
    }
    eprintln!("clicked_elsewhere() on secondary click outside: {elsewhere_on_right_click}");
}

#[test]
fn probe_settings_account_logout_button_click_sets_logout_flag() {
    let ctx = egui::Context::default();
    nexus_ui::ui::install_fonts(&ctx);
    let dir = std::env::temp_dir().join(format!("nexus-probe-logout-{}", std::process::id()));
    let mut themes = ThemeManager::new(dir);
    let theme = themes.active_theme().clone();
    let mut prefs = Prefs::default();
    let audio = AudioHandle::spawn(EngineConfig::default());
    let mut state = settings::SettingsState::default();
    state.open_tab(settings::Tab::Account);

    let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1100.0, 760.0));
    let mut logout_seen = false;

    // Render 2 frames to lay out Account tab, then sweep/probe the "Выйти из аккаунта" button.
    // Wait: we can find the button rect from ctx.memory or probe the vertical column in right pane!
    // Even simpler: inspect where the button paints, or use accesskit/egui response?
    // Let's check exact Y position by clicking along x=360 from y=250..460 or finding the exact Y!
    for y in (260..=440).step_by(10) {
        let mut logout = false;
        let mut theme_changed = false;
        let mut edit_profile = None;
        let mut args = settings::Args {
            theme: theme.clone(),
            themes: &mut themes,
            prefs: &mut prefs,
            audio: &audio,
            me: None,
            connection: &ConnectionStatus::Ready,
            logout: &mut logout,
            theme_changed: &mut theme_changed,
            edit_profile: &mut edit_profile,
            rate_limit_hits: 0,
        };
        click_at(&ctx, screen, Pos2::new(350.0, y as f32), |ui| {
            let _ = settings::window(ui.ctx(), &mut state, &mut args);
        });
        if logout {
            logout_seen = true;
            break;
        }
    }
    assert!(
        logout_seen,
        "Clicking 'Выйти из аккаунта' in Settings Account tab must set args.logout = true"
    );
}
