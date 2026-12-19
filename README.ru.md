<div align="center">

# Nexus

Нативный Discord-клиент на Rust и `egui` с точным интерфейсом, собственным real-time STFT DSP-движком для голоса и горячей перезагрузкой TOML-тем. Без WebView и Electron.

[English](README.md) &middot; **Русский**

<br />

[![CI](https://github.com/asakue/nexus-discord-client/actions/workflows/ci.yml/badge.svg?style=flat-square&labelColor=18181b)](https://github.com/asakue/nexus-discord-client/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/asakue/nexus-discord-client?style=flat-square&labelColor=18181b&color=52525b)](https://github.com/asakue/nexus-discord-client/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/asakue/nexus-discord-client/total?style=flat-square&labelColor=18181b&color=3f3f46)](https://github.com/asakue/nexus-discord-client/releases)
[![Stars](https://img.shields.io/github/stars/asakue/nexus-discord-client?style=flat-square&labelColor=18181b&color=3f3f46)](https://github.com/asakue/nexus-discord-client/stargazers)
[![License](https://img.shields.io/github/license/asakue/nexus-discord-client?style=flat-square&labelColor=18181b&color=3f3f46)](LICENSE)

[Скачать Windows EXE (24.6 MB)](https://github.com/asakue/nexus-discord-client/releases/download/v0.1.1/nexus-v0.1.1-windows-x86_64.exe) &nbsp;&middot;&nbsp; [Portable ZIP (9.6 MB)](https://github.com/asakue/nexus-discord-client/releases/download/v0.1.1/nexus-v0.1.1-windows-x86_64.zip) &nbsp;&middot;&nbsp; [Все релизы](https://github.com/asakue/nexus-discord-client/releases/latest)

<br />

<img src="docs/demo.gif" alt="Схема DSP-пайплайна и встроенных TOML-тем Nexus" width="800" />

<sub>Схематичная анимация DSP-цепочки и палитр встроенных TOML-тем.</sub>

</div>

---

## Обзор

Каждый цвет, радиус, отступ, размер шрифта и эффект в Nexus задаётся токеном темы в обычном TOML-файле с горячей перезагрузкой во время работы клиента. Голосовой тракт построен на собственной DSP-цепочке (STFT-шумоподавление, гейт, AGC, 3-полосный EQ, лимитер) поверх RTP/XSalsa20-Poly1305 и XChaCha20-Poly1305.

```text
crates/
  nexus-core/   Discord REST v10, gateway v10, voice signalling v4, модели данных
  nexus-audio/  захват -> DSP -> кодек -> RTP, и RTP -> jitter -> кодек -> динамики
  nexus-ui/     движок тем, рендер чата, настройки, студия тем, приложение eframe
src/
  main.rs       CLI, запуск окна, headless self-test
  net.rs        сетевой воркер (tokio), связанный с UI через каналы
```

---

## Установка

### Готовые сборки (Windows x86_64)

| Пакет | Файл | Размер |
| :--- | :--- | :--- |
| Исполняемый файл | [nexus-v0.1.1-windows-x86_64.exe](https://github.com/asakue/nexus-discord-client/releases/download/v0.1.1/nexus-v0.1.1-windows-x86_64.exe) | 24.6 MB |
| Портативный архив | [nexus-v0.1.1-windows-x86_64.zip](https://github.com/asakue/nexus-discord-client/releases/download/v0.1.1/nexus-v0.1.1-windows-x86_64.zip) | 9.6 MB |
| Контрольные суммы | [SHA256SUMS-v0.1.1.txt](https://github.com/asakue/nexus-discord-client/releases/download/v0.1.1/SHA256SUMS-v0.1.1.txt) | 198 B |

### Сборка из исходников

Требования: Rust 1.80+ и линкер C (MSVC на Windows). Аудио работает через CPAL/WASAPI без дополнительных системных библиотек.

```bash
cargo build --release
./target/release/nexus            # GUI
./target/release/nexus --selftest # проверка аудио-пайплайна без окна
```

```text
nexus [--token <TOKEN>] [--qr] [--theme <NAME>] [--theme-dir <DIR>] [--config-dir <DIR>] [--log <FILTER>] [--selftest]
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
- REST v10 с per-route rate limiter (`X-RateLimit-*`, глобальный backoff 429, `X-Super-Properties`).
- Gateway v10: Hello/Identify/Resume, heartbeat с jitter, обнаружение зомби-соединений, экспоненциальное переподключение, статусы и op 4 voice state.
- Voice signalling v4 (Identify, Ready, UDP IP discovery, Select Protocol, Session Description) с постоянным heartbeat.
- RTP с расширением уровня звука и режимами шифрования `normal`, `lite`, `suffix`, а также `aead_xchacha20_poly1305_rtpsize`.

### Аудио DSP (`crates/nexus-audio`)
- Захват CPAL (`f32`/`i16`/`u16`, любое число каналов, микширование в моно) и полифазный ресемплинг windowed-sinc (`44.1`/`48`/`96 kHz` -> `48 kHz` -> частота устройства).
- **Спектральное шумоподавление STFT**: окно 10 мс (480 точек, sqrt-Hann, overlap-add), оценка шума minimum-statistics за 1 с, сглаживание SNR и фильтр Винера. Замер на синтетическом шуме: ~10.4 dB подавления при < 1 dB потерь речи.
- Noise gate с гистерезисом, hold и независимыми attack/release.
- AGC, адаптирующийся только во время речи, и лимитер пиков с мгновенной атакой.
- 3-полосный EQ, high-pass и опциональный notch-фильтр 50/60 Hz с живым графиком АЧХ.
- Адаптивный VAD и jitter-буфер в отдельном аудиопотоке рядом с сетевым воркером на `tokio::select!`.

### Интерфейс и кастомизация (`crates/nexus-ui`)
- Пропорции и компоновка Discord: рейл серверов 72 px, сайдбар каналов 240 px, хедер 48 px, список участников 240 px, панель пользователя 52 px и кастомный заголовок окна 28 px.
- Собственный векторный набор иконок 24x24 (без шрифтовых эмодзи).
- Фоновая загрузка аватаров, иконок серверов и картинок с проверкой хостов Discord CDN (без заголовков авторизации), LRU-кеш в памяти (256 текстур) и на диске (`%TEMP%\nexus-avatars`, 100 MiB / 400 файлов), лайтбокс.
- Настройки (`Ctrl+,`) со студией тем **NEXUS** (выбор цветов, слайдеры метрик, переключатели элементов, индикаторы DSP).
- Markdown-lite, ответы, реакции, эмбеды, закреплённые сообщения, поиск по каналу (`Ctrl+F`), быстрое переключение каналов (`Ctrl+K`), редактирование/удаление, многострочный ввод (`Shift+Enter`), загрузка файлов до 25 MiB.

---

## TOML-темы

В комплекте 8 встроенных тем: `Discord Dark`, `Discord Light`, `Midnight`, `Graphite`, `Terminal`, `Glacier`, `Sakura`, `Amber`.

```text
Windows   %APPDATA%\Nexus\themes
Linux     $XDG_CONFIG_HOME/Nexus/themes (или ~/.config/Nexus/themes)
Переопред. --theme-dir <DIR> или $NEXUS_THEME_DIR
```

Изменения применяются автоматически в течение двух секунд после сохранения. Полный пример: [examples/theme-ultraviolet.toml](examples/theme-ultraviolet.toml).

```toml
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
```

В воркспейсе **44 юнит-теста**: DSP-цепочка, ресемплер, криптография RTP, jitter-буфер, парсер тем, форматирование сообщений, ответы авторизации и round-trip RSA-OAEP для QR.

---

## Ограничения

- **Opus** включается флагом `--features nexus-audio/opus` (нужна системная `libopus`). Без него используется тестовый PCM-кодек.
- **DAVE / MLS E2EE** для голоса пока не реализован; серверы с обязательным DAVE могут отклонять голосовое подключение.
- **Неофициальный клиент**: использование пользовательских токенов нарушает ToS Discord. Токены ботов (`Bot <token>`) работают для REST/gateway.
- **Хранение токенов**: на Windows шифруются через DPAPI (`CryptProtectData`), на Unix — права файла `0600`.
- **В планах**: треды, форумы и интерфейс создания ЛС (см. [docs/ROADMAP.md](docs/ROADMAP.md)).
- Капчи не обходятся и не автоматизируются — используйте QR или вход через браузер (CDP).

---

## Горячие клавиши

| Комбинация | Действие |
| :--- | :--- |
| `Enter` / `Shift+Enter` | Отправить сообщение / новая строка |
| `Ctrl+F` | Поиск по каналу |
| `Ctrl+K` | Быстрый переход к каналу |
| `Ctrl+,` / `Esc` | Открыть / закрыть настройки |
| `Ctrl+Shift+M` | Включить / выключить микрофон |
| `Ctrl+Shift+D` | Включить / выключить звук |

## Лицензия

[MIT](LICENSE)
