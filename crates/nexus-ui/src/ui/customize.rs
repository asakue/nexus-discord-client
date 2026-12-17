//! NEXUS client settings: full control over the interface. Every colour token,
//! every layout dimension, every element switch and the audio chain is editable
//! here, and all of it applies live.

use crate::prefs::UiPrefs;
use crate::theme::{Color, Theme};
use crate::ui::{editors, settings};
use crate::widgets;
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2,
};

/// Landing page of the client section: status, live preview and shortcuts.
pub fn overview(
    ui: &mut Ui,
    theme: &Theme,
    state: &mut settings::SettingsState,
    args: &mut settings::Args<'_>,
    changed: &mut bool,
) {
    editors::note(
        ui,
        theme,
        "Этот раздел управляет самим клиентом, а не аккаунтом Discord: цвета, размеры, \
         элементы, звук и темы. Любое изменение применяется сразу; кнопка «Сохранить» \
         записывает тему в TOML.",
    );

    editors::heading(ui, theme, "Текущая тема");
    egui::Frame::NONE
        .fill(theme.palette.bg_panel.alpha(0.55))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(egui::Margin::same(14))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(&theme.name)
                        .font(crate::ui::bold(18.0))
                        .color(theme.palette.text.0),
                );
                ui.label(
                    RichText::new(if theme.dark {
                        "тёмная"
                    } else {
                        "светлая"
                    })
                    .size(12.0)
                    .color(theme.palette.text_faint.0),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if editors::plain_button(ui, theme, "Редактировать цвета") {
                        state.tab = settings::Tab::ClientTheme;
                    }
                });
            });
            ui.add_space(8.0);
            let swatches = theme.swatches();
            let (rect, _) = ui.allocate_exact_size(
                Vec2::new(ui.available_width().min(420.0), 26.0),
                Sense::hover(),
            );
            let seg = rect.width() / swatches.len() as f32;
            for (i, c) in swatches.iter().enumerate() {
                let r = Rect::from_min_size(
                    Pos2::new(rect.min.x + seg * i as f32, rect.min.y),
                    Vec2::new(seg, rect.height()),
                );
                let radius = if i == 0 {
                    CornerRadius {
                        nw: 5,
                        sw: 5,
                        ne: 0,
                        se: 0,
                    }
                } else if i == swatches.len() - 1 {
                    CornerRadius {
                        nw: 0,
                        sw: 0,
                        ne: 5,
                        se: 5,
                    }
                } else {
                    CornerRadius::ZERO
                };
                ui.painter().rect_filled(r, radius, *c);
            }
        });

    ui.add_space(16.0);
    editors::heading(ui, theme, "Предпросмотр");
    preview(ui, theme);

    ui.add_space(16.0);
    editors::heading(ui, theme, "Разделы");
    let shortcuts: [(&str, settings::Tab, &str); 3] = [
        (
            "Тема и цвета",
            settings::Tab::ClientTheme,
            "Все цветовые токены интерфейса и радиусы",
        ),
        (
            "Раскладка и элементы",
            settings::Tab::ClientLayout,
            "Ширина панелей, плотность, что показывать",
        ),
        (
            "Обработка звука",
            settings::Tab::ClientAudio,
            "Шумодав, гейт, AGC, эквалайзер, лимитер",
        ),
    ];
    for (title, tab, hint) in shortcuts {
        egui::Frame::NONE
            .fill(theme.palette.bg_panel.alpha(0.4))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(egui::Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new(title)
                                .font(crate::ui::bold(14.0))
                                .color(theme.palette.text.0),
                        );
                        ui.label(
                            RichText::new(hint)
                                .size(12.0)
                                .color(theme.palette.text_muted.0),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if editors::accent_button(ui, theme, "Открыть", true) {
                            state.tab = tab;
                        }
                    });
                });
            });
        ui.add_space(6.0);
    }

    ui.add_space(10.0);
    editors::heading(ui, theme, "Сброс");
    ui.horizontal(|ui| {
        if editors::plain_button(ui, theme, "Вернуть тему «Discord Dark»") {
            args.themes.select_by_name("Discord Dark");
            args.prefs.theme = "Discord Dark".into();
            *changed = true;
        }
        if editors::plain_button(ui, theme, "Сбросить раскладку") {
            args.prefs.ui = UiPrefs::default();
        }
    });
}

