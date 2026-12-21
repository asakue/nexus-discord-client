//! The settings surface: Discord's full-screen dialog with the section rail on
//! the left and one page on the right. Theme selection and every element of the
//! client itself live in the NEXUS group at the bottom of the rail.

use crate::prefs::Prefs;
use crate::theme::{Theme, ThemeManager};
use crate::ui::{customize, editors};
use eframe::egui::{
    self, Align2, CornerRadius, FontId, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2,
};
use nexus_audio::{capture::DeviceInfo, AudioHandle};
use nexus_core::models::{ConnectionStatus, User};
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Account,
    Profile,
    Privacy,
    Apps,
    Devices,
    Appearance,
    Voice,
    Notifications,
    Keybinds,
    Language,
    Advanced,
    About,
    Client,
    ClientTheme,
    ClientLayout,
    ClientAudio,
}

impl Tab {
    /// Every page in rail order, used by the dev hook and the tab tests.
    pub const ALL: [Tab; 16] = [
        Tab::Account,
        Tab::Profile,
        Tab::Privacy,
        Tab::Apps,
        Tab::Devices,
        Tab::Appearance,
        Tab::Voice,
        Tab::Notifications,
        Tab::Keybinds,
        Tab::Language,
        Tab::Advanced,
        Tab::About,
        Tab::Client,
        Tab::ClientTheme,
        Tab::ClientLayout,
        Tab::ClientAudio,
    ];

    fn title(self) -> &'static str {
        match self {
            Tab::Account => "Мой аккаунт",
            Tab::Profile => "Профиль",
            Tab::Privacy => "Конфиденциальность",
            Tab::Apps => "Приложения",
            Tab::Devices => "Устройства",
            Tab::Appearance => "Внешний вид",
            Tab::Voice => "Голос и видео",
            Tab::Notifications => "Уведомления",
            Tab::Keybinds => "Горячие клавиши",
            Tab::Language => "Язык и регион",
            Tab::Advanced => "Расширенные",
            Tab::About => "О приложении",
            Tab::Client => "Клиент",
            Tab::ClientTheme => "Тема и цвета",
            Tab::ClientLayout => "Раскладка и элементы",
            Tab::ClientAudio => "Обработка звука",
        }
    }
}

pub struct SettingsState {
    pub open: bool,
    pub tab: Tab,
    pub new_theme: String,
    pub flash: Option<(String, Instant)>,
    pub cached_inputs: Vec<DeviceInfo>,
    pub cached_outputs: Vec<DeviceInfo>,
    pub devices_loaded: bool,
    pub devices_gen: u64,
    pub devices_refresh_requested: bool,
    pub profile_name_draft: String,
    pub profile_name_synced: bool,
}

impl Default for SettingsState {
    fn default() -> Self {
        SettingsState {
            open: false,
            tab: Tab::Appearance,
            new_theme: String::new(),
            flash: None,
            cached_inputs: Vec::new(),
            cached_outputs: Vec::new(),
            devices_loaded: false,
            devices_gen: 0,
            devices_refresh_requested: false,
            profile_name_draft: String::new(),
            profile_name_synced: false,
        }
    }
}

impl SettingsState {
    pub fn open_tab(&mut self, tab: Tab) {
        self.open = true;
        self.tab = tab;
    }

    pub fn flash(&mut self, text: impl Into<String>) {
        self.flash = Some((text.into(), Instant::now()));
    }

    pub fn request_devices(&mut self, audio: &AudioHandle) {
        self.devices_refresh_requested = true;
        audio.refresh_devices();
    }

    pub fn sync_devices(&mut self, audio: &AudioHandle, snap: &nexus_audio::AudioSnapshot) {
        if snap.devices_loaded && (snap.devices_gen != self.devices_gen || !self.devices_loaded) {
            let (inputs, outputs, loaded, gen) = audio.devices();
            self.cached_inputs = inputs;
            self.cached_outputs = outputs;
            self.devices_loaded = loaded;
            self.devices_gen = gen;
            self.devices_refresh_requested = false;
        } else if !self.devices_loaded && !snap.devices_loaded && !self.devices_refresh_requested {
            self.request_devices(audio);
        }
    }
}

/// Everything the panels need to read or mutate.
pub struct Args<'a> {
    pub theme: Theme,
    pub themes: &'a mut ThemeManager,
    pub prefs: &'a mut Prefs,
    pub audio: &'a AudioHandle,
    pub me: Option<&'a User>,
    pub connection: &'a ConnectionStatus,
    pub logout: &'a mut bool,
    pub theme_changed: &'a mut bool,
    pub edit_profile: &'a mut Option<String>,
    pub rate_limit_hits: u64,
}

const NAV_W: f32 = 248.0;

fn nav_item(ui: &mut Ui, theme: &Theme, label: &str, selected: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(ui.available_width().min(NAV_W - 16.0), 32.0),
        Sense::click(),
    );
    if selected {
        ui.painter()
            .rect_filled(rect, theme.radius(4.0), theme.palette.active.0);
    } else if response.hovered() {
        ui.painter()
            .rect_filled(rect, theme.radius(4.0), theme.overlay(0.06));
    }
    ui.painter().with_clip_rect(rect).text(
        Pos2::new(rect.min.x + 10.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(14.0),
        if selected {
            theme.text_strong()
        } else {
            theme.palette.text_muted.0
        },
    );
    response.clicked()
}

