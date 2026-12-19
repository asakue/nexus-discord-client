<div align="center">

# Nexus

**Нативный Discord-клиент на Rust и `egui` с точным интерфейсом, собственным real-time STFT DSP-движком для голоса и живыми TOML-темами. Без WebView и Electron.**

[English](README.md) | **Русский**

[![ci](https://github.com/asakue/nexus-discord-client/actions/workflows/ci.yml/badge.svg?style=for-the-badge)](https://github.com/asakue/nexus-discord-client/actions/workflows/ci.yml)
[![Latest Release](https://img.shields.io/github/v/release/asakue/nexus-discord-client?style=for-the-badge&color=5865f2)](https://github.com/asakue/nexus-discord-client/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/asakue/nexus-discord-client/total?style=for-the-badge&color=b26bff)](https://github.com/asakue/nexus-discord-client/releases)
[![Stars](https://img.shields.io/github/stars/asakue/nexus-discord-client?style=for-the-badge&color=f59e0b)](https://github.com/asakue/nexus-discord-client/stargazers)
[![License](https://img.shields.io/github/license/asakue/nexus-discord-client?style=for-the-badge&color=10b981)](LICENSE)
![Rust](https://img.shields.io/badge/Rust-1.80%2B-ea580c?style=for-the-badge&logo=rust&logoColor=white)

<br />

<a href="https://github.com/asakue/nexus-discord-client/releases/download/v0.1.1/nexus-v0.1.1-windows-x86_64.exe">
  <img src="https://img.shields.io/badge/Скачать_Windows_EXE-24.6_MB-2563eb?style=for-the-badge&logo=windows&logoColor=white" alt="Скачать Windows EXE" />
</a>
<a href="https://github.com/asakue/nexus-discord-client/releases/download/v0.1.1/nexus-v0.1.1-windows-x86_64.zip">
  <img src="https://img.shields.io/badge/Скачать_Portable_ZIP-9.6_MB-4f46e5?style=for-the-badge&logo=windows&logoColor=white" alt="Скачать Portable ZIP" />
</a>
<a href="https://github.com/asakue/nexus-discord-client/releases/latest">
  <img src="https://img.shields.io/badge/Все_релизы-Latest-18181b?style=for-the-badge&logo=github&logoColor=white" alt="Все релизы" />
</a>

<br /><br />

<img src="docs/demo.gif" alt="Демо DSP-пайплайна и живых TOML-тем Nexus" width="840" />

</div>

---

Каждый цвет, радиус, отступ, размер шрифта и эффект в Nexus задаётся **токеном темы**. Темы — обычные TOML-файлы с горячей перезагрузкой на лету. Голосовой тракт построен на реальной DSP-цепочке (STFT-шумоподавление, гейт, AGC, EQ, лимитер) и RTP-транспорте с шифрованием XSalsa20/XChaCha20-Poly1305.

```text
crates/
  nexus-core/   Discord REST v10, gateway v10, voice signalling v4, модели данных
  nexus-audio/  захват -> DSP -> кодек -> RTP, и RTP -> jitter -> кодек -> динамики
  nexus-ui/     движок тем, рендер чата, настройки, студия тем, приложение eframe
src/
  main.rs       CLI + запуск окна + headless self-test
  net.rs        сетевой воркер (tokio), связанный с UI через каналы
```

## Быстрый старт

### Готовые релизы (Windows x86_64)

- Бинарник: [`nexus-v0.1.1-windows-x86_64.exe`](https://github.com/asakue/nexus-discord-client/releases/download/v0.1.1/nexus-v0.1.1-windows-x86_64.exe) (`24.6 MB`)
- Портативный архив: [`nexus-v0.1.1-windows-x86_64.zip`](https://github.com/asakue/nexus-discord-client/releases/download/v0.1.1/nexus-v0.1.1-windows-x86_64.zip) (`9.6 MB`)
- Контрольные суммы: [`SHA256SUMS-v0.1.1.txt`](https://github.com/asakue/nexus-discord-client/releases/download/v0.1.1/SHA256SUMS-v0.1.1.txt)

### Сборка из исходников

```bash
cargo build --release
./target/release/nexus            # GUI
./target/release/nexus --selftest # проверка аудио-пайплайна без окна
```

Требования: Rust 1.80+, линкер C (MSVC на Windows). Аудио работает через CPAL/WASAPI без доп. системных библиотек.

```text
nexus [--token <TOKEN>] [--qr] [--theme <NAME>] [--theme-dir <DIR>] [--config-dir <DIR>] [--log <FILTER>] [--selftest]
```

## Способы входа

- **QR-код** (`nexus --qr`): `remote-auth-gateway.discord.gg/?v=2` с RSA-2048/RSA-OAEP.
- **Email + пароль**: `POST /auth/login` с `X-Fingerprint`, поддержкой TOTP и резервных кодов (пароль не сохраняется).
- **Токен**: прямая вставка токена (или через `DISCORD_TOKEN`).
- **Браузер** (`nexus --browser`): запуск Edge/Chrome с временным профилем и чтение `localStorage.token` через CDP (решает проблему капчи).

## Что реализовано

### Протокол Discord (`crates/nexus-core`)
- REST v10 с честным per-route rate limiter (`X-RateLimit-*`, глобальный backoff 429).
- Gateway v10: Hello/Identify/Resume, heartbeat с jitter, экспоненциальный переподключение, voice state.
- Voice signalling v4 и RTP с режимами `normal`/`lite`/`suffix` + `aead_xchacha20_poly1305_rtpsize`.

### Аудио DSP (`crates/nexus-audio`)
- Захват CPAL (`f32`/`i16`/`u16`), ресемплинг windowed-sinc до 48 kHz.
- **Спектральное шумоподавление (STFT)**: окно 10 мс (480 точек, sqrt-Hann, overlap-add), минимум-статистика шума, сглаживание SNR, фильтр Винера. На синтетическом шуме: **~10.4 dB подавления при < 1 dB потерь речи**.
- Noise gate с гистерезисом, AGC по речи, лимитер пиков.
- 3-полосный EQ + high-pass + notch 50/60 Hz с живым графиком АЧХ.
- VAD, адаптивный jitter-буфер и отдельный аудио-поток без блокировки UI.

### Интерфейс и темы (`crates/nexus-ui`)
- Вёрстка и пропорции как у Discord (панель серверов 72 px, сайдбар 240 px, хедер 48 px, список участников 240 px, кастомный заголовок окна 28 px).
- Собственный векторный набор иконок (без шрифтовых эмодзи).
- Кеширование аватаров и изображений (`%TEMP%\nexus-avatars`, LRU 256 текстур в памяти / 100 MiB на диске), лайтбокс, загрузка файлов до 25 MiB.
- Поиск по каналу (`Ctrl+F`), быстрое переключение каналов (`Ctrl+K`), закреплённые сообщения, редактирование/удаление, реакции, markdown.
- **Студия тем (`Ctrl+,` → NEXUS)**: 8 встроенных тем (`Discord Dark`, `Discord Light`, `Midnight`, `Graphite`, `Terminal`, `Glacier`, `Sakura`, `Amber`), горячая перезагрузка TOML за 2 секунды, см. `examples/theme-ultraviolet.toml`.

## Тесты

```bash
cargo run -- --selftest
cargo test --workspace --lib --bins
```

44 юнит-теста покрывают DSP-цепочку, ресемплер, криптографию RTP, jitter-буфер, парсер тем, форматирование сообщений и ответы авторизации (включая RSA-OAEP для QR).

## Честные ограничения

- **Opus** вынесен за feature-флаг `--features nexus-audio/opus` (требуется системная `libopus`).
- **DAVE / MLS E2EE** для голоса пока не реализован.
- **Неофициальный клиент**: использование пользовательских токенов нарушает ToS Discord.
- Токены на Windows шифруются через **Windows DPAPI** (`CryptProtectData`), на Unix — права `0600`.
- Треды/форумы и создание новых ЛС ещё в работе (см. [docs/ROADMAP.md](docs/ROADMAP.md)).

## Лицензия

Проект распространяется под лицензией [MIT](LICENSE).
