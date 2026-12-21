<div align="center">

# Nexus

Нативный Discord-клиент на Rust и `egui` с точным интерфейсом, собственным real-time STFT DSP-движком для голоса, встроенным pure-Rust Opus, шифрованием голоса DAVE v1 E2EE и горячей перезагрузкой TOML-тем. Без WebView и Electron.

[English](README.md) &middot; **Русский**

<br />

[![CI](https://github.com/asakue/nexus-discord-client/actions/workflows/ci.yml/badge.svg?style=flat-square&labelColor=18181b)](https://github.com/asakue/nexus-discord-client/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/asakue/nexus-discord-client?style=flat-square&labelColor=18181b&color=52525b)](https://github.com/asakue/nexus-discord-client/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/asakue/nexus-discord-client/total?style=flat-square&labelColor=18181b&color=3f3f46)](https://github.com/asakue/nexus-discord-client/releases)
[![Stars](https://img.shields.io/github/stars/asakue/nexus-discord-client?style=flat-square&labelColor=18181b&color=3f3f46)](https://github.com/asakue/nexus-discord-client/stargazers)
[![License](https://img.shields.io/github/license/asakue/nexus-discord-client?style=flat-square&labelColor=18181b&color=3f3f46)](LICENSE)

[Скачать Windows EXE (28.3 MB)](https://github.com/asakue/nexus-discord-client/releases/download/v0.2.0/nexus-v0.2.0-windows-x86_64.exe) &nbsp;&middot;&nbsp; [Portable ZIP (11.5 MB)](https://github.com/asakue/nexus-discord-client/releases/download/v0.2.0/nexus-v0.2.0-windows-x86_64.zip) &nbsp;&middot;&nbsp; [Все релизы](https://github.com/asakue/nexus-discord-client/releases/latest)

<br />

<img src="docs/demo.gif" alt="Схема DSP-пайплайна и встроенных TOML-тем Nexus" width="800" />

<sub>Схематичная анимация DSP-цепочки и палитр встроенных TOML-тем.</sub>

</div>

---

## Обзор

Каждый цвет, радиус, отступ, размер шрифта и эффект в Nexus задаётся токеном темы в обычном TOML-файле с горячей перезагрузкой во время работы клиента. Голосовой тракт построен на собственной DSP-цепочке (STFT-шумоподавление, гейт, AGC, 3-полосный EQ, лимитер) с pure-Rust Opus (`opus1`) и MLS-шифрованием DAVE v1 E2EE (`davey`) поверх Voice Gateway v8 и RTP-транспорта XChaCha20/XSalsa20-Poly1305.

```text
crates/
  nexus-core/   Discord REST v10, gateway v10, voice signalling v8 + DAVE v1, модели данных
  nexus-audio/  захват -> DSP -> Opus/PCM -> DAVE -> RTP и обратный тракт
  nexus-ui/     движок тем, рендер чата, друзья, настройки, студия тем, приложение eframe
src/
  main.rs       CLI, запуск окна, экспорт/импорт тем, headless self-test
  net.rs        сетевой воркер (tokio), связанный с UI через каналы
```

---

## Установка

### Готовые сборки (Windows x86_64)

| Пакет | Файл | Размер |
| :--- | :--- | :--- |
| Исполняемый файл | [nexus-v0.2.0-windows-x86_64.exe](https://github.com/asakue/nexus-discord-client/releases/download/v0.2.0/nexus-v0.2.0-windows-x86_64.exe) | 28.3 MB |
| Портативный архив | [nexus-v0.2.0-windows-x86_64.zip](https://github.com/asakue/nexus-discord-client/releases/download/v0.2.0/nexus-v0.2.0-windows-x86_64.zip) | 11.5 MB |
| Контрольные суммы | [SHA256SUMS-v0.2.0.txt](https://github.com/asakue/nexus-discord-client/releases/download/v0.2.0/SHA256SUMS-v0.2.0.txt) | 198 B |

### Сборка из исходников

Требования: Rust 1.98+ и линкер C (MSVC на Windows). Аудио работает через CPAL/WASAPI и pure-Rust Opus (`opus1`) — дополнительные системные библиотеки не требуются.

```bash
cargo build --release
./target/release/nexus            # GUI
./target/release/nexus --selftest # проверка аудио, Opus и DAVE без окна
```

```text
nexus [--token <TOKEN>] [--qr] [--browser] [--theme <NAME>] [--theme-dir <DIR>] [--theme-export <NAME> <FILE>] [--theme-import <FILE>] [--config-dir <DIR>] [--log <FILTER>] [--selftest]
```

Токен также можно передать через переменную окружения `DISCORD_TOKEN`.

---

## Авторизация

| Способ | Механизм | Особенности |
| :--- | :--- | :--- |
| **QR-код** (по умолчанию) | `wss://remote-auth-gateway.discord.gg/?v=2` с RSA-2048 / RSA-OAEP | Пароль не вводится. На IP с капчей шаг `finish` может блокироваться. |
| **Email + пароль** | `POST /auth/login` с `X-Fingerprint`, `X-Super-Properties`, TOTP / backup 2FA | Пароль используется на один запрос и не сохраняется. Возможна капча. |
| **Токен** | Вставка готового токена сессии | Мгновенный вход. |
| **Браузер** (вкладка Token) | Запуск Edge/Chrome на `discord.com/login` с временным профилем и чтение `localStorage.token` по CDP | Позволяет пройти капчу в обычном браузере. |

Флаги прямого запуска: `nexus --qr` и `nexus --browser`. Диагностика хендшейков:

```bash
cargo run -p nexus-core --example qr_probe
cargo run -p nexus-core --example login_probe
```

---

## Архитектура и возможности

### Протокол Discord (`crates/nexus-core`)
- REST v10 с per-route rate limiter (`X-RateLimit-*`, глобальный backoff 429, `X-Super-Properties`, телеметрия 429).
- Gateway v10: Hello/Identify/Resume, heartbeat с jitter, обнаружение зомби-соединений, экспоненциальное переподключение, статусы, op 4 voice state (серверы и звонки в ЛС), ленивый список участников (`op 14` / `GUILD_MEMBER_LIST_UPDATE` / `op 8`), роли, треды и отношения (друзья).
- Voice signalling v8 (Identify, Ready, UDP IP discovery, Select Protocol, Session Description, `seq_ack`, замер RTT) с постоянным heartbeat и MLS-шифрованием **DAVE v1 E2EE** (`davey`, автоматический passthrough при `protocol_version = 0`).
- RTP с расширением уровня звука и режимами шифрования `normal`, `lite`, `suffix`, а также `aead_xchacha20_poly1305_rtpsize`.

### Аудио DSP (`crates/nexus-audio`)
- Встроенный pure-Rust **Opus** (`opus1`, RFC 6716) включён по умолчанию с in-band FEC, DTX и PLC — системная `libopus` не нужна. При отключении default features доступен PCM-кодек.
- Захват CPAL (`f32`/`i16`/`u16`, любое число каналов, микширование в моно) и полифазный ресемплинг windowed-sinc (`44.1`/`48`/`96 kHz` -> `48 kHz` -> частота устройства).
- **Спектральное шумоподавление STFT**: окно 10 мс (480 точек, sqrt-Hann, overlap-add), оценка шума minimum-statistics за 1 с, сглаживание SNR и фильтр Винера. Замер на синтетическом шуме: ~10.4 dB подавления при < 1 dB потерь речи.
- Noise gate с гистерезисом, hold и независимыми attack/release.
- AGC, адаптирующийся только во время речи, и лимитер пиков с мгновенной атакой.
- 3-полосный EQ, high-pass и опциональный notch-фильтр 50/60 Hz с живым графиком АЧХ.
- Адаптивный VAD и jitter-буфер в отдельном аудиопотоке (стек 4 МБ) рядом с сетевым воркером на `tokio::select!`.

### Интерфейс и кастомизация (`crates/nexus-ui`)
- Пропорции и компоновка Discord: рейл серверов 72 px (с бейджами упоминаний), сайдбар каналов 240 px (с вложенными тредами), хедер 48 px, список участников 240 px (цвета ролей и hoist-сортировка), панель пользователя 52 px (статус E2EE и RTT) и кастомный заголовок окна 28 px.
- Собственный векторный набор иконок 24x24 (без шрифтовых эмодзи).
- Фоновая загрузка аватаров, иконок серверов и картинок с проверкой хостов Discord CDN (без заголовков авторизации), LRU-кеш в памяти (256 текстур) и на диске (`%TEMP%\nexus-avatars`, 100 MiB / 400 файлов), лайтбокс.
- Настройки (`Ctrl+,`): редактирование отображаемого имени, переключатели мигания панели задач и звука уведомлений, телеметрия (кодек, DAVE, пинг, потери пакетов, 429, кеш текстур) и студия тем **NEXUS** с экспортом/импортом.
- Экран друзей (В сети, Все, Ожидание, Заблокированные, Добавить), создание ЛС и звонки в ЛС, создание / вступление по инвайту / выход с сервера, создание каналов и тредов, закрепление/открепление сообщений, проверка прав в композере, карточка профиля пользователя, поиск по каналу и серверу (`Ctrl+F` + `Enter`), быстрое переключение каналов (`Ctrl+K`), редактирование/удаление, реакции, ответы, эмбеды, многострочный ввод (`Shift+Enter`), выбор статуса и загрузка файлов до 25 MiB (`+`, drag-and-drop или вставка картинок из буфера `Ctrl+V` на Windows).

---

## TOML-темы

В комплекте 8 встроенных тем: `Discord Dark`, `Discord Light`, `Midnight`, `Graphite`, `Terminal`, `Glacier`, `Sakura`, `Amber` (все проверены на контрастность WCAG AA и `schema_version = 1`).

```text
Windows   %APPDATA%\Nexus\themes
Linux     $XDG_CONFIG_HOME/Nexus/themes (или ~/.config/Nexus/themes)
Переопред. --theme-dir <DIR> или $NEXUS_THEME_DIR
```

Экспорт и импорт тем доступны в интерфейсе и через CLI:

```bash
nexus --theme-export "Discord Dark" my-theme.toml
nexus --theme-import my-theme.toml
```

Изменения применяются автоматически в течение двух секунд после сохранения. Полный пример: [examples/theme-ultraviolet.toml](examples/theme-ultraviolet.toml).

```toml
schema_version = 1
name = "Ultraviolet"
dark = true

[palette]
bg = "#0b0614"
bg_panel = "#120a1f"
accent = "#b26bff"
text = "#f2e9ff"
text_muted = "#9d8ab8"

[metrics]
radius = 14.0
font_body = 15.0

[effects]
glow = true
transparency = 0.12
```

---

## Тестирование

```bash
cargo run -- --selftest
cargo test --workspace --lib --bins
cargo test -p nexus-ui --test challenger_probes
```

В воркспейсе **130 юнит-тестов** (`nexus`: 6, `nexus-audio`: 45, `nexus-core`: 44, `nexus-ui`: 35) и **7 probe-тестов** в `nexus-ui/tests/challenger_probes.rs`: DSP-цепочка, ресемплер, round-trip и PLC для pure-Rust Opus, фрейминг и MLS-сессия DAVE v1, криптография RTP, jitter-буфер, права и роли, пейлоады Gateway, хелперы REST, схема/контрастность/экспорт тем, форматирование сообщений, авторизация и инварианты UI.

---

## Ограничения и заметки

- **Неофициальный клиент**: использование пользовательских токенов нарушает ToS Discord. Токены ботов (`Bot <token>`) работают для REST/gateway.
- **Хранение токенов**: на Windows шифруются через DPAPI (`CryptProtectData`), на Unix — права файла `0600`.
- **Голос**: pure-Rust Opus (`opus1`) и DAVE v1 E2EE (`davey` + OpenMLS) включены по умолчанию; для каналов без E2EE (`protocol_version = 0`) автоматически используется passthrough.
- Капчи не обходятся и не автоматизируются — используйте QR или вход через браузер (CDP).

---

## Горячие клавиши

| Комбинация | Действие |
| :--- | :--- |
| `Enter` / `Shift+Enter` | Отправить сообщение / новая строка |
| `Ctrl+V` | Вставить картинку из буфера обмена (Windows) |
| `Ctrl+F` | Поиск по каналу или серверу (`Enter` — поиск по серверу) |
| `Ctrl+K` | Быстрый переход к каналу |
| `Ctrl+,` / `Esc` | Открыть / закрыть настройки или активное окно |
| `Ctrl+Shift+M` | Включить / выключить микрофон |
| `Ctrl+Shift+D` | Включить / выключить звук |

## Лицензия

[MIT](LICENSE)