/// Draw the modal. Returns `true` when something must be re-applied to egui.
pub fn window(ctx: &egui::Context, state: &mut SettingsState, args: &mut Args<'_>) -> bool {
    if !state.open {
        return false;
    }
    if state.devices_refresh_requested && state.tab != Tab::Voice {
        let snap = args.audio.snapshot();
        state.sync_devices(args.audio, &snap);
    }
    let mut changed = false;
    let screen = eframe::egui::Rect::from_min_max(
        eframe::egui::pos2(
            ctx.content_rect().min.x,
            ctx.content_rect().min.y + crate::ui::titlebar::HEIGHT,
        ),
        ctx.content_rect().max,
    );
    let theme = args.theme.clone();
    let popup_was_open = egui::Popup::is_any_open(ctx);

    egui::Area::new(egui::Id::unique("nexus-settings"))
        .fixed_pos(screen.min)
        .order(egui::Order::Foreground)
        .fade_in(false)
        .show(ctx, |ui| {
            let (bg, _) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter()
                .rect_filled(bg, CornerRadius::ZERO, theme.palette.bg_chat.0);

            let left = Rect::from_min_size(bg.min, Vec2::new(NAV_W, bg.height()));
            let right = Rect::from_min_max(Pos2::new(bg.min.x + NAV_W, bg.min.y), bg.max);
            ui.painter()
                .rect_filled(left, CornerRadius::ZERO, theme.palette.bg_sidebar.0);

            // ---------- navigation rail ----------
            let mut nav_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(left.shrink2(Vec2::new(10.0, 16.0)))
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            egui::ScrollArea::vertical()
                .id_salt("settings-nav-scroll")
                .auto_shrink([false, false])
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .show(&mut nav_ui, |ui| {
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        ui.add_space(10.0);
                        ui.label(
                            RichText::new("НАСТРОЙКИ")
                                .font(crate::ui::bold(11.0))
                                .color(theme.palette.text_faint.0),
                        );
                    });
                    ui.add_space(10.0);

                    let groups: [(&str, &[Tab]); 3] = [
                        (
                            "УЧЁТНАЯ ЗАПИСЬ",
                            &[
                                Tab::Account,
                                Tab::Profile,
                                Tab::Privacy,
                                Tab::Apps,
                                Tab::Devices,
                            ],
                        ),
                        (
                            "ПРИЛОЖЕНИЕ",
                            &[
                                Tab::Appearance,
                                Tab::Voice,
                                Tab::Notifications,
                                Tab::Keybinds,
                                Tab::Language,
                                Tab::Advanced,
                                Tab::About,
                            ],
                        ),
                        (
                            "NEXUS · КЛИЕНТ",
                            &[
                                Tab::Client,
                                Tab::ClientTheme,
                                Tab::ClientLayout,
                                Tab::ClientAudio,
                            ],
                        ),
                    ];
                    for (group, tabs) in groups {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.add_space(10.0);
                            ui.label(
                                RichText::new(group)
                                    .font(crate::ui::bold(11.0))
                                    .color(theme.palette.text_faint.0),
                            );
                        });
                        ui.add_space(4.0);
                        for tab in tabs {
                            if nav_item(ui, &theme, tab.title(), state.tab == *tab) {
                                state.tab = *tab;
                            }
                        }
                    }
                    ui.add_space(20.0);
                });

            // ---------- top-right close strip inside `right` ----------
            let header_rect = Rect::from_min_max(
                Pos2::new(
                    (right.max.x - 112.0).max(right.min.x + 16.0),
                    right.min.y + 12.0,
                ),
                Pos2::new(right.max.x - 16.0, right.min.y + 44.0),
            );
            let close_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(header_rect)
                    .layout(egui::Layout::right_to_left(egui::Align::Center)),
            );
            let close_rect = Rect::from_min_size(
                Pos2::new(header_rect.max.x - 28.0, header_rect.center().y - 14.0),
                Vec2::splat(28.0),
            );
            let close = close_ui.interact(
                close_rect,
                egui::Id::unique("settings-close"),
                Sense::click(),
            );
            if close.hovered() {
                close_ui
                    .painter()
                    .rect_filled(close_rect, theme.radius(6.0), theme.overlay(0.08));
                close_ui
                    .ctx()
                    .set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            close_ui.painter().text(
                close_rect.center(),
                Align2::CENTER_CENTER,
                "✕",
                FontId::proportional(16.0),
                if close.hovered() {
                    theme.palette.text.0
                } else {
                    theme.palette.text_muted.0
                },
            );
            if close.clicked() {
                state.open = false;
            }

            let esc_rect = Rect::from_min_size(
                Pos2::new(close_rect.min.x - 52.0, header_rect.center().y - 11.0),
                Vec2::new(44.0, 22.0),
            );
            let esc_resp = close_ui.interact(
                esc_rect,
                egui::Id::unique("settings-esc-chip"),
                Sense::click(),
            );
            if esc_resp.hovered() {
                close_ui.painter().rect_filled(
                    esc_rect,
                    CornerRadius::same(4),
                    theme.overlay(0.08),
                );
                close_ui
                    .ctx()
                    .set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            close_ui.painter().rect_stroke(
                esc_rect,
                CornerRadius::same(4),
                Stroke::new(1.0, theme.palette.divider.0),
                egui::StrokeKind::Inside,
            );
            close_ui.painter().text(
                esc_rect.center(),
                Align2::CENTER_CENTER,
                "ESC",
                crate::ui::bold(11.0),
                if esc_resp.hovered() {
                    theme.palette.text.0
                } else {
                    theme.palette.text_muted.0
                },
            );
            if esc_resp.clicked() {
                state.open = false;
            }

            // ---------- page ----------
            let page_right = (header_rect.min.x - 8.0).max(right.min.x + 120.0);
            let mut page_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(Rect::from_min_max(
                        Pos2::new(right.min.x + 40.0, right.min.y + 16.0),
                        Pos2::new(page_right, right.max.y - 8.0),
                    ))
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );

            let page_width = (page_right - (right.min.x + 40.0)).clamp(200.0, 740.0);
            let scroll = egui::ScrollArea::vertical()
                .id_salt("settings-page-scroll")
                .auto_shrink([false, false])
                .max_width(740.0)
                .show(&mut page_ui, |ui| {
                    ui.set_max_width(page_width);
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(state.tab.title())
                            .font(crate::ui::bold(20.0))
                            .color(theme.palette.text.0),
                    );
                    ui.add_space(14.0);
                    let mut theme_changed = false;

                    match state.tab {
                        Tab::Account => account_page(ui, &theme, args, &mut theme_changed),
                        Tab::Profile => profile_page(ui, &theme, state, args),
                        Tab::Privacy => privacy_page(ui, &theme, state, args),
                        Tab::Apps => apps_page(ui, &theme),
                        Tab::Devices => devices_page(ui, &theme, args),
                        Tab::Appearance => {
                            appearance_page(ui, &theme, state, args, &mut theme_changed, page_width)
                        }
                        Tab::Voice => voice_page(ui, &theme, state, args),
                        Tab::Notifications => notifications_page(ui, &theme, args),
                        Tab::Keybinds => keybinds_page(ui, &theme),
                        Tab::Language => language_page(ui, &theme, args),
                        Tab::Advanced => advanced_page(ui, &theme, args),
                        Tab::About => about_page(ui, &theme, args),
                        Tab::Client => {
                            customize::overview(ui, &theme, state, args, &mut theme_changed)
                        }
                        Tab::ClientTheme => {
                            customize::theme_editor(ui, &theme, state, args, &mut theme_changed)
                        }
                        Tab::ClientLayout => {
                            customize::layout_editor(ui, &theme, state, args, &mut theme_changed)
                        }
                        Tab::ClientAudio => customize::audio_editor(ui, &theme, args),
                    }

                    if theme_changed {
                        changed = true;
                        *args.theme_changed = true;
                    }
                    ui.add_space(24.0);
                });
            {
                use std::sync::OnceLock;
                static LAST: OnceLock<std::sync::Mutex<(u32, u32)>> = OnceLock::new();
                let gate = LAST.get_or_init(|| std::sync::Mutex::new((0, 0)));
                let mut last = gate.lock().unwrap_or_else(|e| e.into_inner());
                let key = (state.tab as u32, scroll.content_size.x as u32);
                if *last != key {
                    *last = key;
                    if scroll.content_size.x > page_width + 1.0 {
                        tracing::warn!(
                            tab = ?state.tab,
                            content_w = scroll.content_size.x,
                            page_w = page_width,
                            "settings content overflows its column"
                        );
                    }
                }
            }

            // Saved/error toast inside the modal.
            if let Some((text, at)) = &state.flash {
                if at.elapsed().as_secs_f32() < 2.5 {
                    egui::Area::new(egui::Id::unique("settings-flash"))
                        .anchor(Align2::CENTER_BOTTOM, Vec2::new(0.0, -24.0))
                        .order(egui::Order::Tooltip)
                        .show(ctx, |ui| {
                            egui::Frame::NONE
                                .fill(theme.palette.bg_elevated.0)
                                .stroke(Stroke::new(1.0, theme.palette.accent.alpha(0.6)))
                                .corner_radius(CornerRadius::same(6))
                                .inner_margin(egui::Margin::symmetric(14, 8))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(text).size(13.0).color(theme.palette.text.0),
                                    );
                                });
                        });
                }
            }
        });

    if state.open
        && !popup_was_open
        && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
    {
        state.open = false;
    }

    changed
}

