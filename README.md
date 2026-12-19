<div align="center">

# Nexus

**Native Rust Discord client built on `egui` with a Discord-accurate UI, its own real-time STFT DSP voice pipeline, and hot-reloading TOML themes. No WebView, no Electron.**

**English** | [Русский](README.ru.md)

[![ci](https://github.com/asakue/nexus-discord-client/actions/workflows/ci.yml/badge.svg?style=for-the-badge)](https://github.com/asakue/nexus-discord-client/actions/workflows/ci.yml)
[![Latest Release](https://img.shields.io/github/v/release/asakue/nexus-discord-client?style=for-the-badge&color=5865f2)](https://github.com/asakue/nexus-discord-client/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/asakue/nexus-discord-client/total?style=for-the-badge&color=b26bff)](https://github.com/asakue/nexus-discord-client/releases)
[![Stars](https://img.shields.io/github/stars/asakue/nexus-discord-client?style=for-the-badge&color=f59e0b)](https://github.com/asakue/nexus-discord-client/stargazers)
[![License](https://img.shields.io/github/license/asakue/nexus-discord-client?style=for-the-badge&color=10b981)](LICENSE)
![Rust](https://img.shields.io/badge/Rust-1.80%2B-ea580c?style=for-the-badge&logo=rust&logoColor=white)

<br />

<a href="https://github.com/asakue/nexus-discord-client/releases/download/v0.1.1/nexus-v0.1.1-windows-x86_64.exe">
  <img src="https://img.shields.io/badge/Download_Windows_EXE-24.6_MB-2563eb?style=for-the-badge&logo=windows&logoColor=white" alt="Download Windows EXE" />
</a>
<a href="https://github.com/asakue/nexus-discord-client/releases/download/v0.1.1/nexus-v0.1.1-windows-x86_64.zip">
  <img src="https://img.shields.io/badge/Download_Portable_ZIP-9.6_MB-4f46e5?style=for-the-badge&logo=windows&logoColor=white" alt="Download Portable ZIP" />
</a>
<a href="https://github.com/asakue/nexus-discord-client/releases/latest">
  <img src="https://img.shields.io/badge/All_Releases-Latest-18181b?style=for-the-badge&logo=github&logoColor=white" alt="All Releases" />
</a>

<br /><br />

<img src="docs/demo.gif" alt="Nexus DSP voice pipeline and live TOML themes demo" width="840" />

</div>

---

Every colour, radius, spacing, font size and effect in Nexus is a **theme token**. Themes are plain TOML files that hot-reload while the client runs. The voice path is a real DSP chain (STFT noise suppression, gate, AGC, EQ, limiter) plus RTP/XSalsa20-Poly1305 & XChaCha20-Poly1305 transport — not a wrapper around a browser engine.

```text
crates/
  nexus-core/   Discord REST v10, gateway v10, voice signalling v4, data model
  nexus-audio/  capture -> DSP -> codec -> RTP, and RTP -> jitter -> codec -> speakers
  nexus-ui/     theme engine, chat rendering, settings, theme studio, eframe app
src/
  main.rs       CLI + window startup + headless self-test
  net.rs        networking worker (tokio) bridged to the UI with channels
```

## Quick Start

### Prebuilt Releases (Windows x86_64)

- Installer / single binary: [`nexus-v0.1.1-windows-x86_64.exe`](https://github.com/asakue/nexus-discord-client/releases/download/v0.1.1/nexus-v0.1.1-windows-x86_64.exe) (`24.6 MB`)
- Portable archive: [`nexus-v0.1.1-windows-x86_64.zip`](https://github.com/asakue/nexus-discord-client/releases/download/v0.1.1/nexus-v0.1.1-windows-x86_64.zip) (`9.6 MB`)
- Checksums: [`SHA256SUMS-v0.1.1.txt`](https://github.com/asakue/nexus-discord-client/releases/download/v0.1.1/SHA256SUMS-v0.1.1.txt)

### Build & Run from Source

```bash
cargo build --release
./target/release/nexus            # GUI
./target/release/nexus --selftest # headless audio pipeline check
```

Requirements: Rust 1.80+, a C linker (MSVC on Windows). Audio uses CPAL/WASAPI, so no extra system libraries are needed.

```text
nexus [--token <TOKEN>] [--qr] [--theme <NAME>] [--theme-dir <DIR>] [--config-dir <DIR>] [--log <FILTER>] [--selftest]
```

You can also pass the token through the `DISCORD_TOKEN` environment variable so it never lands in shell history.

## Signing In

Four routes, all ending in the same session token:

| Method | What happens | Reality check |
| :--- | :--- | :--- |
| **QR code** (default tab) | `wss://remote-auth-gateway.discord.gg/?v=2`: RSA-2048 key exchange, `nonce_proof`, `pending_remote_init` -> QR, phone approves -> `finish` with RSA-OAEP encrypted token | No password written until the phone approves. Note: captcha-gated IPs may block `finish`. |
| **Email + password** | `POST /auth/login` with `X-Fingerprint` (from `/experiments`), `X-Super-Properties`, then `POST /auth/mfa/totp` or `/auth/mfa/backup` for 2FA | Discord increasingly returns `captcha-required` for unfamiliar clients/IPs. Password is used for one request and never stored. |
| **Token** | Paste an existing session token | Instant, nothing else required. |
| **Browser** (Token tab) | Launch Edge/Chrome on `discord.com/login` with a throwaway profile, then read `localStorage.token` over CDP | Solves captchas naturally in a real browser; the client only collects the token. |

Both handshakes are implemented in `crates/nexus-core/src/auth.rs` and verified with two diagnostics:

```bash
cargo run -p nexus-core --example qr_probe     # prints a real https://discord.com/ra/... code
cargo run -p nexus-core --example login_probe  # one password attempt with fake credentials
```

`nexus --qr` opens directly to the QR tab; `nexus --browser` opens browser login straight away.

## What Is Implemented

### Discord Protocol (`crates/nexus-core`)
- Auth: email/password with `X-Fingerprint`, TOTP & backup codes, QR remote-auth v2 with RSA-OAEP, and CDP browser login.
- REST v10 client with per-route rate limiter (`X-RateLimit-*` buckets, global 429 backoff, `X-Super-Properties`).
- Gateway v10: Hello/Identify/Resume, jittered heartbeat & zombie detection, exponential reconnect, presence updates, op 4 voice state.
- Voice signalling v4: Identify → Ready → UDP IP discovery → Select Protocol → Session Description, with persistent heartbeating.
- RTP: header + audio-level extension, `normal`/`lite`/`suffix` encryption modes plus `aead_xchacha20_poly1305_rtpsize`.

### Real-Time Audio DSP Pipeline (`crates/nexus-audio`)
- Capture: CPAL input, any sample format (`f32`/`i16`/`u16`), any channel count, downmixed to mono.
- Resampling: windowed-sinc polyphase converter (`44.1`/`48`/`96 kHz` → `48 kHz` → device rate).
- **Spectral noise suppression**: 10 ms STFT (480-point, sqrt-Hann, perfect-reconstruction overlap-add), minimum-statistics noise floor over 1 s, SNR smoothing, Wiener gain with over-subtraction and asymmetric smoothing to kill musical noise. Measured on synthetic noise: **~10.4 dB suppression with < 1 dB loss on speech**.
- Noise gate with hysteresis, hold, and independent attack/release.
- Speech-gated AGC followed by an instant-attack peak limiter.
- 3-band EQ + high-pass + optional 50/60 Hz hum notch with live magnitude-response curve.
- VAD: adaptive noise floor, zero-crossing voicing bonus, hangover frames, confidence meter.
- Jitter buffer: wrap-safe extended sequence numbers, adaptive target depth, loss/reorder accounting.
- Dedicated background audio thread (`nexus-audio`) + `tokio::select!` networking worker (no busy-polling).

### UI & Customisation (`crates/nexus-ui`)
- Discord-accurate layout: 72 px server rail, 240 px channel sidebar, 48 px header, 240 px member list, 52 px user panel, rounded composer.
- Custom vector icon set (`crates/nexus-ui/src/ui/icons.rs`) drawn as stroked 24×24 paths (no emoji font glitches).
- Custom 28 px Windows title bar with drag, double-click maximise, and edge resizing.
- Avatars, server icons, and inline image attachments fetched on worker threads (strict Discord CDN host allowlist, no auth headers), bounded LRU in memory (256 textures) and on disk (`%TEMP%\nexus-avatars`, 100 MiB / 400 files), with click-to-zoom lightbox.
- Full-screen Settings (`Ctrl+,`) including the **NEXUS** theme studio: live colour pickers, metric sliders, element toggles, and full DSP controls with live meters.
- Everyday chat: markdown-lite rendering, replies, reactions, embeds, pinned messages viewer, channel search (`Ctrl+F`), quick switcher (`Ctrl+K`), message edit/delete, multiline composer (`Shift+Enter`), file uploads up to 25 MiB (button or drag-and-drop), status selector.

## Themes (Live Hot-Reload TOML)

Eight themes ship built-in (`Discord Dark`, `Discord Light`, `Midnight`, `Graphite`, `Terminal`, `Glacier`, `Sakura`, `Amber`) and are written to:

```text
Windows  %APPDATA%\Nexus\themes
Linux    $XDG_CONFIG_HOME/Nexus/themes   (or ~/.config/Nexus/themes)
Override --theme-dir <DIR> or $NEXUS_THEME_DIR
```

Every field is optional — a theme can be a few lines:

```toml
name = "Ultraviolet"
dark = true

[palette]
bg = "#0b0614"
bg_panel = "#120a1f"
accent = "#b26bff"
accent_hover = "#c98bff"
text = "#f2e9ff"
text_muted = "#9d8ab8"
danger = "#ff4d8d"

[metrics]
radius = 14.0
font_body = 15.0
avatar = 38.0

[effects]
glow = true
gradient = true
shadows = true
transparency = 0.12
text_contrast = 1.05
```

Save the file while Nexus runs and it hot-reloads within two seconds. See `examples/theme-ultraviolet.toml` for a ready-to-copy template.

## Self-Test & Unit Tests

```bash
cargo run -- --selftest
cargo test --workspace --lib --bins
```

The test suite runs **44 unit tests** covering the DSP chain, resampler, RTP crypto, jitter buffer, theme parser, message formatting, captured auth response shapes, and an RSA-OAEP QR round trip.

## Honest Limitations

- **Opus is behind a feature flag (`--features nexus-audio/opus`)** and requires a system `libopus`. Without it the engine runs the full DSP + transport path with a PCM test codec.
- **DAVE / MLS voice E2EE** is not yet implemented; servers enforcing DAVE may reject voice connections.
- **Unofficial client**: using user tokens violates Discord's Terms of Service and carries account risk. Bot tokens (`Bot <token>`) work for REST/gateway paths.
- **Token storage**: encrypted with Windows DPAPI (`CryptProtectData`) on Windows, `0600` permissions on Unix.
- **Missing UI pieces**: threads/forums and DM creation UI are not yet wired. See [docs/ROADMAP.md](docs/ROADMAP.md).
- Captchas are never bypassed or automated — use QR or browser CDP login instead.

## Keyboard Shortcuts

- `Enter` — send message (`Shift+Enter` for newline)
- `Ctrl+F` — search channel messages
- `Ctrl+K` — quick channel switcher
- `Ctrl+,` — open settings (`Esc` to close)
- `Ctrl+Shift+M` — toggle mute
- `Ctrl+Shift+D` — toggle deafen

## License

Released under the [MIT License](LICENSE).