/// A miniature client drawn with the live tokens, so colour edits are visible
/// without closing the modal.
fn preview(ui: &mut Ui, theme: &Theme) {
    let w = ui.available_width().min(460.0);
    if w < 320.0 {
        // Too narrow for the mock: show a plain swatch strip instead of
        // letting the little client overflow its column.
        let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 40.0), Sense::hover());
        ui.painter()
            .rect_filled(rect, theme.radius(6.0), theme.palette.bg_chat.0);
        return;
    }
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 190.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(8), theme.palette.bg_chat.0);
    painter.rect_stroke(
        rect,
        CornerRadius::same(8),
        Stroke::new(1.0, theme.palette.divider.alpha(0.6)),
        egui::StrokeKind::Inside,
    );

    // Rail.
    let rail_rect = Rect::from_min_size(rect.min, Vec2::new(52.0, rect.height()));
    painter.rect_filled(
        rail_rect,
        CornerRadius {
            nw: 8,
            sw: 8,
            ne: 0,
            se: 0,
        },
        theme.palette.bg_rail.0,
    );
    const RAIL_IDS: [&str; 3] = ["p0", "p1", "p2"];
    for (i, id) in RAIL_IDS.iter().enumerate() {
        let c = Pos2::new(
            rail_rect.center().x,
            rail_rect.min.y + 26.0 + i as f32 * 40.0,
        );
        let fill = if i == 0 {
            theme.palette.accent.0
        } else {
            crate::ui::name_color(id)
        };
        painter.rect_filled(
            Rect::from_center_size(c, Vec2::splat(28.0)),
            CornerRadius::same(14),
            fill,
        );
    }

    // Sidebar.
    let side = Rect::from_min_size(
        Pos2::new(rail_rect.max.x, rect.min.y),
        Vec2::new(118.0, rect.height()),
    );
    painter.rect_filled(side, CornerRadius::ZERO, theme.palette.bg_sidebar.0);
    painter.text(
        Pos2::new(side.min.x + 10.0, side.min.y + 22.0),
        Align2::LEFT_CENTER,
        "Nexus",
        crate::ui::bold(12.0),
        theme.palette.text.0,
    );
    for i in 0..5 {
        let y = side.min.y + 48.0 + i as f32 * 22.0;
        if i == 1 {
            painter.rect_filled(
                Rect::from_min_size(
                    Pos2::new(side.min.x + 6.0, y - 9.0),
                    Vec2::new(side.width() - 12.0, 18.0),
                ),
                CornerRadius::same(4),
                theme.palette.active.0,
            );
        }
        painter.text(
            Pos2::new(side.min.x + 12.0, y),
            Align2::LEFT_CENTER,
            if i % 3 == 0 {
                "#  общий"
            } else {
                "#  канал"
            },
            FontId::proportional(9.5),
            if i == 1 {
                theme.palette.text.0
            } else {
                theme.palette.text_faint.0
            },
        );
    }

    // Chat.
    let chat = Rect::from_min_max(
        Pos2::new(side.max.x, rect.min.y),
        Pos2::new(rect.max.x - 78.0, rect.max.y),
    );
    painter.rect_filled(chat, CornerRadius::ZERO, theme.palette.bg_chat.0);
    painter.rect_filled(
        Rect::from_min_size(chat.min, Vec2::new(chat.width(), 26.0)),
        CornerRadius::ZERO,
        theme.palette.bg_header.0,
    );
    painter.text(
        Pos2::new(chat.min.x + 10.0, chat.min.y + 13.0),
        Align2::LEFT_CENTER,
        "# общий",
        crate::ui::bold(10.0),
        theme.palette.text.0,
    );
    const USER_IDS: [&str; 3] = ["u0", "u1", "u2"];
    const USER_NAMES: [&str; 3] = ["пользователь0", "пользователь1", "пользователь2"];
    for i in 0..3 {
        let y = chat.min.y + 44.0 + i as f32 * 34.0;
        painter.circle_filled(
            Pos2::new(chat.min.x + 18.0, y),
            10.0,
            crate::ui::name_color(USER_IDS[i]),
        );
        painter.text(
            Pos2::new(chat.min.x + 34.0, y - 5.0),
            Align2::LEFT_CENTER,
            USER_NAMES[i],
            crate::ui::bold(9.0),
            theme.palette.text.0,
        );
        painter.text(
            Pos2::new(chat.min.x + 34.0, y + 7.0),
            Align2::LEFT_CENTER,
            "сообщение в канале",
            FontId::proportional(8.5),
            theme.palette.text_muted.0,
        );
    }
    // Composer.
    let composer = Rect::from_min_size(
        Pos2::new(chat.min.x + 10.0, chat.max.y - 30.0),
        Vec2::new(chat.width() - 20.0, 20.0),
    );
    painter.rect_filled(composer, CornerRadius::same(6), theme.palette.bg_composer.0);
    painter.text(
        Pos2::new(composer.min.x + 8.0, composer.center().y),
        Align2::LEFT_CENTER,
        "Сообщение #общий",
        FontId::proportional(8.5),
        theme.palette.text_faint.0,
    );

    // Members.
    let members = Rect::from_min_max(Pos2::new(chat.max.x, rect.min.y), rect.max);
    painter.rect_filled(
        members,
        CornerRadius {
            nw: 0,
            sw: 0,
            ne: 8,
            se: 8,
        },
        theme.palette.bg_sidebar.0,
    );
    const MEMBER_IDS: [&str; 3] = ["m0", "m1", "m2"];
    const MEMBER_LABELS: [&str; 3] = ["m1", "m2", "m3"];
    for i in 0..3 {
        let y = members.min.y + 26.0 + i as f32 * 28.0;
        painter.circle_filled(
            Pos2::new(members.min.x + 16.0, y),
            8.0,
            crate::ui::name_color(MEMBER_IDS[i]),
        );
        painter.text(
            Pos2::new(members.min.x + 30.0, y),
            Align2::LEFT_CENTER,
            MEMBER_LABELS[i],
            FontId::proportional(8.5),
            theme.palette.text_muted.0,
        );
    }
}