// ------------------------------------------------------------------ pages --

fn account_page(ui: &mut Ui, theme: &Theme, args: &mut Args<'_>, changed: &mut bool) {
    let m = &theme.metrics;
    let name = args
        .me
        .map(|u| u.display_name().to_string())
        .unwrap_or_else(|| "Не в сети".into());
    egui::Frame::NONE
        .fill(theme.palette.bg_panel.alpha(0.5))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(egui::Margin::same(16))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(80.0), Sense::hover());
                let avatar_url = args.me.and_then(|u| u.avatar_url(128));
                crate::ui::face(
                    ui,
                    rect,
                    &name,
                    crate::ui::name_color(&name),
                    avatar_url.as_deref(),
                );
                ui.add_space(14.0);
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new(&name)
                            .font(crate::ui::bold(20.0))
                            .color(theme.palette.text.0),
                    );
                    if let Some(me) = args.me {
                        ui.label(
                            RichText::new(me.handle())
                                .size(14.0)
                                .color(theme.palette.text_muted.0),
                        );
                        ui.label(
                            RichText::new(format!("ID: {}", me.id.0))
                                .size(12.0)
                                .color(theme.palette.text_faint.0),
                        );
                    }
                    ui.add_space(6.0);
                    let (dot, label) = match args.connection {
                        ConnectionStatus::Ready => (theme.palette.status_online.0, "В сети"),
                        ConnectionStatus::Connecting | ConnectionStatus::Identifying => {
                            (theme.palette.status_idle.0, "Подключение")
                        }
                        ConnectionStatus::Resuming => {
                            (theme.palette.status_idle.0, "Возобновление")
                        }
                        ConnectionStatus::Reconnecting { .. } => {
                            (theme.palette.status_idle.0, "Переподключение")
                        }
                        ConnectionStatus::Closed(_) => {
                            (theme.palette.status_dnd.0, "Нет связи со шлюзом")
                        }
                    };
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                        ui.painter().circle_filled(r.center(), 4.0, dot);
                        ui.label(
                            RichText::new(label)
                                .size(13.0)
                                .color(theme.palette.text_muted.0),
                        );
                    });
                });
            });
        });
    ui.add_space(16.0);

    editors::heading(ui, theme, "Сессия");
    let mut store = args.prefs.remember_token;
    if editors::toggle_row(
        ui,
        theme,
        "Запомнить меня",
        if cfg!(target_os = "windows") {
            "Токен шифруется через Windows DPAPI в prefs.json и подставляется при запуске"
        } else {
            "Токен хранится в prefs.json (права 0600) и подставляется при запуске"
        },
        &mut store,
    ) {
        args.prefs.remember_token = store;
        if !store {
            args.prefs.token.clear();
        }
        args.prefs.save();
    }
    editors::toggle_row(
        ui,
        theme,
        "Показывать ввод в реальном времени",
        "Клиент отправляет индикатор набора текста в текущий канал",
        &mut args.prefs.ui.show_typing,
    );

    ui.add_space(8.0);
    if editors::accent_button(ui, theme, "Выйти из аккаунта", true) {
        *args.logout = true;
    }
    let _ = m;
    let _ = changed;
}

