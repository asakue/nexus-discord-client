<div align="center">

# Nexus

Native Rust Discord client on `egui` with a Discord-accurate UI, real-time STFT DSP voice pipeline, and hot-reloading TOML themes. No WebView, no Electron.

**English** &middot; [Русский](README.ru.md)

<br />

[![CI](https://github.com/asakue/nexus-discord-client/actions/workflows/ci.yml/badge.svg?style=flat-square&labelColor=18181b)](https://github.com/asakue/nexus-discord-client/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/asakue/nexus-discord-client?style=flat-square&labelColor=18181b&color=52525b)](https://github.com/asakue/nexus-discord-client/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/asakue/nexus-discord-client/total?style=flat-square&labelColor=18181b&color=3f3f46)](https://github.com/asakue/nexus-discord-client/releases)
[![Stars](https://img.shields.io/github/stars/asakue/nexus-discord-client?style=flat-square&labelColor=18181b&color=3f3f46)](https://github.com/asakue/nexus-discord-client/stargazers)
[![License](https://img.shields.io/github/license/asakue/nexus-discord-client?style=flat-square&labelColor=18181b&color=3f3f46)](LICENSE)

[Download Windows EXE (24.6 MB)](https://github.com/asakue/nexus-discord-client/releases/download/v0.1.1/nexus-v0.1.1-windows-x86_64.exe) &nbsp;&middot;&nbsp; [Portable ZIP (9.6 MB)](https://github.com/asakue/nexus-discord-client/releases/download/v0.1.1/nexus-v0.1.1-windows-x86_64.zip) &nbsp;&middot;&nbsp; [All Releases](https://github.com/asakue/nexus-discord-client/releases/latest)

<br />

<img src="docs/demo.gif" alt="Nexus DSP voice pipeline and live TOML themes" width="800" />

<sub>Schematic animation illustrating the DSP pipeline and built-in TOML theme palettes.</sub>

</div>

---

## Overview

Every colour, radius, spacing, font size, and visual effect in Nexus is a theme token stored in plain TOML files that hot-reload while the client is running. The voice stack runs a custom DSP chain (STFT noise suppression, noise gate, AGC, 3-band EQ, limiter) over RTP/XSalsa20-Poly1305 and XChaCha20-Poly1305 transport.

```text
crates/
  nexus-core/   Discord REST v10, gateway v10, voice signalling v4, data model
  nexus-audio/  capture -> DSP -> codec -> RTP, and RTP -> jitter -> codec -> speakers
  nexus-ui/     theme engine, chat rendering, settings, theme studio, eframe app
src/
  main.rs       CLI, window startup, headless self-test
  net.rs        tokio networking worker bridged to the UI via channels
```

---

## Installation

### Prebuilt Releases (Windows x86_64)

| Package | File | Size |
| :--- | :--- | :--- |
| Executable | [nexus-v0.1.1-windows-x86_64.exe](https://github.com/asakue/nexus-discord-client/releases/download/v0.1.1/nexus-v0.1.1-windows-x86_64.exe) | 24.6 MB |
| Portable archive | [nexus-v0.1.1-windows-x86_64.zip](https://github.com/asakue/nexus-discord-client/releases/download/v0.1.1/nexus-v0.1.1-windows-x86_64.zip) | 9.6 MB |
| Checksums | [SHA256SUMS-v0.1.1.txt](https://github.com/asakue/nexus-discord-client/releases/download/v0.1.1/SHA256SUMS-v0.1.1.txt) | 198 B |

### Build from Source

Requires Rust 1.80+ and a C linker (MSVC on Windows). Audio uses CPAL/WASAPI with no extra system libraries.

```bash
cargo build --release
./target/release/nexus            # GUI
./target/release/nexus --selftest # headless audio pipeline check
```

```text
nexus [--token <TOKEN>] [--qr] [--theme <NAME>] [--theme-dir <DIR>] [--config-dir <DIR>] [--log <FILTER>] [--selftest]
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
- REST v10 client with per-route rate limiting (`X-RateLimit-*` buckets, global 429 backoff, `X-Super-Properties`).
- Gateway v10 with Hello/Identify/Resume, jittered heartbeat, zombie detection, exponential reconnect, presence updates, and op 4 voice state.
- Voice signalling v4 (Identify, Ready, UDP IP discovery, Select Protocol, Session Description) with persistent heartbeating.
- RTP with audio-level extension and `normal`, `lite`, `suffix`, plus `aead_xchacha20_poly1305_rtpsize` encryption modes.

### Audio DSP Pipeline (`crates/nexus-audio`)
- CPAL capture (`f32`/`i16`/`u16`, any channel count, mono downmix) and windowed-sinc polyphase resampling (`44.1`/`48`/`96 kHz` -> `48 kHz` -> device rate).
- **STFT spectral noise suppression**: 10 ms window (480-point, sqrt-Hann, overlap-add), minimum-statistics noise floor over 1 s, SNR smoothing, Wiener gain with over-subtraction and asymmetric smoothing. Measured on synthetic noise: ~10.4 dB suppression with < 1 dB speech loss.
- Noise gate with hysteresis, hold, and separate attack/release.
- Speech-gated AGC followed by an instant-attack peak limiter.
- 3-band EQ, high-pass filter, and optional 50/60 Hz hum notch with live magnitude-response curve.
- Adaptive VAD and wrap-safe jitter buffer running on a dedicated audio thread alongside a `tokio::select!` networking worker (no busy-polling).

### UI & Customisation (`crates/nexus-ui`)
- Discord-proportioned layout: 72 px server rail, 240 px channel sidebar, 48 px header, 240 px member list, 52 px user panel, and custom 28 px Windows title bar.
- Stroked 24x24 vector icon set rendered directly by the painter (no emoji fonts).
- Worker-thread media loader validated against Discord CDN hosts (no auth headers), LRU-bounded in memory (256 textures) and on disk (`%TEMP%\nexus-avatars`, 100 MiB / 400 files), with click-to-zoom lightbox.
- Settings dialog (`Ctrl+,`) with a live **NEXUS** theme studio (color pickers, metric sliders, element toggles, DSP meters).
- Markdown-lite rendering, replies, reactions, embeds, pinned messages, channel search (`Ctrl+F`), quick switcher (`Ctrl+K`), edit/delete, multiline composer (`Shift+Enter`), status selector, and uploads up to 25 MiB.

---

## TOML Themes

Eight built-in themes ship on first run: `Discord Dark`, `Discord Light`, `Midnight`, `Graphite`, `Terminal`, `Glacier`, `Sakura`, and `Amber`.

```text
Windows   %APPDATA%\Nexus\themes
Linux     $XDG_CONFIG_HOME/Nexus/themes (or ~/.config/Nexus/themes)
Override  --theme-dir <DIR> or $NEXUS_THEME_DIR
```

Saving a file hot-reloads it within two seconds. See [examples/theme-ultraviolet.toml](examples/theme-ultraviolet.toml) for a full example.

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

## Testing

```bash
cargo run -- --selftest
cargo test --workspace --lib --bins
```

The workspace includes **44 unit tests** covering the DSP chain, resampler, RTP crypto, jitter buffer, theme parser, message formatting, auth response shapes, and an RSA-OAEP QR round trip.

---

## Limitations

- **Opus** is gated behind `--features nexus-audio/opus` and requires system `libopus`. Without it, the pipeline runs with a PCM test codec.
- **DAVE / MLS voice E2EE** is not yet implemented; servers enforcing DAVE may reject voice connections.
- **Unofficial client**: using user tokens violates Discord's Terms of Service and carries account risk. Bot tokens (`Bot <token>`) work for REST/gateway paths.
- **Token storage**: encrypted with Windows DPAPI (`CryptProtectData`) on Windows; `0600` file permissions on Unix.
- **Roadmap**: threads, forums, and DM creation UI are not yet wired. See [docs/ROADMAP.md](docs/ROADMAP.md).
- Captchas are never automated or bypassed; use QR or browser CDP sign-in instead.

---

## Keyboard Shortcuts

| Shortcut | Action |
| :--- | :--- |
| `Enter` / `Shift+Enter` | Send message / insert newline |
| `Ctrl+F` | Search channel messages |
| `Ctrl+K` | Quick channel switcher |
| `Ctrl+,` / `Esc` | Open / close settings |
| `Ctrl+Shift+M` | Toggle mute |
| `Ctrl+Shift+D` | Toggle deafen |

## License

[MIT](LICENSE)