/// Colour tokens, grouping everything the layout draws.
pub fn theme_editor(
    ui: &mut Ui,
    theme: &Theme,
    state: &mut settings::SettingsState,
    args: &mut settings::Args<'_>,
    changed: &mut bool,
) {
    // ---- theme management ----
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(&theme.name)
                .font(crate::ui::bold(16.0))
                .color(theme.palette.text.0),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if editors::accent_button(ui, theme, "Сохранить тему", true) {
                match args.themes.save_active() {
                    Ok(path) => state.flash(format!("Сохранено: {}", path.display())),
                    Err(e) => state.flash(format!("Ошибка записи: {e}")),
                }
            }
            if editors::plain_button(ui, theme, "Скопировать") {
                let name = if state.new_theme.trim().is_empty() {
                    format!("{} copy", theme.name)
                } else {
                    state.new_theme.trim().to_string()
                };
                match args.themes.duplicate_active(&name) {
                    Ok(_) => {
                        args.prefs.theme = name;
                        *changed = true;
                        state.flash("Тема скопирована");
                    }
                    Err(e) => state.flash(format!("Не удалось: {e}")),
                }
            }
            ui.add_sized(
                Vec2::new(150.0, 26.0),
                egui::TextEdit::singleline(&mut state.new_theme).hint_text("имя новой темы"),
            );
        });
    });
    ui.add_space(10.0);

    let mut dirty = false;
    {
        let t = args.themes.active_theme_mut();
        let p = &mut t.palette;

        editors::heading(ui, theme, "Поверхности");
        dirty |= editors::color_row(ui, theme, "Рельса серверов", &mut p.bg_rail);
        dirty |= editors::color_row(ui, theme, "Боковая панель", &mut p.bg_sidebar);
        dirty |= editors::color_row(ui, theme, "Область сообщений", &mut p.bg_chat);
        dirty |= editors::color_row(ui, theme, "Шапка канала", &mut p.bg_header);
        dirty |= editors::color_row(ui, theme, "Поле ввода", &mut p.bg_composer);
        dirty |= editors::color_row(ui, theme, "Панель профиля", &mut p.bg_user_panel);
        dirty |= editors::color_row(ui, theme, "Модальные окна", &mut p.bg_elevated);
        dirty |= editors::color_row(ui, theme, "Наведение", &mut p.hover);
        dirty |= editors::color_row(ui, theme, "Выбранный элемент", &mut p.active);
        dirty |= editors::color_row(ui, theme, "Разделители", &mut p.divider);
        dirty |= editors::color_row(ui, theme, "Скроллбар", &mut p.scrollbar);

        editors::heading(ui, theme, "Текст");
        dirty |= editors::color_row(ui, theme, "Основной", &mut p.text);
        dirty |= editors::color_row(ui, theme, "Вторичный", &mut p.text_muted);
        dirty |= editors::color_row(ui, theme, "Приглушённый", &mut p.text_faint);
        dirty |= editors::color_row(ui, theme, "Ссылки", &mut p.link);

        editors::heading(ui, theme, "Акцент");
        dirty |= editors::color_row(ui, theme, "Акцент", &mut p.accent);
        dirty |= editors::color_row(ui, theme, "Акцент при наведении", &mut p.accent_hover);
        dirty |= editors::color_row(ui, theme, "Текст на акценте", &mut p.on_accent);
        dirty |= editors::color_row(ui, theme, "Упоминание", &mut p.mention_bg);
        dirty |= editors::color_row(ui, theme, "Выделение", &mut p.selection);

        editors::heading(ui, theme, "Сообщения");
        dirty |= editors::color_row(ui, theme, "Фон реакции", &mut p.reaction);
        dirty |= editors::color_row(ui, theme, "Своя реакция", &mut p.reaction_me);
        dirty |= editors::color_row(ui, theme, "Тень", &mut p.shadow);

        editors::heading(ui, theme, "Статусы");
        dirty |= editors::color_row(ui, theme, "В сети", &mut p.status_online);
        dirty |= editors::color_row(ui, theme, "Не активен", &mut p.status_idle);
        dirty |= editors::color_row(ui, theme, "Не беспокоить", &mut p.status_dnd);
        dirty |= editors::color_row(ui, theme, "Не в сети", &mut p.status_offline);

        editors::heading(ui, theme, "Формы и размеры");
        let m = &mut t.metrics;
        dirty |= editors::float_row(
            ui,
            theme,
            "Радиус модальных окон",
            &mut m.radius_modal,
            0.0..=24.0,
            "px",
        );
        dirty |= editors::float_row(
            ui,
            theme,
            "Радиус строк",
            &mut m.radius_channel,
            0.0..=16.0,
            "px",
        );
        dirty |= editors::float_row(
            ui,
            theme,
            "Высота строки канала",
            &mut m.channel_row,
            20.0..=44.0,
            "px",
        );
        dirty |= editors::float_row(
            ui,
            theme,
            "Высота шапки",
            &mut m.header_height,
            36.0..=64.0,
            "px",
        );
        dirty |= editors::float_row(
            ui,
            theme,
            "Размер шрифта каналов",
            &mut m.font_channel,
            12.0..=20.0,
            "px",
        );
        dirty |= editors::float_row(
            ui,
            theme,
            "Размер шрифта сообщений",
            &mut m.font_body,
            12.0..=22.0,
            "px",
        );
        dirty |= editors::float_row(
            ui,
            theme,
            "Размер аватара",
            &mut m.avatar_message,
            24.0..=64.0,
            "px",
        );
        dirty |= editors::float_row(
            ui,
            theme,
            "Отступ сообщений",
            &mut m.padding_chat,
            0.0..=40.0,
            "px",
        );

        editors::heading(ui, theme, "Эффекты");
        let e = &mut t.effects;
        dirty |= editors::toggle_row(ui, theme, "Тени", "Мягкие тени под окнами", &mut e.shadows);
        dirty |= editors::toggle_row(ui, theme, "Анимации", "Плавные переходы", &mut e.animations);
        dirty |= editors::toggle_row(
            ui,
            theme,
            "Свечение",
            "Ореол у активных элементов",
            &mut e.glow,
        );
        dirty |= editors::toggle_row(
            ui,
            theme,
            "Градиент",
            "Плавная заливка выбранного",
            &mut e.gradient,
        );
        dirty |= editors::float_row(
            ui,
            theme,
            "Прозрачность панелей",
            &mut e.transparency,
            0.0..=0.7,
            "",
        );
        dirty |= editors::float_row(
            ui,
            theme,
            "Контраст текста",
            &mut e.text_contrast,
            0.7..=1.5,
            "×",
        );
    }

    if dirty {
        *changed = true;
    }
    ui.add_space(12.0);
    editors::note(
        ui,
        theme,
        "Изменения живут в памяти сразу; чтобы они остались после перезапуска, нажмите \
         «Сохранить тему». Пользовательские темы лежат в %APPDATA%\\Nexus\\themes.",
    );
}