fn profile_page(ui: &mut Ui, theme: &Theme, state: &mut SettingsState, args: &mut Args<'_>) {
    let name = args
        .me
        .map(|u| u.display_name().to_string())
        .unwrap_or_else(|| "—".into());
    if !state.profile_name_synced {
        if let Some(me) = args.me {
            state.profile_name_draft = me
                .global_name
                .clone()
                .unwrap_or_else(|| me.username.clone());
            state.profile_name_synced = true;
        }
    }
    editors::heading(ui, theme, "Отображаемое имя");
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut state.profile_name_draft)
                .id(egui::Id::unique("profile-display-name"))
                .hint_text("Отображаемое имя")
                .desired_width(280.0),
        );
        let can_save = args.me.is_some() && !state.profile_name_draft.trim().is_empty();
        if editors::accent_button(ui, theme, "Сохранить", can_save) {
            *args.edit_profile = Some(state.profile_name_draft.trim().to_string());
            state.flash("Запрос на обновление профиля отправлен");
        }
    });
    ui.add_space(12.0);
    editors::note(
        ui,
        theme,
        "Аватар и баннер по-прежнему редактируются в официальном клиенте Discord.",
    );
    editors::heading(ui, theme, "Предпросмотр");
    let card = egui::Frame::NONE
        .fill(theme.palette.bg_panel.alpha(0.6))
        .corner_radius(CornerRadius::same(8));
    card.show(ui, |ui| {
        ui.set_min_width(320.0);
        let (banner, _) = ui.allocate_exact_size(Vec2::new(320.0, 60.0), Sense::hover());
        ui.painter()
            .rect_filled(banner, CornerRadius::same(8), theme.palette.accent.0);
        let avatar_pos = Pos2::new(banner.min.x + 30.0, banner.max.y);
        ui.painter()
            .circle_filled(avatar_pos, 26.0, theme.palette.bg_panel.0);
        let avatar_url = args.me.and_then(|u| u.avatar_url(128));
        crate::ui::face(
            ui,
            Rect::from_center_size(avatar_pos, Vec2::splat(44.0)),
            &name,
            crate::ui::name_color(&name),
            avatar_url.as_deref(),
        );
        ui.add_space(34.0);
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            ui.vertical(|ui| {
                ui.label(
                    RichText::new(&name)
                        .font(crate::ui::bold(18.0))
                        .color(theme.palette.text.0),
                );
                if let Some(me) = args.me {
                    ui.label(
                        RichText::new(me.handle())
                            .size(13.0)
                            .color(theme.palette.text_muted.0),
                    );
                }
            });
        });
        ui.add_space(10.0);
    });
}

fn privacy_page(ui: &mut Ui, theme: &Theme, state: &mut SettingsState, args: &mut Args<'_>) {
    editors::note(
        ui,
        theme,
        "Параметры приватности хранятся на стороне Discord; здесь только локальная безопасность клиента.",
    );
    editors::heading(ui, theme, "Локальная безопасность");
    let mut store = args.prefs.remember_token;
    if editors::toggle_row(
        ui,
        theme,
        "Хранить токен на диске",
        if cfg!(target_os = "windows") {
            "На Windows токен шифруется DPAPI; выключите на общих компьютерах"
        } else {
            "Выключите на общих компьютерах — токен будет жить только до выхода"
        },
        &mut store,
    ) {
        args.prefs.remember_token = store;
        if !store {
            args.prefs.token.clear();
        }
        args.prefs.save();
    }
    ui.add_space(10.0);
    editors::heading(ui, theme, "Кэш медиафайлов");
    editors::note(
        ui,
        theme,
        "Аватары, иконки серверов и картинки из чата кэшируются в %TEMP%\\nexus-avatars (лимит 100 МиБ / 400 файлов).",
    );
    if editors::plain_button(ui, theme, "Очистить кэш изображений") {
        crate::ui::images::clear_cache();
        state.flash("Кэш изображений очищен");
    }
}

fn apps_page(ui: &mut Ui, theme: &Theme) {
    editors::note(
        ui,
        theme,
        "OAuth-приложения, у которых есть доступ к аккаунту, управляются в веб-версии Discord.",
    );
    editors::heading(ui, theme, "Подключения");
    ui.label(
        RichText::new("Нет подключённых приложений, о которых знает клиент.")
            .size(13.0)
            .color(theme.palette.text_muted.0),
    );
}

fn devices_page(ui: &mut Ui, theme: &Theme, args: &mut Args<'_>) {
    editors::note(
        ui,
        theme,
        "Активная сессия. Остальные устройства можно завершить в официальном клиенте.",
    );
    editors::heading(ui, theme, "Это устройство");
    let host = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Windows".into());
    egui::Frame::NONE
        .fill(theme.palette.bg_panel.alpha(0.5))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            ui.label(
                RichText::new(format!("Nexus · {host} · Windows"))
                    .font(crate::ui::bold(14.0))
                    .color(theme.palette.text.0),
            );
            ui.label(
                RichText::new(match args.connection {
                    ConnectionStatus::Ready => "Gateway v10 · подключено",
                    _ => "Gateway v10 · соединение устанавливается",
                })
                .size(12.0)
                .color(theme.palette.text_muted.0),
            );
        });
}

