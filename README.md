# Nexus

[![ci](https://github.com/asakue/nexus-discord-client/actions/workflows/ci.yml/badge.svg)](https://github.com/asakue/nexus-discord-client/actions/workflows/ci.yml)

A Discord client written in Rust with a fully data-driven UI: **every colour, radius, spacing, font size and effect is a theme token**, themes are plain TOML files, and they hot-reload while the client is running. The voice path is a real DSP chain (STFT noise suppression, gate, AGC, EQ, limiter) plus RTP/XSalsa20-Poly1305 transport — not a wrapper around a webview.

```
crates/
  nexus-core/   Discord REST v10, gateway v10, voice signalling v4, data model
  nexus-audio/  capture -> DSP -> codec -> RTP, and RTP -> jitter -> codec -> speakers
  nexus-ui/     theme engine, chat rendering, settings, theme studio, eframe app
src/
  main.rs       CLI + window startup + headless self-test
  net.rs        networking worker (tokio) bridged to the UI with channels
```

## Build & run

```bash
cargo build --release
./target/release/nexus            # GUI
./target/release/nexus --selftest # headless audio pipeline check
```

Requirements: Rust 1.80+, a C linker (MSVC on Windows). Audio uses CPAL/WASAPI, so no extra system libraries are needed.

```
nexus [--token <TOKEN>] [--qr] [--theme <NAME>] [--theme-dir <DIR>] [--config-dir <DIR>] [--log <FILTER>] [--selftest]
```

You can also pass the token through the `DISCORD_TOKEN` environment variable so it never lands in the shell history.

## Signing in

Three ways in, all of them ending in the same session token:

| Method | What happens | Reality check |
|---|---|---|
| **QR code** (default tab) | `wss://remote-auth-gateway.discord.gg/?v=2`: RSA-2048 key exchange, `nonce_proof`, `pending_remote_init` -> QR, phone approves -> `finish` with an RSA-OAEP encrypted token | No captcha, no password, no token in a file until the phone approves. Works from any IP. |
| **Email + password** | `POST /auth/login` with `X-Fingerprint` (from `/experiments`), `X-Super-Properties`, then `POST /auth/mfa/totp` or `/auth/mfa/backup` when a second factor is asked for | Discord increasingly answers with `captcha_key: ["captcha-required"]` for unfamiliar clients/IPs. A captcha must be solved by a human in a browser, so the client reports it and offers QR instead. The password is used for one request and never written. |
| **Token** | Send a token you already have | Nothing to do. |
| **Browser** (Token tab) | Launch Edge/Chrome on `discord.com/login` with a throwaway profile, then read `localStorage.token` over CDP once the page has it | Solves the captcha problem: the person signs in in a real browser, the client only collects the token. Verified: the tab is reachable and readable over CDP. |

Both handshakes are implemented in `crates/nexus-core/src/auth.rs` and verified against the live servers with two diagnostics:

```bash
cargo run -p nexus-core --example qr_probe     # prints a real https://discord.com/ra/... code
cargo run -p nexus-core --example login_probe  # one password attempt with fake credentials (expects a captcha demand or INVALID_LOGIN)
```

`nexus --qr` opens the window already showing a QR code, `nexus --browser` opens the browser login straight away.

Both `auth/login` and the legacy remote-auth ticket exchange are captcha-gated per IP on some networks — a bare `curl` with a different TLS fingerprint gets `captcha-required` too, so this is not a header problem. From such an IP the QR flow cannot finish: Discord answers `pending_login`, never sends the `finish` op with the token, and the REST exchange is refused. Use the browser route or paste a token there.

## What is implemented

**Discord protocol**
- Authentication: email/password with `X-Fingerprint`, TOTP and backup codes, and the QR (remote auth v2) flow with RSA-OAEP — see "Signing in" below.
- REST v10 client with a real per-route rate limiter (bucket tracking from `X-RateLimit-*`, global 429 backoff, `X-Super-Properties` for user tokens).
- Gateway v10: Hello/Identify/Resume, heartbeat with jitter and zombie detection, exponential reconnect, presence updates, op 4 voice state.
- Voice signalling v4: Identify → Ready → IP discovery over UDP → Select Protocol → Session Description, with XSalsa20-Poly1305 key setup.
- RTP: header + audio-level extension, three Discord encryption modes (`normal`, `lite`, `suffix`), AES-free XSalsa20-Poly1305 via `xsalsa20poly1305`.

**Audio pipeline** (`crates/nexus-audio`)
- Capture: CPAL input, any sample format (f32/i16/u16), any channel count, downmixed to mono.
- Resampling: windowed-sinc polyphase converter, 44.1/48/96 kHz → 48 kHz and 48 kHz → device rate.
- **Spectral noise suppression**: 10 ms STFT (480-point, sqrt-Hann, perfect-reconstruction overlap-add), minimum-statistics noise floor over a 1 s window, SNR smoothing in the frequency domain, Wiener gain with over-subtraction, asymmetric gain smoothing to kill musical noise. Measured on synthetic noise: ~10 dB suppression with < 1 dB loss on speech.
- Noise gate with hysteresis, hold and independent attack/release.
- AGC that only adapts while speech is present, followed by a peak limiter with instant attack.
- 3-band EQ + high-pass + optional 50/60 Hz hum notch, all drawn live as a magnitude-response curve.
- VAD: adaptive noise floor, zero-crossing voicing bonus, hangover frames, confidence value.
- Jitter buffer: wrap-safe extended sequence numbers, adaptive target depth, loss/reorder accounting.
- Decode thread, mixer, volume, deafen, push-to-talk flags.

**UI** (Discord-shaped, own tokens)
- Layout matches the real client: 72 px server rail with pill indicator and squircle morph, 240 px channel sidebar with collapsible categories and voice channels, 48 px channel header with topic, member counter, search field and the tool cluster, 240 px member list with presence dots, 52 px user panel with mic/headset/gear, voice status block, rounded composer with the plus button and the emoji/gift/GIF row.
- Message rows with the avatar gutter, name colours, timestamps, grouping, hover wash and a floating hover toolbar, day dividers, replies, reactions, embeds, attachments, edited tag, typing indicator.
- Interface font: Segoe UI / Segoe UI Semibold when present, egui's bundled face otherwise.
- **Vector icon set** (`crates/nexus-ui/src/ui/icons.rs`): every glyph — hash, speaker, mic, headset, gear, gift, GIF, sticker, reply, pin, bell, threads, members, window buttons — is a stroked 24×24 path drawn by the painter. No emoji fonts are involved, so icons inherit the theme colours and stay crisp.
- **Custom window chrome**: the Windows frame is replaced by Discord-style chrome — a 28 px title bar with drag, double-click maximise, minimise/maximise/close buttons and edge resizing.
- **Real avatars and server icons**: profile pictures and guild icons are fetched from the Discord CDN on a worker thread, decoded with `image`, cached on disk under `%TEMP%
exus-avatars` and drawn as round textures; initials remain the fallback exactly like Discord.
- **Settings** (gear in the user panel, or `Ctrl+,`) is the full-screen dialog: account, profile, privacy, authorised apps, devices, appearance (theme cards live here now), voice, notifications, keybinds, language, advanced, about — and the **NEXUS** group for the client itself: theme/colour tokens with live preview, layout and element switches, and the audio chain.
- Markdown-lite message rendering (`**bold**`, `*italic*`, `` `code` ``, ```` ```blocks``` ````, headings, quotes, links, `<@mentions>`, emoji mentions), embeds, attachments, reactions, replies, edited/pinned markers, message grouping, typing indicator.
- Settings: device pickers (live switching), volume, jitter target, every DSP knob with live meters, appearance, account.
- **Client customisation** (Settings → NEXUS): every colour token with a colour picker and live preview, every metric (rail/sidebar/member widths, row heights, radii, font sizes) with a slider, every element switch (rail, user panel, avatars, timestamps, hover toolbar, reactions, topic, wordmark, compact mode, UI scale, message font scale), and the full DSP chain (denoiser, gate, AGC, limiter, EQ) with live meters. Themes can be saved, duplicated or deleted from the same page.

## Themes

Themes are TOML. Eight ship built-in (`Discord Dark`, `Discord Light` — the reference palette, then `Midnight`, `Graphite`, `Terminal`, `Glacier`, `Sakura`, `Amber`) and are written to the theme folder on first run:

```
Windows  %APPDATA%\Nexus\themes
Linux    $XDG_CONFIG_HOME/Nexus/themes   (or ~/.config/Nexus/themes)
Override --theme-dir <DIR> or $NEXUS_THEME_DIR
```

Every field is optional — a theme can be three lines:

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

Colours accept `"#rrggbb"`, `"#rrggbbaa"`, `"#rgb"` or `[r, g, b]`. Save the file while the client runs and it reloads within two seconds; unsaved edits in the theme studio are kept until you press *Reload from disk*. `examples/theme-ultraviolet.toml` is a ready-to-copy example.

Tokens in `[palette]`: `bg`, `bg_panel`, `bg_elevated`, `bg_input`, `hover`, `active`, `border`, `text`, `text_muted`, `text_faint`, `accent`, `accent_hover`, `on_accent`, `success`, `warning`, `danger`, `link`, `mention_bg`, `selection`, `shadow`.

`[metrics]`: `radius`, `radius_small`, `border_width`, `spacing`, `padding`, `row_height`, `font_body`, `font_small`, `font_heading`, `font_title`, `avatar`, `rail_width`, `sidebar_width`, `member_width`, `message_gap`.

`[effects]`: `shadows`, `animations`, `glow`, `transparency`, `gradient`, `text_contrast`.

## Self-test

```bash
cargo run -- --selftest
```

```
input devices:  2
  - Набор микрофонов (Intel® Smart Sound)  (default)
output devices: 3
  - Динамики (Realtek(R) Audio)  (default)
speech frames:  71  in -17.6 dB -> out -17.3 dB  (gain +0.9 dB)
silence frames: 28  out -34.3 dB  (noise suppression 10.4 dB)
...
audio opened: mic = ..., speakers = ..., codec = pcm-s16le
```

`cargo test --workspace --lib --bins` runs 44 unit tests over the DSP chain, resampler, RTP crypto, jitter buffer, theme parser, message formatting and every captured auth response shape (token, 2FA ticket, captcha demand, wrong password, rate limit), plus an RSA-OAEP round trip of the QR protocol.

## Honest limitations

- **Opus is behind a feature flag.** Discord voice requires Opus. Enable it with `--features nexus-audio/opus`, which needs a system `libopus` (vcpkg, MSYS2 or your distro's package). Without it the engine runs its full DSP + transport path with a PCM test codec, so you can verify everything except talking to Discord's voice servers. This is the one piece deliberately not vendored, because writing an Opus encoder from scratch is out of scope.
- **DAVE / voice E2EE is not implemented.** Modern `aead_xchacha20_poly1305_rtpsize` RTP transport encryption and persistent voice gateway heartbeating are implemented, while MLS-based DAVE E2EE servers may still reject the connection.
- **Everything here is against Discord's ToS.** This is an unofficial client; signing in with a password, a QR approval or a copied token can all get the account terminated. Bot tokens (`Bot <token>`) work for the REST/gateway paths but bots cannot use the same voice flow.
- **Token storage**: On Windows, remembered session tokens are encrypted with Windows DPAPI (`CryptProtectData`) before writing `prefs.json`. On Unix they are stored with `0600` permissions.
- Captchas cannot be automated (and should not be). If Discord decides your login needs one, use the QR tab or browser login.
- **Attachments & media**: avatars, server icons, and image attachments are downloaded on a worker thread (validated strictly against Discord CDN hosts without auth headers), LRU-bounded in memory (256 textures) and on disk (100 MiB / 400 files), and rendered inline with click-to-zoom lightbox. Files up to 25 MiB can be uploaded via the `+` button or drag-and-drop.
- **Everyday chat**: channel message search (`Ctrl+F`), quick channel switcher (`Ctrl+K`), pinned messages viewer, message editing/deletion, reactions, multiline composer (`Shift+Enter`), and status selector are implemented; threads/forums and DM creation UI are not yet wired.
- The theme studio is not covered by automated tests; it was verified by hand.
- Audio DSP and RTP transport run on a dedicated background thread (`nexus-audio`), and the Tokio networking worker uses `tokio::select!` without busy-polling.

## Layout of a frame

1. `NexusApp::ui` polls `UiEvent`s from the networking worker.
2. `AudioEngine::tick()` pulls captured samples, runs the DSP chain, encodes and sends one RTP packet per 20 ms frame, decodes inbound packets and mixes them into the speaker queue.
3. Themes are re-scanned every 2 s; a changed TOML is applied immediately.
4. Panels are drawn: server rail, channel sidebar (with the user panel and voice block pinned to the bottom), member list, and the chat column split into header, message body and composer.
5. The settings modal is drawn last as a full-screen foreground area, so it covers the client and swallows clicks; the theme is re-applied the frame a token changes.

## Keyboard

- `Enter` sends, `Shift+Enter` inserts a newline.
- `Ctrl/Cmd+V` pastes into the token field; the field is masked.
- `Ctrl+,` opens the settings dialog, `Esc` closes it.
- `Ctrl+Shift+M` toggles the microphone, `Ctrl+Shift+D` toggles deafen.

## License

MIT.