/// Element switches and layout widths.
pub fn layout_editor(
    ui: &mut Ui,
    theme: &Theme,
    _state: &mut settings::SettingsState,
    args: &mut settings::Args<'_>,
    changed: &mut bool,
) {
    let mut dirty: bool = false;
    let ui_prefs = &mut args.prefs.ui;

    editors::heading(ui, theme, "Элементы интерфейса");
    dirty |= editors::toggle_row(
        ui,
        theme,
        "Рельса серверов",
        "Колонка слева с иконками серверов",
        &mut ui_prefs.show_rail,
    );
    dirty |= editors::toggle_row(
        ui,
        theme,
        "Панель профиля",
        "Аватар, микрофон и настройки внизу слева",
        &mut ui_prefs.show_user_panel,
    );
    dirty |= editors::toggle_row(
        ui,
        theme,
        "Аватары в чате",
        "Круглые аватары рядом с сообщениями",
        &mut ui_prefs.show_avatars,
    );
    dirty |= editors::toggle_row(
        ui,
        theme,
        "Время у сообщений",
        "Метка ЧЧ:ММ рядом с именем",
        &mut ui_prefs.show_timestamps,
    );
    dirty |= editors::toggle_row(
        ui,
        theme,
        "Панель действий",
        "Кнопки над сообщением при наведении",
        &mut ui_prefs.show_hover_toolbar,
    );
    dirty |= editors::toggle_row(
        ui,
        theme,
        "Реакции",
        "Строка реакций под сообщением",
        &mut ui_prefs.show_reactions,
    );
    dirty |= editors::toggle_row(
        ui,
        theme,
        "Тема канала",
        "Описание канала в шапке",
        &mut ui_prefs.show_topic,
    );
    dirty |= editors::toggle_row(
        ui,
        theme,
        "Свечение выбранного сервера",
        "Акцентный ореол у иконки",
        &mut ui_prefs.rail_glow,
    );
    dirty |= editors::toggle_row(
        ui,
        theme,
        "Подпись Nexus",
        "Небольшой логотип в шапке канала",
        &mut ui_prefs.show_wordmark,
    );

    editors::heading(ui, theme, "Плотность");
    let mut compact = ui_prefs.compact;
    if editors::toggle_row(
        ui,
        theme,
        "Компактные сообщения",
        "Меньше вертикальных отступов, больше текста на экране",
        &mut compact,
    ) {
        ui_prefs.compact = compact;
        dirty = true;
    }
    let scale_changed = editors::float_row(
        ui,
        theme,
        "Масштаб интерфейса",
        &mut ui_prefs.scale,
        0.8..=1.3,
        "×",
    );
    let font_changed = editors::float_row(
        ui,
        theme,
        "Размер текста сообщений",
        &mut ui_prefs.message_font_scale,
        0.85..=1.3,
        "×",
    );
    if scale_changed || font_changed {
        dirty = true;
    }

    editors::heading(ui, theme, "Размеры панелей");
    {
        let m = &mut args.themes.active_theme_mut().metrics;
        dirty |= editors::float_row(
            ui,
            theme,
            "Ширина рельсы",
            &mut m.rail_width,
            56.0..=96.0,
            "px",
        );
        dirty |= editors::float_row(
            ui,
            theme,
            "Ширина списка каналов",
            &mut m.sidebar_width,
            180.0..=340.0,
            "px",
        );
        dirty |= editors::float_row(
            ui,
            theme,
            "Ширина списка участников",
            &mut m.member_width,
            160.0..=340.0,
            "px",
        );
        dirty |= editors::float_row(
            ui,
            theme,
            "Размер иконки сервера",
            &mut m.rail_icon,
            32.0..=56.0,
            "px",
        );
        dirty |= editors::float_row(
            ui,
            theme,
            "Отступ между серверами",
            &mut m.rail_gap,
            0.0..=16.0,
            "px",
        );
        dirty |= editors::float_row(
            ui,
            theme,
            "Высота панели профиля",
            &mut m.user_panel_height,
            40.0..=72.0,
            "px",
        );
        dirty |= editors::float_row(
            ui,
            theme,
            "Высота строки участника",
            &mut m.row_height,
            22.0..=48.0,
            "px",
        );
    }

    if dirty {
        *changed = true;
    }

    ui.add_space(12.0);
    if editors::plain_button(ui, theme, "Сбросить раскладку") {
        args.prefs.ui = UiPrefs::default();
        if let Some(t) = args
            .themes
            .themes
            .iter()
            .position(|t| t.name == "Discord Dark")
        {
            args.themes.active = t;
            args.prefs.theme = "Discord Dark".into();
        }
        *changed = true;
    }
}