/// Appearance: theme cards first (this is where theme choice now lives), then
/// the display options Discord keeps on the same page.
fn appearance_page(
    ui: &mut Ui,
    theme: &Theme,
    state: &mut SettingsState,
    args: &mut Args<'_>,
    changed: &mut bool,
    page_width: f32,
) {
    editors::heading(ui, theme, "Тема");
    let active = args.themes.active;
    let mut picked: Option<(usize, String)> = None;

    // Explicit grid: wrapping inside a scroll area is unreliable, and a row of
    // eight cards ran off the right edge.
    let card_w = 184.0;
    let columns = ((page_width / (card_w + 16.0)).floor() as usize).max(1);
    let total = args.themes.themes.len();
    for row_start in (0..total).step_by(columns) {
        let row_end = (row_start + columns).min(total);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            for (offset, card_theme) in args.themes.themes[row_start..row_end].iter().enumerate() {
                let index = row_start + offset;
                let selected = index == active;
                ui.vertical(|ui| {
                    ui.set_width(card_w);
                    if editors::theme_preview(ui, card_theme, Vec2::new(card_w, 110.0), selected)
                        && !selected
                    {
                        picked = Some((index, card_theme.name.clone()));
                    }
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(&card_theme.name)
                                .font(crate::ui::bold(13.0))
                                .color(if selected {
                                    theme.text_strong()
                                } else {
                                    theme.palette.text_muted.0
                                }),
                        );
                        if selected {
                            ui.label(
                                RichText::new("• выбрана")
                                    .size(11.0)
                                    .color(theme.palette.accent.0),
                            );
                        }
                    });
                });
            }
        });
        ui.add_space(12.0);
    }

    if let Some((index, name)) = picked {
        args.themes.active = index;
        args.prefs.theme = name;
        *changed = true;
    }

    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if editors::plain_button(ui, theme, "Открыть папку тем") {
            let dir = crate::theme::theme_dir();
            let _ = std::fs::create_dir_all(&dir);
            open_folder(&dir);
        }
        if editors::plain_button(ui, theme, "Перезагрузить с диска") {
            let n = args.themes.reload();
            state.flash(format!("Перечитано тем: {n}"));
        }
        if editors::plain_button(ui, theme, "Экспорт темы...") {
            let suggested = format!(
                "{}.toml",
                args.themes
                    .active_theme()
                    .name
                    .to_lowercase()
                    .replace(' ', "-")
            );
            if let Some(path) = save_toml_dialog(&suggested) {
                match args.themes.active_theme().export_to_path(&path) {
                    Ok(()) => state.flash(format!("Экспортировано: {}", path.display())),
                    Err(e) => state.flash(format!("Ошибка экспорта: {e}")),
                }
            }
        }
        if editors::plain_button(ui, theme, "Импорт темы...") {
            if let Some(path) = pick_toml_dialog() {
                match args.themes.import_from_path(&path) {
                    Ok(name) => {
                        args.prefs.theme = name.clone();
                        *changed = true;
                        state.flash(format!("Импортирована тема: {name}"));
                    }
                    Err(e) => state.flash(format!("Ошибка импорта: {e}")),
                }
            }
        }
    });
    ui.add_space(10.0);
    if editors::plain_button(ui, theme, "Настроить выбранную тему") {
        state.tab = Tab::ClientTheme;
    }
    ui.add_space(16.0);

    editors::heading(ui, theme, "Отображение сообщений");
    let mut compact = args.prefs.ui.compact;
    if editors::toggle_row(
        ui,
        theme,
        "Компактный режим",
        "Меньше отступов между сообщениями, больше строк на экране",
        &mut compact,
    ) {
        args.prefs.ui.compact = compact;
        *changed = true;
    }
    if editors::float_row(
        ui,
        theme,
        "Масштаб интерфейса",
        &mut args.prefs.ui.scale,
        0.8..=1.3,
        "×",
    ) {
        *changed = true;
    }
    if editors::float_row(
        ui,
        theme,
        "Размер текста сообщений",
        &mut args.prefs.ui.message_font_scale,
        0.85..=1.3,
        "×",
    ) {
        *changed = true;
    }
    let mut h24 = args.prefs.ui.clock_24h;
    if editors::toggle_row(
        ui,
        theme,
        "24-часовой формат",
        "Показывать время в сообщениях как 21:45",
        &mut h24,
    ) {
        args.prefs.ui.clock_24h = h24;
    }
    let mut motion = args.prefs.ui.reduce_motion;
    if editors::toggle_row(
        ui,
        theme,
        "Уменьшить анимации",
        "Отключает плавные переходы при наведении и появлении",
        &mut motion,
    ) {
        args.prefs.ui.reduce_motion = motion;
    }
}

fn voice_page(ui: &mut Ui, theme: &Theme, state: &mut SettingsState, args: &mut Args<'_>) {
    let snap = args.audio.snapshot();
    state.sync_devices(args.audio, &snap);
    if state.devices_refresh_requested {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(20));
    }

    editors::heading(ui, theme, "Устройства");
    let current_in: Option<&str> = args.prefs.input_device.as_deref();
    let display_in = current_in.unwrap_or("Системный по умолчанию");
    let mut pick_in: Option<Option<String>> = None;
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Микрофон")
                .size(13.0)
                .color(theme.palette.text_muted.0),
        );
        egui::ComboBox::from_id_salt("mic-device")
            .selected_text(short(display_in, 42))
            .width(360.0)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(current_in.is_none(), "Системный по умолчанию")
                    .clicked()
                {
                    pick_in = Some(None);
                }
                for device in &state.cached_inputs {
                    let label = format!(
                        "{}{}",
                        device.name,
                        if device.is_default {
                            " (по умолчанию)"
                        } else {
                            ""
                        }
                    );
                    if ui
                        .selectable_label(
                            current_in == Some(device.name.as_str()),
                            short(&label, 60),
                        )
                        .clicked()
                    {
                        pick_in = Some(Some(device.name.clone()));
                    }
                }
            });
    });
    if let Some(chosen) = pick_in {
        if chosen.as_deref() != args.prefs.input_device.as_deref() {
            args.prefs.input_device = chosen.clone();
            args.audio.select_input(chosen);
            args.prefs.save();
        }
    }

    let current_out: Option<&str> = args.prefs.output_device.as_deref();
    let display_out = current_out.unwrap_or("Системный по умолчанию");
    let mut pick_out: Option<Option<String>> = None;
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Динамики")
                .size(13.0)
                .color(theme.palette.text_muted.0),
        );
        egui::ComboBox::from_id_salt("out-device")
            .selected_text(short(display_out, 42))
            .width(360.0)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(current_out.is_none(), "Системный по умолчанию")
                    .clicked()
                {
                    pick_out = Some(None);
                }
                for device in &state.cached_outputs {
                    let label = format!(
                        "{}{}",
                        device.name,
                        if device.is_default {
                            " (по умолчанию)"
                        } else {
                            ""
                        }
                    );
                    if ui
                        .selectable_label(
                            current_out == Some(device.name.as_str()),
                            short(&label, 60),
                        )
                        .clicked()
                    {
                        pick_out = Some(Some(device.name.clone()));
                    }
                }
            });
    });
    if let Some(chosen) = pick_out {
        if chosen.as_deref() != args.prefs.output_device.as_deref() {
            args.prefs.output_device = chosen.clone();
            args.audio.select_output(chosen);
            args.prefs.save();
        }
    }

    ui.add_space(6.0);
    if editors::plain_button(ui, theme, "Обновить список устройств") {
        state.request_devices(args.audio);
        state.flash("Список устройств обновлён");
    }

    ui.add_space(10.0);
    if editors::float_row(
        ui,
        theme,
        "Громкость вывода",
        &mut args.prefs.volume,
        0.0..=1.5,
        "",
    ) {
        args.audio.set_volume(args.prefs.volume);
    }

    let mut ptt = args.prefs.push_to_talk;
    if editors::toggle_row(
        ui,
        theme,
        "Рация (Push-to-Talk)",
        "Передавать голос только при удержании Пробела (вне поля ввода)",
        &mut ptt,
    ) {
        args.prefs.push_to_talk = ptt;
        args.audio.set_ptt(ptt, false);
    }

    ui.add_space(8.0);
    editors::heading(ui, theme, "Обработка микрофона");
    editors::note(
        ui,
        theme,
        "Полный набор фильтров — на странице «Обработка звука» в разделе NEXUS.",
    );
    if editors::plain_button(ui, theme, "Открыть обработку звука") {
        state.tab = Tab::ClientAudio;
    }
}

