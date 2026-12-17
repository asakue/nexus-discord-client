//! The settings surface: Discord's full-screen dialog with the section rail on
//! the left and one page on the right. Theme selection and every element of the
//! client itself live in the NEXUS group at the bottom of the rail.

use crate::prefs::Prefs;
use crate::theme::{Theme, ThemeManager};
use crate::ui::{customize, editors};
use eframe::egui::{
    self, Align2, CornerRadius, FontId, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2,
};
use nexus_audio::{capture::DeviceInfo, AudioEngine, AudioHandle};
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

    pub fn refresh_devices(&mut self) {
        self.cached_inputs = AudioEngine::input_devices();
        self.cached_outputs = AudioEngine::output_devices();
        self.devices_loaded = true;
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
    let mut changed = false;
    let screen = eframe::egui::Rect::from_min_max(
        eframe::egui::pos2(
            ctx.content_rect().min.x,
            ctx.content_rect().min.y + crate::ui::titlebar::HEIGHT,
        ),
        ctx.content_rect().max,
    );
    let theme = args.theme.clone();

    egui::Area::new(egui::Id::unique("nexus-settings"))
        .fixed_pos(screen.min)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            let (bg, _) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter()
                .rect_filled(bg, CornerRadius::ZERO, theme.palette.bg_chat.0);

            // Esc closes, like the real client.
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                state.open = false;
            }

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

            // ---------- page ----------
            let mut page_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(Rect::from_min_max(
                        Pos2::new(right.min.x + 40.0, right.min.y + 16.0),
                        Pos2::new(right.max.x - 40.0, right.max.y - 8.0),
                    ))
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );

            // Close button + Esc chip in the top-right corner.
            let close_rect = Rect::from_center_size(
                Pos2::new(right.max.x - 28.0, right.min.y + 26.0),
                Vec2::splat(28.0),
            );
            let close = page_ui.interact(
                close_rect,
                egui::Id::unique("settings-close"),
                Sense::click(),
            );
            page_ui.painter().text(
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
            if close.clicked() || close.hovered() {
                // nothing
            }
            if close.clicked() {
                state.open = false;
            }
            let esc_rect = Rect::from_min_size(
                Pos2::new(right.max.x - 96.0, right.min.y + 16.0),
                Vec2::new(52.0, 22.0),
            );
            page_ui.painter().rect_stroke(
                esc_rect,
                CornerRadius::same(4),
                Stroke::new(1.0, theme.palette.divider.0),
                egui::StrokeKind::Inside,
            );
            page_ui.painter().text(
                esc_rect.center(),
                Align2::CENTER_CENTER,
                "ESC",
                crate::ui::bold(11.0),
                theme.palette.text_muted.0,
            );

            let page_width = (right.width() - 80.0).min(740.0);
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
                        Tab::Profile => profile_page(ui, &theme, args),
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
    editors::toggle_row(
        ui,
        theme,
        "Запомнить меня",
        if cfg!(target_os = "windows") {
            "Токен шифруется через Windows DPAPI в prefs.json и подставляется при запуске"
        } else {
            "Токен хранится в prefs.json (права 0600) и подставляется при запуске"
        },
        &mut args.prefs.remember_token,
    );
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

fn profile_page(ui: &mut Ui, theme: &Theme, args: &mut Args<'_>) {
    let name = args
        .me
        .map(|u| u.display_name().to_string())
        .unwrap_or_else(|| "—".into());
    editors::note(
        ui,
        theme,
        "Профиль берётся из Discord. Изменение имени, аватара и описания пока доступно только в официальном клиенте.",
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
    let cards: Vec<(usize, String)> = args
        .themes
        .themes
        .iter()
        .enumerate()
        .map(|(i, t)| (i, t.name.clone()))
        .collect();
    for chunk in cards.chunks(columns) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            for (index, name) in chunk {
                let selected = *index == active;
                ui.vertical(|ui| {
                    ui.set_width(card_w);
                    let theme_ref = args.themes.themes[*index].clone();
                    if editors::theme_preview(ui, &theme_ref, Vec2::new(card_w, 110.0), selected)
                        && !selected
                    {
                        picked = Some((*index, name.clone()));
                    }
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(name).font(crate::ui::bold(13.0)).color(
                            if selected {
                                theme.text_strong()
                            } else {
                                theme.palette.text_muted.0
                            },
                        ));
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
    }
    editors::float_row(
        ui,
        theme,
        "Масштаб интерфейса",
        &mut args.prefs.ui.scale,
        0.8..=1.3,
        "×",
    );
    editors::float_row(
        ui,
        theme,
        "Размер текста сообщений",
        &mut args.prefs.ui.message_font_scale,
        0.85..=1.3,
        "×",
    );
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
    if !state.devices_loaded {
        state.refresh_devices();
    }
    let snap = args.audio.snapshot();
    editors::heading(ui, theme, "Устройства");
    let inputs = state.cached_inputs.clone();
    let outputs = state.cached_outputs.clone();
    let current_in = args
        .prefs
        .input_device
        .clone()
        .or(snap.mic_name)
        .unwrap_or_else(|| "Системный по умолчанию".into());
    let current_out = args
        .prefs
        .output_device
        .clone()
        .or(snap.speaker_name)
        .unwrap_or_else(|| "Системный по умолчанию".into());

    let mut pick_in = current_in.clone();
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Микрофон")
                .size(13.0)
                .color(theme.palette.text_muted.0),
        );
        egui::ComboBox::from_id_salt("mic-device")
            .selected_text(short(&pick_in, 42))
            .width(360.0)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(
                        pick_in == "Системный по умолчанию",
                        "Системный по умолчанию",
                    )
                    .clicked()
                {
                    pick_in = "Системный по умолчанию".into();
                }
                for device in &inputs {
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
                        .selectable_label(pick_in == device.name, short(&label, 60))
                        .clicked()
                    {
                        pick_in = device.name.clone();
                    }
                }
            });
    });
    if pick_in != current_in {
        let chosen = if pick_in == "Системный по умолчанию" {
            None
        } else {
            Some(pick_in.clone())
        };
        args.prefs.input_device = chosen.clone();
        args.audio.select_input(chosen);
    }

    let mut pick_out = current_out.clone();
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Динамики")
                .size(13.0)
                .color(theme.palette.text_muted.0),
        );
        egui::ComboBox::from_id_salt("out-device")
            .selected_text(short(&pick_out, 42))
            .width(360.0)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(
                        pick_out == "Системный по умолчанию",
                        "Системный по умолчанию",
                    )
                    .clicked()
                {
                    pick_out = "Системный по умолчанию".into();
                }
                for device in &outputs {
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
                        .selectable_label(pick_out == device.name, short(&label, 60))
                        .clicked()
                    {
                        pick_out = device.name.clone();
                    }
                }
            });
    });
    if pick_out != current_out {
        let chosen = if pick_out == "Системный по умолчанию" {
            None
        } else {
            Some(pick_out.clone())
        };
        args.prefs.output_device = chosen.clone();
        args.audio.select_output(chosen);
    }

    ui.add_space(6.0);
    if editors::plain_button(ui, theme, "Обновить список устройств") {
        state.refresh_devices();
        state.flash("Список устройств обновлён");
    }

    ui.add_space(10.0);
    editors::float_row(
        ui,
        theme,
        "Громкость вывода",
        &mut args.prefs.volume,
        0.0..=1.5,
        "",
    );
    if (snap.volume - args.prefs.volume).abs() > 0.001 {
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
    editors::note(
        ui,
        theme,
        "Клиент не отправляет системные уведомления; непрочитанные и упоминания видны в интерфейсе.",
    );
    editors::toggle_row(
        ui,
        theme,
        "Подсвечивать упоминания",
        "Сообщения с @упоминанием получают цветную подложку",
        &mut args.prefs.ui.highlight_mentions,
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
    ui.label(
        RichText::new(format!(
            "Аудиоустройства: {}\nКодек: {}\nПакетов отправлено: {}\nПакетов получено: {}\nПотерь: {:.1}%",
            if snap.is_running { "открыты" } else { "нет доступа" },
            snap.codec_name,
            snap.frames_sent,
            snap.rtp_packets_in,
            loss_pct,
        ))
        .size(12.5)
        .color(theme.palette.text_muted.0),
    );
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
