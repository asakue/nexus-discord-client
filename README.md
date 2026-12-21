<div align="center">

# Nexus

Native Rust Discord client on `egui` with a Discord-accurate UI, real-time STFT DSP voice pipeline, pure-Rust Opus, DAVE v1 E2EE voice, and hot-reloading TOML themes. No WebView, no Electron.

**English** &middot; [Русский](README.ru.md)

<br />

[![CI](https://github.com/asakue/nexus-discord-client/actions/workflows/ci.yml/badge.svg?style=flat-square&labelColor=18181b)](https://github.com/asakue/nexus-discord-client/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/asakue/nexus-discord-client?style=flat-square&labelColor=18181b&color=52525b)](https://github.com/asakue/nexus-discord-client/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/asakue/nexus-discord-client/total?style=flat-square&labelColor=18181b&color=3f3f46)](https://github.com/asakue/nexus-discord-client/releases)
[![Stars](https://img.shields.io/github/stars/asakue/nexus-discord-client?style=flat-square&labelColor=18181b&color=3f3f46)](https://github.com/asakue/nexus-discord-client/stargazers)
[![License](https://img.shields.io/github/license/asakue/nexus-discord-client?style=flat-square&labelColor=18181b&color=3f3f46)](LICENSE)

[Download Windows EXE (28.3 MB)](https://github.com/asakue/nexus-discord-client/releases/download/v0.2.0/nexus-v0.2.0-windows-x86_64.exe) &nbsp;&middot;&nbsp; [Portable ZIP (11.5 MB)](https://github.com/asakue/nexus-discord-client/releases/download/v0.2.0/nexus-v0.2.0-windows-x86_64.zip) &nbsp;&middot;&nbsp; [All Releases](https://github.com/asakue/nexus-discord-client/releases/latest)

<br />

<img src="docs/demo.gif" alt="Nexus DSP voice pipeline and live TOML themes" width="800" />

<sub>Schematic animation illustrating the DSP pipeline and built-in TOML theme palettes.</sub>

</div>

---

## Overview

Every colour, radius, spacing, font size, and visual effect in Nexus is a theme token stored in plain TOML files that hot-reload while the client is running. The voice stack runs a custom DSP chain (STFT noise suppression, noise gate, AGC, 3-band EQ, limiter) with pure-Rust Opus (`opus1`) and MLS-based DAVE v1 E2EE (`davey`) over Voice Gateway v8 and XChaCha20/XSalsa20-Poly1305 RTP transport.

```text
crates/
  nexus-core/   Discord REST v10, gateway v10, voice signalling v8 + DAVE v1, data model
  nexus-audio/  capture -> DSP -> Opus/PCM codec -> DAVE -> RTP, and reverse
  nexus-ui/     theme engine, chat rendering, friends, settings, theme studio, eframe app
src/
  main.rs       CLI, window startup, theme export/import, headless self-test
  net.rs        tokio networking worker bridged to the UI via channels
```

---

## Nexus vs Discord Desktop

| Metric | Nexus v0.2.0 (`egui` / Rust) | Discord Desktop (Electron) |
| :--- | :--- | :--- |
| **Disk footprint** | **28.3 MB** (`1` binary; `11.5 MB` ZIP) | **480.1 MB** (`1,617` files, ~17× larger) |
| **Processes** | **1** native process (`29` threads idle) | ~5–7 processes (main, renderer, GPU, utility) |
| **Time to first window** | **0.46–0.79 s** (`464 ms` warm / `788 ms` cold) | ~3–8 s (updater + Electron + JS bundle) |
| **Idle CPU (5 s window)** | **0.62%** of 1 core (`31.2 ms` / `5,008 ms`) | ~1–4% of 1 core |
| **Idle RAM (WS / Private)** | **389 MB** / **336 MB** (incl. `wgpu` buffers) | ~450–900+ MB (combined) |
| **Voice & DSP** | Pure-Rust Opus (`opus1`, p95 `1.21 ms`), STFT (`10.4 dB`, `+0.9 dB` speech), DAVE v1 (`davey`) | C++/WebRTC Opus, Krisp, DAVE E2EE |
| **Media cache limits** | Hard LRU (`256` RAM textures; `100 MiB` / `400` disk files) | Chromium-managed cache |
| **Theming** | Plain TOML, hot-reload `< 2 s`, WCAG AA, export/import (free) | Built-in themes (custom themes require Nitro) |

<sub>**Methodology:** measured on Windows 11, 12th Gen Intel Core i3-1215U, Intel UHD Graphics. Nexus runtime values (`nexus.exe` v0.2.0 on the login screen) and Discord Desktop disk size (`app-1.0.9273` in `%LOCALAPPDATA%\Discord`) were measured directly on the same machine; Discord runtime entries marked `~` reflect typical multi-process Electron ranges because Discord Desktop was not running during the check. Nexus RAM is reported for the entire single process and includes in-process `wgpu` graphics driver/shader memory on Intel UHD.</sub>

---

## Installation

### Prebuilt Releases (Windows x86_64)

| Package | File | Size |
| :--- | :--- | :--- |
| Executable | [nexus-v0.2.0-windows-x86_64.exe](https://github.com/asakue/nexus-discord-client/releases/download/v0.2.0/nexus-v0.2.0-windows-x86_64.exe) | 28.3 MB |
| Portable archive | [nexus-v0.2.0-windows-x86_64.zip](https://github.com/asakue/nexus-discord-client/releases/download/v0.2.0/nexus-v0.2.0-windows-x86_64.zip) | 11.5 MB |
| Checksums | [SHA256SUMS-v0.2.0.txt](https://github.com/asakue/nexus-discord-client/releases/download/v0.2.0/SHA256SUMS-v0.2.0.txt) | 198 B |

### Build from Source

Requires Rust 1.98+ (MSVC linker on Windows). Audio uses CPAL/WASAPI and pure-Rust Opus (`opus1`), so no extra system libraries are needed.

```bash
cargo build --release
./target/release/nexus            # GUI
./target/release/nexus --selftest # headless audio + Opus + DAVE self-test
```

```text
nexus [--token <TOKEN>] [--qr] [--browser] [--theme <NAME>] [--theme-dir <DIR>] [--theme-export <NAME> <FILE>] [--theme-import <FILE>] [--config-dir <DIR>] [--log <FILTER>] [--selftest]
```

Tokens can also be passed via `DISCORD_TOKEN` to avoid shell history.

---

## Authentication

| Method | Mechanism | Notes |
| :--- | :--- | :--- |
| **QR code** (default) | `wss://remote-auth-gateway.discord.gg/?v=2` with RSA-2048 / RSA-OAEP | No password handled. Captcha-gated IPs may block the `finish` op. |
| **Email + password** | `POST /auth/login` with `X-Fingerprint`, `X-Super-Properties`, TOTP / backup 2FA | Password is used for one request and never stored. May trigger captcha. |
| **Token** | Paste an existing session token | Immediate sign-in. |
| **Browser** (Token tab) | Edge/Chrome on `discord.com/login` with a throwaway profile; reads `localStorage.token` over CDP | Solves captchas naturally in a real browser. |

Launch directly into a flow with `nexus --qr` or `nexus --browser`. Handshake diagnostics live in `crates/nexus-core/src/auth.rs`:

```bash
cargo run -p nexus-core --example qr_probe
cargo run -p nexus-core --example login_probe
```

---

## Architecture & Features

### Discord Protocol (`crates/nexus-core`)
- REST v10 client with per-route rate limiting (`X-RateLimit-*` buckets, global 429 backoff, `X-Super-Properties`, 429 hit telemetry).
- Gateway v10 with Hello/Identify/Resume, jittered heartbeat, zombie detection, exponential reconnect, presence updates, op 4 voice state (guild & DM calls), lazy member list (`op 14` / `GUILD_MEMBER_LIST_UPDATE` / `op 8` chunks), roles, threads, and relationships.
- Voice signalling v8 (Identify, Ready, UDP IP discovery, Select Protocol, Session Description, `seq_ack`, RTT ping) with persistent heartbeating and MLS-based **DAVE v1 E2EE** (`davey`, automatic passthrough on `protocol_version = 0`).
- RTP with audio-level extension and `normal`, `lite`, `suffix`, plus `aead_xchacha20_poly1305_rtpsize` encryption modes.

### Audio DSP Pipeline (`crates/nexus-audio`)
- Pure-Rust **Opus** codec (`opus1`, RFC 6716) enabled by default with in-band FEC, DTX, and PLC — zero system `libopus` required. Disable default features to use the PCM fallback codec.
- CPAL capture (`f32`/`i16`/`u16`, any channel count, mono downmix) and windowed-sinc polyphase resampling (`44.1`/`48`/`96 kHz` -> `48 kHz` -> device rate).
- **STFT spectral noise suppression**: 10 ms window (480-point, sqrt-Hann, overlap-add), minimum-statistics noise floor over 1 s, SNR smoothing, Wiener gain with over-subtraction and asymmetric smoothing.
- Noise gate with hysteresis, hold, and separate attack/release.
- Speech-gated AGC followed by an instant-attack peak limiter.
- 3-band EQ, high-pass filter, and optional 50/60 Hz hum notch with live magnitude-response curve.
- Adaptive VAD and wrap-safe jitter buffer running on a dedicated audio thread (4 MB stack) alongside a `tokio::select!` networking worker (no busy-polling).

### UI & Customisation (`crates/nexus-ui`)
- Discord-proportioned layout: 72 px server rail (with mention badges), 240 px channel sidebar (with indented threads), 48 px header, 240 px member list (role colors & hoist sorting), 52 px user panel (live E2EE & RTT indicator), and custom 28 px Windows title bar.
- Stroked 24x24 vector icon set rendered directly by the painter (no emoji fonts).
- Worker-thread media loader validated against Discord CDN hosts (no auth headers), LRU-bounded in memory (256 textures) and on disk (`%TEMP%\nexus-avatars`, 100 MiB / 400 files), with click-to-zoom lightbox.
- Settings dialog (`Ctrl+,`) with editable display name, taskbar flash / beep notification toggles, telemetry (codec, DAVE state, ping, packet loss, 429 hits, texture cache count), and the live **NEXUS** theme studio with export/import.
- Friends screen (Online, All, Pending, Blocked, Add), DM creation & DM voice calls, server create / join-by-invite / leave, channel & thread creation, pin/unpin messages, permission-gated composer, user profile popout, channel & server search (`Ctrl+F` + `Enter`), quick switcher (`Ctrl+K`), edit/delete, reactions, replies, embeds, multiline composer (`Shift+Enter`), status selector, and uploads up to 25 MiB (`+`, drag-and-drop, or `Ctrl+V` clipboard image paste on Windows).

---

## TOML Themes

Eight built-in themes ship on first run: `Discord Dark`, `Discord Light`, `Midnight`, `Graphite`, `Terminal`, `Glacier`, `Sakura`, and `Amber` (all verified for WCAG AA contrast and `schema_version = 1`).

```text
Windows   %APPDATA%\Nexus\themes
Linux     $XDG_CONFIG_HOME/Nexus/themes (or ~/.config/Nexus/themes)
Override  --theme-dir <DIR> or $NEXUS_THEME_DIR
```

Export or import themes from the UI or CLI:

```bash
nexus --theme-export "Discord Dark" my-theme.toml
nexus --theme-import my-theme.toml
```

Saving a file hot-reloads it within two seconds. See [examples/theme-ultraviolet.toml](examples/theme-ultraviolet.toml) for a full example.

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

## Testing

```bash
cargo run -- --selftest
cargo test --workspace --lib --bins
cargo test -p nexus-ui --test challenger_probes
```

The workspace includes **130 unit tests** (`nexus`: 6, `nexus-audio`: 45, `nexus-core`: 44, `nexus-ui`: 35) plus **7 probe tests** in `nexus-ui/tests/challenger_probes.rs` covering the DSP chain, resampler, pure-Rust Opus roundtrip/PLC, DAVE v1 framing & MLS session setup, RTP crypto, jitter buffer, permissions/roles, gateway payloads, REST helpers, theme schema/contrast/export-import, message formatting, auth response shapes, and UI state invariants.

---

## Limitations & Notes

- **Unofficial client**: using user tokens violates Discord's Terms of Service and carries account risk. Bot tokens (`Bot <token>`) work for REST/gateway paths.
- **Token storage**: encrypted with Windows DPAPI (`CryptProtectData`) on Windows; `0600` file permissions on Unix.
- **Voice**: pure-Rust Opus (`opus1`) and DAVE v1 E2EE (`davey` + OpenMLS) are enabled by default; non-E2EE (`protocol_version = 0`) channels fall back to passthrough automatically.
- Captchas are never automated or bypassed; use QR or browser CDP sign-in instead.

---

## Keyboard Shortcuts

| Shortcut | Action |
| :--- | :--- |
| `Enter` / `Shift+Enter` | Send message / insert newline |
| `Ctrl+V` | Paste clipboard image (Windows) |
| `Ctrl+F` | Search channel or server messages (`Enter` for server search) |
| `Ctrl+K` | Quick channel switcher |
| `Ctrl+,` / `Esc` | Open / close settings or active overlay |
| `Ctrl+Shift+M` | Toggle mute |
| `Ctrl+Shift+D` | Toggle deafen |

## License

[MIT](LICENSE)