fn notifications_page(ui: &mut Ui, theme: &Theme, args: &mut Args<'_>) {
    editors::heading(ui, theme, "Уведомления");
    editors::toggle_row(
        ui,
        theme,
        "Подсвечивать упоминания",
        "Сообщения с @упоминанием получают цветную подложку",
        &mut args.prefs.ui.highlight_mentions,
    );
    editors::toggle_row(
        ui,
        theme,
        "Мигать на панели задач",
        "Привлекать внимание к окну при ЛС или @упоминании, если окно не в фокусе",
        &mut args.prefs.ui.notify_flash,
    );
    editors::toggle_row(
        ui,
        theme,
        "Звуковой сигнал",
        "Воспроизводить системный звук при входящем ЛС или @упоминании",
        &mut args.prefs.ui.notify_sound,
    );
}

fn keybinds_page(ui: &mut Ui, theme: &Theme) {
    editors::heading(ui, theme, "Быстрые действия");
    let rows = [
        ("Ctrl + K", "Быстрый переход к каналу"),
        ("Ctrl + F", "Поиск по сообщениям"),
        ("Esc", "Закрыть настройки"),
        ("Ctrl + Shift + M", "Выключить микрофон"),
        ("Ctrl + Shift + D", "Выключить звук"),
        ("Shift + Enter", "Новая строка в сообщении"),
        ("Enter", "Отправить сообщение"),
    ];
    for (keys, what) in rows {
        ui.horizontal(|ui| {
            egui::Frame::NONE
                .fill(theme.palette.bg_panel.alpha(0.7))
                .corner_radius(CornerRadius::same(4))
                .inner_margin(egui::Margin::symmetric(8, 4))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(keys)
                            .font(FontId::monospace(12.0))
                            .color(theme.palette.text.0),
                    );
                });
            ui.add_space(10.0);
            ui.label(
                RichText::new(what)
                    .size(13.0)
                    .color(theme.palette.text_muted.0),
            );
        });
    }
}

fn language_page(ui: &mut Ui, theme: &Theme, args: &mut Args<'_>) {
    egui::ComboBox::from_id_salt("language")
        .selected_text("Русский")
        .show_ui(ui, |ui| {
            ui.label(
                RichText::new("Русский (единственный язык сборки)")
                    .size(12.0)
                    .color(theme.palette.text_faint.0),
            );
        });
    ui.add_space(10.0);
    editors::heading(ui, theme, "Формат");
    let mut h24 = args.prefs.ui.clock_24h;
    if editors::toggle_row(ui, theme, "24-часовое время", "", &mut h24) {
        args.prefs.ui.clock_24h = h24;
    }
}

fn advanced_page(ui: &mut Ui, theme: &Theme, args: &mut Args<'_>) {
    let snap = args.audio.snapshot();
    editors::heading(ui, theme, "Сеть и отладка");
    ui.label(
        RichText::new(format!(
            "Gateway: {}\nREST: v10 · rate-limiter с бакетами\nАудио: {}",
            match args.connection {
                ConnectionStatus::Ready => "подключён",
                ConnectionStatus::Connecting => "подключение",
                ConnectionStatus::Identifying => "идентификация",
                ConnectionStatus::Resuming => "возобновление",
                ConnectionStatus::Reconnecting { .. } => "переподключение",
                ConnectionStatus::Closed(_) => "закрыт",
            },
            snap.codec_name
        ))
        .size(12.5)
        .color(theme.palette.text_muted.0),
    );
    ui.add_space(10.0);
    if editors::plain_button(ui, theme, "Открыть папку конфигурации") {
        let dir = crate::theme::config_dir();
        let _ = std::fs::create_dir_all(&dir);
        open_folder(&dir);
    }
}

fn about_page(ui: &mut Ui, theme: &Theme, args: &mut Args<'_>) {
    let snap = args.audio.snapshot();
    ui.label(
        RichText::new(format!("Nexus {}", env!("CARGO_PKG_VERSION")))
            .font(crate::ui::bold(18.0))
            .color(theme.palette.text.0),
    );
    ui.add_space(4.0);
    ui.label(
        RichText::new("Rust · egui · собственный DSP · тема TOML")
            .size(13.0)
            .color(theme.palette.text_muted.0),
    );
    ui.add_space(14.0);
    editors::heading(ui, theme, "Диагностика");
    let total_rx = snap.jitter_stats.received + snap.jitter_stats.lost;
    let loss_pct = if total_rx > 0 {
        (snap.jitter_stats.lost as f64 / total_rx as f64) * 100.0
    } else {
        0.0
    };
    let dave_label = if snap.dave_active {
        match &snap.dave_privacy_code {
            Some(code) => format!("v{} активен (код: {code})", snap.dave_protocol_version),
            None => format!("v{} активен", snap.dave_protocol_version),
        }
    } else if snap.dave_protocol_version > 0 {
        format!("v{} согласование", snap.dave_protocol_version)
    } else {
        "не активен".into()
    };
    let img_count = crate::ui::images::cached_count();
    ui.label(
        RichText::new(format!(
            "Аудиоустройства: {}\nКодек: {}\nDAVE E2EE: {}\nПинг голоса: {} мс\nПакетов отправлено: {}\nПакетов получено: {}\nПотерь: {:.1}% · переупорядочено: {}\nREST 429 лимитов: {}\nТекстур в кэше: {}",
            if snap.is_running { "открыты" } else { "нет доступа" },
            snap.codec_name,
            dave_label,
            snap.voice_ping_ms,
            snap.frames_sent,
            snap.rtp_packets_in,
            loss_pct,
            snap.jitter_stats.reordered,
            args.rate_limit_hits,
            img_count,
        ))
        .size(12.5)
        .color(theme.palette.text_muted.0),
    );
}