/// The audio chain with live meters.
pub fn audio_editor(ui: &mut Ui, theme: &Theme, args: &mut settings::Args<'_>) {
    let mut dirty = false;
    editors::note(
        ui,
        theme,
        "Все фильтры считаются в этом приложении: спектральный шумодав, гейт с гистерезисом, \
         AGC с лимитером, трёхполосный эквалайзер. Значения применяются к захвату сразу.",
    );

    let snap = args.audio.snapshot();
    let stats = snap.last_stats;
    editors::heading(ui, theme, "Уровень микрофона");
    widgets::level_meter(
        ui,
        ui.available_width().min(420.0),
        stats.input_db,
        stats.peak,
        theme,
    );
    ui.add_space(6.0);
    widgets::history_bars(
        ui,
        &snap.level_history,
        Vec2::new(ui.available_width().min(420.0), 34.0),
        theme,
    );
    ui.add_space(4.0);
    ui.label(
        RichText::new(format!(
            "вход {:.1} дБ · шум {:.1} дБ · подавление {:.1} дБ · SNR {:.1} дБ · {}",
            stats.input_db,
            stats.noise_db,
            stats.reduction_db,
            stats.snr_db,
            if stats.speech {
                "речь"
            } else {
                "тишина"
            },
        ))
        .size(11.5)
        .color(theme.palette.text_faint.0),
    );

    let dsp = &mut args.prefs.dsp;

    editors::heading(ui, theme, "Усиление");
    dirty |= editors::float_row(
        ui,
        theme,
        "Входной трим",
        &mut dsp.input_gain_db,
        -20.0..=20.0,
        " дБ",
    );
    dirty |= editors::float_row(
        ui,
        theme,
        "Выходная громкость",
        &mut dsp.output_gain_db,
        -20.0..=20.0,
        " дБ",
    );

    editors::heading(ui, theme, "Шумоподавление");
    dirty |= editors::toggle_row(
        ui,
        theme,
        "Спектральный шумодав",
        "Минимум-статистика + Винеровский фильтр",
        &mut dsp.denoise.enabled,
    );
    dirty |= editors::float_row(ui, theme, "Сила", &mut dsp.denoise.strength, 0.0..=1.0, "");
    dirty |= editors::float_row(
        ui,
        theme,
        "Нижний порог",
        &mut dsp.denoise.floor_db,
        -40.0..=0.0,
        " дБ",
    );
    dirty |= editors::float_row(
        ui,
        theme,
        "Скорость адаптации",
        &mut dsp.denoise.adapt_rate,
        0.005..=0.2,
        "",
    );

    editors::heading(ui, theme, "Гейт");
    dirty |= editors::toggle_row(
        ui,
        theme,
        "Шумовой гейт",
        "Закрывает микрофон между фразами",
        &mut dsp.gate.enabled,
    );
    dirty |= editors::float_row(
        ui,
        theme,
        "Порог",
        &mut dsp.gate.threshold_db,
        -80.0..=-10.0,
        " дБ",
    );
    dirty |= editors::float_row(
        ui,
        theme,
        "Гистерезис",
        &mut dsp.gate.hysteresis_db,
        0.0..=20.0,
        " дБ",
    );
    dirty |= editors::float_row(
        ui,
        theme,
        "Атака",
        &mut dsp.gate.attack_ms,
        0.5..=50.0,
        " мс",
    );
    dirty |= editors::float_row(
        ui,
        theme,
        "Спад",
        &mut dsp.gate.release_ms,
        10.0..=500.0,
        " мс",
    );

    editors::heading(ui, theme, "Автогромкость и лимитер");
    dirty |= editors::toggle_row(
        ui,
        theme,
        "AGC",
        "Держит уровень речи постоянным",
        &mut dsp.agc.enabled,
    );
    dirty |= editors::float_row(
        ui,
        theme,
        "Целевой уровень",
        &mut dsp.agc.target_db,
        -40.0..=-6.0,
        " дБ",
    );
    dirty |= editors::float_row(
        ui,
        theme,
        "Максимум усиления",
        &mut dsp.agc.max_gain_db,
        0.0..=40.0,
        " дБ",
    );
    dirty |= editors::float_row(
        ui,
        theme,
        "Потолок лимитера",
        &mut dsp.agc.limiter_ceiling_db,
        -12.0..=0.0,
        " дБ",
    );

    editors::heading(ui, theme, "Эквалайзер");
    dirty |= editors::toggle_row(
        ui,
        theme,
        "Включён",
        "Обрезка низа и три полосы",
        &mut dsp.eq.enabled,
    );
    dirty |= editors::float_row(
        ui,
        theme,
        "Обрез ниже",
        &mut dsp.eq.high_pass_hz,
        20.0..=300.0,
        " Гц",
    );
    dirty |= editors::float_row(
        ui,
        theme,
        "Низ",
        &mut dsp.eq.low_gain_db,
        -12.0..=12.0,
        " дБ",
    );
    dirty |= editors::float_row(
        ui,
        theme,
        "Середина",
        &mut dsp.eq.mid_gain_db,
        -12.0..=12.0,
        " дБ",
    );
    dirty |= editors::float_row(
        ui,
        theme,
        "Верх",
        &mut dsp.eq.high_gain_db,
        -12.0..=12.0,
        " дБ",
    );

    if dirty {
        args.audio.set_dsp(args.prefs.dsp.clone());
    }
    ui.add_space(10.0);
    editors::heading(ui, theme, "Кривая");
    widgets::eq_curve(ui, &snap.eq_curve, theme, 90.0);
    ui.add_space(8.0);
    if editors::plain_button(ui, theme, "Сбросить обработку") {
        args.prefs.dsp = nexus_audio::DspConfig::default();
        args.audio.set_dsp(args.prefs.dsp.clone());
    }
    let _ = Color::rgb;
    let _ = Color32::WHITE;
}