#[cfg(target_os = "windows")]
fn pick_toml_dialog() -> Option<std::path::PathBuf> {
    use std::ffi::c_void;
    #[repr(C)]
    struct OpenFileNameW {
        l_struct_size: u32,
        hwnd_owner: *mut c_void,
        h_instance: *mut c_void,
        lpstr_filter: *const u16,
        lpstr_custom_filter: *mut u16,
        n_max_cust_filter: u32,
        n_filter_index: u32,
        lpstr_file: *mut u16,
        n_max_file: u32,
        lpstr_file_title: *mut u16,
        n_max_file_title: u32,
        lpstr_initial_dir: *const u16,
        lpstr_title: *const u16,
        flags: u32,
        n_file_offset: u16,
        n_file_extension: u16,
        lpstr_def_ext: *const u16,
        l_cust_data: usize,
        lpfn_hook: *const c_void,
        lp_template_name: *const u16,
        pv_reserved: *mut c_void,
        dw_reserved: u32,
        flags_ex: u32,
    }
    #[link(name = "comdlg32")]
    unsafe extern "system" {
        fn GetOpenFileNameW(lpofn: *mut OpenFileNameW) -> i32;
    }
    let mut buf = vec![0u16; 1024];
    let title: Vec<u16> = "Импорт темы Nexus\0".encode_utf16().collect();
    let filter: Vec<u16> = "TOML Themes\0*.toml\0All Files\0*.*\0\0"
        .encode_utf16()
        .collect();
    let mut ofn = OpenFileNameW {
        l_struct_size: std::mem::size_of::<OpenFileNameW>() as u32,
        hwnd_owner: std::ptr::null_mut(),
        h_instance: std::ptr::null_mut(),
        lpstr_filter: filter.as_ptr(),
        lpstr_custom_filter: std::ptr::null_mut(),
        n_max_cust_filter: 0,
        n_filter_index: 1,
        lpstr_file: buf.as_mut_ptr(),
        n_max_file: buf.len() as u32,
        lpstr_file_title: std::ptr::null_mut(),
        n_max_file_title: 0,
        lpstr_initial_dir: std::ptr::null(),
        lpstr_title: title.as_ptr(),
        flags: 0x0008_1008, // EXPLORER | FILEMUSTEXIST | NOCHANGEDIR
        n_file_offset: 0,
        n_file_extension: 0,
        lpstr_def_ext: std::ptr::null(),
        l_cust_data: 0,
        lpfn_hook: std::ptr::null(),
        lp_template_name: std::ptr::null(),
        pv_reserved: std::ptr::null_mut(),
        dw_reserved: 0,
        flags_ex: 0,
    };
    if unsafe { GetOpenFileNameW(&mut ofn) } == 0 {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(std::path::PathBuf::from(String::from_utf16_lossy(
        &buf[..end],
    )))
}

#[cfg(not(target_os = "windows"))]
fn pick_toml_dialog() -> Option<std::path::PathBuf> {
    None
}

#[cfg(target_os = "windows")]
fn save_toml_dialog(suggested: &str) -> Option<std::path::PathBuf> {
    use std::ffi::c_void;
    #[repr(C)]
    struct OpenFileNameW {
        l_struct_size: u32,
        hwnd_owner: *mut c_void,
        h_instance: *mut c_void,
        lpstr_filter: *const u16,
        lpstr_custom_filter: *mut u16,
        n_max_cust_filter: u32,
        n_filter_index: u32,
        lpstr_file: *mut u16,
        n_max_file: u32,
        lpstr_file_title: *mut u16,
        n_max_file_title: u32,
        lpstr_initial_dir: *const u16,
        lpstr_title: *const u16,
        flags: u32,
        n_file_offset: u16,
        n_file_extension: u16,
        lpstr_def_ext: *const u16,
        l_cust_data: usize,
        lpfn_hook: *const c_void,
        lp_template_name: *const u16,
        pv_reserved: *mut c_void,
        dw_reserved: u32,
        flags_ex: u32,
    }
    #[link(name = "comdlg32")]
    unsafe extern "system" {
        fn GetSaveFileNameW(lpofn: *mut OpenFileNameW) -> i32;
    }
    let mut buf = vec![0u16; 1024];
    for (i, ch) in suggested.encode_utf16().take(1000).enumerate() {
        buf[i] = ch;
    }
    let title: Vec<u16> = "Экспорт темы Nexus\0".encode_utf16().collect();
    let filter: Vec<u16> = "TOML Themes\0*.toml\0\0".encode_utf16().collect();
    let def_ext: Vec<u16> = "toml\0".encode_utf16().collect();
    let mut ofn = OpenFileNameW {
        l_struct_size: std::mem::size_of::<OpenFileNameW>() as u32,
        hwnd_owner: std::ptr::null_mut(),
        h_instance: std::ptr::null_mut(),
        lpstr_filter: filter.as_ptr(),
        lpstr_custom_filter: std::ptr::null_mut(),
        n_max_cust_filter: 0,
        n_filter_index: 1,
        lpstr_file: buf.as_mut_ptr(),
        n_max_file: buf.len() as u32,
        lpstr_file_title: std::ptr::null_mut(),
        n_max_file_title: 0,
        lpstr_initial_dir: std::ptr::null(),
        lpstr_title: title.as_ptr(),
        flags: 0x0008_000A, // EXPLORER | OVERWRITEPROMPT | NOCHANGEDIR
        n_file_offset: 0,
        n_file_extension: 0,
        lpstr_def_ext: def_ext.as_ptr(),
        l_cust_data: 0,
        lpfn_hook: std::ptr::null(),
        lp_template_name: std::ptr::null(),
        pv_reserved: std::ptr::null_mut(),
        dw_reserved: 0,
        flags_ex: 0,
    };
    if unsafe { GetSaveFileNameW(&mut ofn) } == 0 {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(std::path::PathBuf::from(String::from_utf16_lossy(
        &buf[..end],
    )))
}

#[cfg(not(target_os = "windows"))]
fn save_toml_dialog(_suggested: &str) -> Option<std::path::PathBuf> {
    None
}

fn open_folder(dir: &std::path::Path) {
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("explorer").arg(dir).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(dir).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
}

fn short(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(n.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nexus_audio::EngineConfig;
    use std::time::Duration;

    fn run_ui_cleared(
        ctx: &egui::Context,
        raw_input: egui::RawInput,
        f: impl FnMut(&mut egui::Ui),
    ) -> egui::FullOutput {
        let mut out = ctx.run_ui(raw_input, f);
        out.textures_delta.clear();
        out
    }

    fn test_args<'a>(
        theme: Theme,
        themes: &'a mut ThemeManager,
        prefs: &'a mut Prefs,
        audio: &'a AudioHandle,
        logout: &'a mut bool,
        theme_changed: &'a mut bool,
        edit_profile: &'a mut Option<String>,
    ) -> Args<'a> {
        Args {
            theme,
            themes,
            prefs,
            audio,
            me: None,
            connection: &ConnectionStatus::Ready,
            logout,
            theme_changed,
            edit_profile,
            rate_limit_hits: 0,
        }
    }

    #[test]
    fn voice_tab_async_device_loading_and_default_selection_and_esc_vs_combobox() {
        let ctx = egui::Context::default();
        crate::ui::install_fonts(&ctx);
        let dir = std::env::temp_dir().join(format!("nexus-test-themes-{}", std::process::id()));
        let mut themes = ThemeManager::new(dir);
        let theme = themes.active_theme().clone();
        let mut prefs = Prefs::default();
        assert!(prefs.input_device.is_none());
        let audio = AudioHandle::spawn(EngineConfig::default());
        let mut state = SettingsState::default();
        state.open_tab(Tab::Voice);

        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1100.0, 760.0));

        // Run frames until background device enumeration completes via devices_gen.
        let deadline = Instant::now() + Duration::from_secs(5);
        while !state.devices_loaded && Instant::now() < deadline {
            let mut logout = false;
            let mut theme_changed = false;
            let mut edit_profile = None;
            let mut args = test_args(
                theme.clone(),
                &mut themes,
                &mut prefs,
                &audio,
                &mut logout,
                &mut theme_changed,
                &mut edit_profile,
            );
            let _ = run_ui_cleared(
                &ctx,
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    let _ = window(ui.ctx(), &mut state, &mut args);
                },
            );
            if !state.devices_loaded {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        assert!(
            state.devices_loaded,
            "devices should load asynchronously via AudioHandle"
        );
        assert!(state.devices_gen >= 1);
        // Default selection remains None (never overwritten by AudioSnapshot::mic_name).
        assert!(prefs.input_device.is_none());
        assert!(prefs.output_device.is_none());

        // Open the language ComboBox (deterministic position at top of Tab::Language)
        // and verify Esc closes the popup without closing Settings.
        state.open_tab(Tab::Language);
        let mut logout = false;
        let mut theme_changed = false;
        let mut edit_profile = None;
        {
            let mut args = test_args(
                theme.clone(),
                &mut themes,
                &mut prefs,
                &audio,
                &mut logout,
                &mut theme_changed,
                &mut edit_profile,
            );
            let _ = run_ui_cleared(
                &ctx,
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    let _ = window(ui.ctx(), &mut state, &mut args);
                },
            );
        }
        // Open ComboBox popup programmatically on the language ComboBox id or click it.
        // Look up the ComboBox rect in the page area: language ComboBox is right under the title.
        let combo_id = egui::Id::unique("language");
        egui::Popup::open_id(&ctx, combo_id);
        // Render one frame so popup is registered open in egui memory.
        {
            let mut edit_profile = None;
            let mut args = test_args(
                theme.clone(),
                &mut themes,
                &mut prefs,
                &audio,
                &mut logout,
                &mut theme_changed,
                &mut edit_profile,
            );
            let _ = run_ui_cleared(
                &ctx,
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    let _ = window(ui.ctx(), &mut state, &mut args);
                },
            );
        }
        assert!(egui::Popup::is_any_open(&ctx));

        // Press Escape while popup is open: Settings must stay open!
        {
            let mut edit_profile = None;
            let mut args = test_args(
                theme.clone(),
                &mut themes,
                &mut prefs,
                &audio,
                &mut logout,
                &mut theme_changed,
                &mut edit_profile,
            );
            let mut esc = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            esc.events.push(egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            });
            let _ = run_ui_cleared(&ctx, esc, |ui| {
                let _ = window(ui.ctx(), &mut state, &mut args);
            });
        }
        assert!(
            state.open,
            "Escape with open ComboBox popup must NOT close Settings"
        );

        // Close popup if still open, then press Escape again: now Settings closes!
        egui::Popup::close_all(&ctx);
        {
            let mut edit_profile = None;
            let mut args = test_args(
                theme.clone(),
                &mut themes,
                &mut prefs,
                &audio,
                &mut logout,
                &mut theme_changed,
                &mut edit_profile,
            );
            let mut esc = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            esc.events.push(egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            });
            let _ = run_ui_cleared(&ctx, esc, |ui| {
                let _ = window(ui.ctx(), &mut state, &mut args);
            });
        }
        assert!(!state.open, "Escape with no open popup must close Settings");
    }

    #[test]
    fn volume_slider_does_not_spam_set_volume_when_unchanged() {
        let ctx = egui::Context::default();
        crate::ui::install_fonts(&ctx);
        let dir = std::env::temp_dir().join(format!("nexus-test-vol-{}", std::process::id()));
        let mut themes = ThemeManager::new(dir);
        let theme = themes.active_theme().clone();
        let mut prefs = Prefs::default();
        // Deliberately diverge prefs.volume from audio worker's initial 1.0 snapshot.
        let audio = AudioHandle::spawn(EngineConfig {
            volume: 1.0,
            ..Default::default()
        });
        prefs.volume = 0.42;

        let mut state = SettingsState::default();
        state.open_tab(Tab::Voice);
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1100.0, 760.0));

        // Run several idle frames without touching the slider.
        for _ in 0..5 {
            let mut logout = false;
            let mut theme_changed = false;
            let mut edit_profile = None;
            let mut args = test_args(
                theme.clone(),
                &mut themes,
                &mut prefs,
                &audio,
                &mut logout,
                &mut theme_changed,
                &mut edit_profile,
            );
            let _ = run_ui_cleared(
                &ctx,
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    let _ = window(ui.ctx(), &mut state, &mut args);
                },
            );
            std::thread::sleep(Duration::from_millis(15));
        }

        // Audio worker's snapshot volume must still be 1.0 because SetVolume was NOT spammed.
        assert!(
            (audio.snapshot().volume - 1.0).abs() < 0.01,
            "SetVolume must only fire when the slider changes"
        );
    }
}
