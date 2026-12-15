//! The main window: login, guild rail, channel list, conversation and voice bar.

use crate::bridge::{LoginChallenge, UiCommand, UiEvent};
use crate::chat::{self, MessageListState};
use crate::panels::VoiceBarState;
use crate::ui as discord;
use crate::prefs::Prefs;
use crate::theme::{self, Theme, ThemeManager};
use crate::widgets;
use eframe::egui::{self, Color32, RichText, Stroke, Ui};
use nexus_audio::{AudioEngine, EngineConfig};
use nexus_core::models::{Channel, ConnectionStatus, Event, Guild, Message, User};
use nexus_core::Id;
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

/// Which sign-in method the login card shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginTab {
    Qr,
    Password,
    Token,
}

pub struct NexusApp {
    cmd_tx: Sender<UiCommand>,
    evt_rx: Receiver<UiEvent>,

    me: Option<User>,
    connection: ConnectionStatus,
    login_token: String,
    login_error: Option<String>,
    logging_in: bool,
    login_tab: LoginTab,
    login_name: String,
    login_password: String,
    mfa_code: String,
    challenge: Option<LoginChallenge>,
    qr_url: Option<String>,

    guilds: Vec<Guild>,
    channels: HashMap<Id, Vec<Channel>>,
    dms: Vec<Channel>,
    messages: HashMap<Id, Vec<Message>>,
    selected_guild: Option<Id>,
    selected_channel: Option<Id>,
    typing: HashMap<Id, Vec<(String, Instant)>>,
    reply_to: Option<Message>,
    composer: String,
    last_typing_sent: Instant,

    themes: ThemeManager,
    prefs: Prefs,
    engine: AudioEngine,
    settings: discord::settings::SettingsState,
    collapsed: HashSet<Id>,
    base_ppp: f32,
    participants: Option<(Id, usize, Vec<discord::members::Member>)>,
    unread: HashSet<Id>,
    last_input: Instant,
    list_state: MessageListState,
    voice: VoiceBarState,
    voice_pending: Option<(Id, Id)>,
    show_members: bool,
    muted: bool,
    deafened: bool,

    last_theme_scan: Instant,
    last_save: Instant,
    last_audio_retry: Instant,
    toast: Option<(String, Instant)>,
    time: f64,
    logo_pulse: f32,
}

/// Filled accent button used by the login card.
fn accent_button(ui: &mut Ui, theme: &Theme, label: &str, enabled: bool) -> egui::Response {
    let button = egui::Button::new(
        RichText::new(label)
            .color(theme.palette.on_accent.0)
            .strong(),
    )
    .fill(theme.palette.accent.0)
    .corner_radius(egui::CornerRadius::same(theme.metrics.radius_small as u8));
    ui.add_enabled(enabled, button)
}

impl NexusApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        cmd_tx: Sender<UiCommand>,
        evt_rx: Receiver<UiEvent>,
        mut prefs: Prefs,
    ) -> Self {
        discord::install_fonts(&cc.egui_ctx);
        let dir = theme::theme_dir();
        let mut themes = ThemeManager::new(dir);
        // A `--theme name` selection from the CLI wins over the saved one.
        let wanted = std::env::var("NEXUS_THEME").unwrap_or_else(|_| prefs.theme.clone());
        themes.select_by_name(&wanted);
        prefs.theme = themes.active_theme().name.clone();
        tracing::info!(
            theme = %themes.active_theme().name,
            dark = themes.active_theme().dark,
            themes = themes.themes.len(),
            "theme applied"
        );
        themes.active_theme().apply(&cc.egui_ctx);

        let mut config = EngineConfig {
            input_device: prefs.input_device.clone(),
            output_device: prefs.output_device.clone(),
            dsp: prefs.dsp.clone(),
            volume: prefs.volume,
            jitter_target: prefs.jitter_target,
            ..Default::default()
        };
        config.dsp = prefs.dsp.clone();
        let mut engine = AudioEngine::new(config);
        if let Err(e) = engine.start() {
            tracing::warn!(%e, "audio devices are not available yet");
        }

        // Dev hook: open the settings dialog straight away, e.g. while checking
        // a page renders. `NEXUS_SETTINGS_TAB=0..15`.
        let mut settings_state = discord::settings::SettingsState::default();
        if let Ok(raw) = std::env::var("NEXUS_SETTINGS_TAB") {
            if let Ok(index) = raw.parse::<usize>() {
                settings_state.open = true;
                settings_state.tab = discord::settings::Tab::ALL
                    .get(index)
                    .copied()
                    .unwrap_or(discord::settings::Tab::Appearance);
            }
        }

        let login_token = if prefs.remember_token {
            prefs.token.clone()
        } else {
            String::new()
        };
        let show_members = prefs.show_members;

        NexusApp {
            cmd_tx,
            evt_rx,
            me: None,
            connection: ConnectionStatus::Connecting,
            login_token,
            login_error: None,
            logging_in: false,
            login_tab: LoginTab::Qr,
            login_name: String::new(),
            login_password: String::new(),
            mfa_code: String::new(),
            challenge: None,
            qr_url: None,
            guilds: Vec::new(),
            channels: HashMap::new(),
            dms: Vec::new(),
            messages: HashMap::new(),
            selected_guild: None,
            selected_channel: None,
            typing: HashMap::new(),
            reply_to: None,
            composer: String::new(),
            last_typing_sent: Instant::now() - Duration::from_secs(10),
            themes,
            prefs,
            engine,
            settings: settings_state,
            collapsed: HashSet::new(),
            base_ppp: cc.egui_ctx.pixels_per_point(),
            participants: None,
            unread: HashSet::new(),
            last_input: Instant::now(),
            list_state: MessageListState::default(),
            voice: VoiceBarState::default(),
            voice_pending: None,
            show_members,
            muted: false,
            deafened: false,
            last_theme_scan: Instant::now(),
            last_save: Instant::now(),
            last_audio_retry: Instant::now(),
            toast: None,
            time: 0.0,
            logo_pulse: 0.0,
        }
    }

    fn toast(&mut self, message: impl Into<String>) {
        self.toast = Some((message.into(), Instant::now()));
    }

    // ------------------------------------------------------------- events --

    fn poll_events(&mut self) {
        while let Ok(event) = self.evt_rx.try_recv() {
            match event {
                UiEvent::LoggedIn { user, token } => {
                    self.me = Some(user);
                    self.connection = ConnectionStatus::Ready;
                    self.logging_in = false;
                    self.login_error = None;
                    self.challenge = None;
                    self.qr_url = None;
                    self.mfa_code.clear();
                    self.login_password.clear();
                    self.login_token = token.clone();
                    self.prefs.token = token;
                    self.prefs.save();
                    let _ = self.cmd_tx.send(UiCommand::FetchDms);
                }
                UiEvent::LoginChallenge(challenge) => {
                    self.logging_in = false;
                    if let LoginChallenge::Qr { url } = &challenge {
                        self.qr_url = Some(url.clone());
                    }
                    self.challenge = Some(challenge);
                }
                UiEvent::LoginFailed(reason) => {
                    self.logging_in = false;
                    // A dead QR session must not leave a spinner or a stale code
                    // on screen; the user has to request a fresh one.
                    if self.login_tab == LoginTab::Qr {
                        self.qr_url = None;
                        self.challenge = None;
                    }
                    self.login_error = Some(reason);
                }
                UiEvent::Guilds(guilds) => {
                    let first = guilds.first().map(|g| g.id);
                    self.guilds = guilds;
                    if self.selected_guild.is_none() {
                        self.selected_guild = first;
                    }
                    if let Some(guild) = self.selected_guild {
                        let _ = self.cmd_tx.send(UiCommand::FetchChannels { guild });
                    }
                }
                UiEvent::GuildChannels { guild, channels } => {
                    let mut sorted = channels;
                    sorted.sort_by_key(|c| (c.position.unwrap_or(0), c.id.0));
                    self.channels.insert(guild, sorted);
                    if self.selected_channel.is_none() {
                        let first_text = self
                            .channels
                            .get(&guild)
                            .and_then(|list| list.iter().find(|c| c.kind().is_text_like()))
                            .map(|c| c.id);
                        if let Some(channel) = first_text {
                            self.select_channel(channel);
                        }
                    }
                }
                UiEvent::Dms(dms) => self.dms = dms,
                UiEvent::Messages {
                    channel,
                    messages,
                    prepend,
                } => {
                    let entry = self.messages.entry(channel).or_default();
                    if prepend {
                        let existing: std::collections::HashSet<Id> =
                            entry.iter().map(|m| m.id).collect();
                        let mut older: Vec<Message> = messages
                            .into_iter()
                            .filter(|m| !existing.contains(&m.id))
                            .collect();
                        older.sort_by_key(|m| m.id.0);
                        older.extend(std::mem::take(entry));
                        *entry = older;
                    } else {
                        let mut newest = messages;
                        newest.sort_by_key(|m| m.id.0);
                        *entry = newest;
                    }
                }
                UiEvent::MessageSent(message) => {
                    self.messages
                        .entry(message.channel_id)
                        .or_default()
                        .push(message);
                }
                UiEvent::Gateway(event) => self.handle_gateway(event),
                UiEvent::VoiceReady(session) => {
                    self.voice.connected = true;
                    if let Some((guild, channel)) = self.voice_pending.take() {
                        self.voice.guild = Some(guild);
                        self.voice.channel = Some(channel);
                        self.voice.channel_name = self
                            .channels
                            .get(&guild)
                            .and_then(|list| list.iter().find(|c| c.id == channel))
                            .map(|c| c.label())
                            .unwrap_or_default();
                        self.voice.guild_name = self
                            .guilds
                            .iter()
                            .find(|g| g.id == guild)
                            .map(|g| g.name.clone())
                            .unwrap_or_default();
                    }
                    match self.engine.connect_voice(*session) {
                        Ok(()) => self.toast("connected to voice"),
                        Err(e) => self.toast(format!("voice transport failed: {e}")),
                    }
                }
                UiEvent::VoiceFailed(reason) => {
                    self.voice_pending = None;
                    self.voice.connected = false;
                    self.toast(format!("voice: {reason}"));
                }
                UiEvent::Notice(message) => self.toast(message),
            }
        }
        self.after_events();
    }

    fn after_events(&mut self) {
        self.recompute_unread();
    }

    fn handle_gateway(&mut self, event: Event) {
        match event {
            Event::Status(status) => self.connection = status,
            Event::MessageCreate(message) => {
                let entry = self.messages.entry(message.channel_id).or_default();
                if !entry.iter().any(|m| m.id == message.id) {
                    entry.push(message);
                }
            }
            Event::MessageUpdate(message) => {
                if let Some(list) = self.messages.get_mut(&message.channel_id) {
                    if let Some(slot) = list.iter_mut().find(|m| m.id == message.id) {
                        *slot = message;
                    }
                }
            }
            Event::MessageDelete { id, channel_id } => {
                if let Some(list) = self.messages.get_mut(&channel_id) {
                    list.retain(|m| m.id != id);
                }
            }
            Event::TypingStart(typing) => {
                if typing.user_id == self.me.as_ref().map(|u| u.id).unwrap_or_default() {
                    return;
                }
                let name = self
                    .messages
                    .values()
                    .flatten()
                    .find(|m| m.author.id == typing.user_id)
                    .map(|m| m.author.display_name().to_string())
                    .unwrap_or_else(|| "someone".into());
                let list = self.typing.entry(typing.channel_id).or_default();
                list.retain(|(_, when)| when.elapsed() < Duration::from_secs(8));
                if !list.iter().any(|(n, _)| n == &name) {
                    list.push((name, Instant::now()));
                }
            }
            Event::GuildCreate(guild) => {
                if guild.unavailable {
                    return;
                }
                let id = guild.id;
                let channels = guild.channels.clone();
                if let Some(existing) = self.guilds.iter_mut().find(|g| g.id == id) {
                    *existing = guild;
                } else {
                    self.guilds.push(guild);
                }
                if !channels.is_empty() {
                    let mut sorted = channels;
                    sorted.sort_by_key(|c| (c.position.unwrap_or(0), c.id.0));
                    self.channels.insert(id, sorted);
                }
            }
            Event::GuildDelete(id) => {
                self.guilds.retain(|g| g.id != id);
                self.channels.remove(&id);
                if self.selected_guild == Some(id) {
                    self.selected_guild = self.guilds.first().map(|g| g.id);
                }
            }
            Event::ChannelCreate(channel) | Event::ChannelUpdate(channel) => {
                if let Some(guild) = channel.guild_id {
                    let list = self.channels.entry(guild).or_default();
                    match list.iter_mut().find(|c| c.id == channel.id) {
                        Some(slot) => *slot = channel,
                        None => list.push(channel),
                    }
                } else if !self.dms.iter().any(|c| c.id == channel.id) {
                    self.dms.push(channel);
                }
            }
            Event::ChannelDelete(id) => {
                for list in self.channels.values_mut() {
                    list.retain(|c| c.id != id);
                }
                self.dms.retain(|c| c.id != id);
                if self.selected_channel == Some(id) {
                    self.selected_channel = None;
                }
            }
            Event::Ready(ready) => {
                if self.me.is_none() {
                    self.me = Some(ready.user);
                }
            }
            _ => {}
        }
    }

    fn select_channel(&mut self, channel: Id) {
        self.selected_channel = Some(channel);
        self.reply_to = None;
        self.mark_read(channel);
        if self.messages.get(&channel).map(|m| m.is_empty()).unwrap_or(true) {
            let _ = self.cmd_tx.send(UiCommand::FetchMessages {
                channel,
                before: None,
            });
        }
        self.list_state.scroll_to_bottom = true;
    }

    /// Remember that everything up to `channel.last_message_id` has been seen.
    fn mark_read(&mut self, channel: Id) {
        let last = self
            .current_channels()
            .into_iter()
            .chain(self.dms.iter().cloned())
            .find(|c| c.id == channel)
            .and_then(|c| c.last_message_id)
            .map(|id| id.0);
        if let Some(id) = last {
            self.prefs
                .read_marks
                .insert(channel.0.to_string(), id);
        }
    }

    /// Channels with something newer than the read mark.
    fn recompute_unread(&mut self) {
        let mut unread = HashSet::new();
        let mark = |id: Id, prefs: &Prefs| -> u64 {
            prefs
                .read_marks
                .get(&id.0.to_string())
                .copied()
                .unwrap_or(0)
        };
        for channel in self.dms.iter() {
            if let Some(last) = channel.last_message_id {
                if last.0 > mark(channel.id, &self.prefs) {
                    unread.insert(channel.id);
                }
            }
        }
        for list in self.channels.values() {
            for channel in list {
                if let Some(last) = channel.last_message_id {
                    if last.0 > mark(channel.id, &self.prefs) {
                        unread.insert(channel.id);
                    }
                }
            }
        }
        self.unread = unread;
    }

    fn send_message(&mut self) {
        let Some(channel) = self.selected_channel else {
            return;
        };
        let content = self.composer.trim().to_string();
        if content.is_empty() {
            return;
        }
        let reply = self.reply_to.as_ref().map(|m| m.id);
        let _ = self.cmd_tx.send(UiCommand::SendMessage {
            channel,
            content,
            reply,
        });
        self.composer.clear();
        self.reply_to = None;
    }

    fn current_channels(&self) -> Vec<Channel> {
        match self.selected_guild {
            Some(guild) => self.channels.get(&guild).cloned().unwrap_or_default(),
            None => self.dms.clone(),
        }
    }

    fn current_channel(&self) -> Option<Channel> {
        let id = self.selected_channel?;
        self.current_channels()
            .into_iter()
            .chain(self.dms.iter().cloned())
            .find(|c| c.id == id)
    }

    // ------------------------------------------------------------- frames --

    fn tick_background(&mut self, ctx: &egui::Context) {
        // The DSP chain only runs while it is actually needed.
        let meter = self.voice.connected
            || self.engine.in_voice()
            || (self.settings.open
                && matches!(
                    self.settings.tab,
                    discord::settings::Tab::Voice | discord::settings::Tab::ClientAudio
                ));
        if meter {
            self.engine.tick();
        } else {
            self.engine.drain_idle();
        }
        if self.last_theme_scan.elapsed() > Duration::from_secs(2) {
            self.last_theme_scan = Instant::now();
            let active = self.themes.active_theme().name.clone();
            let changed = self.themes.reload();
            if changed > 0 {
                self.themes.select_by_name(&active);
                self.themes.active_theme().apply(ctx);
                tracing::info!(changed, theme = %active, dir = %self.themes.dir.display(), "themes reloaded from disk");
            }
        }
        if let Some((_, at)) = &self.toast {
            if at.elapsed() > Duration::from_secs(4) {
                self.toast = None;
            }
        }
        // Devices can appear later (headset plugged in); keep trying.
        if !self.engine.is_running() && self.last_audio_retry.elapsed() > Duration::from_secs(5) {
            self.last_audio_retry = Instant::now();
            if let Err(e) = self.engine.start() {
                tracing::debug!(%e, "audio devices still unavailable");
            }
        }
        // Expire stale typing indicators.
        for list in self.typing.values_mut() {
            list.retain(|(_, when)| when.elapsed() < Duration::from_secs(8));
        }
    }
    fn login_screen(&mut self, ui: &mut Ui, theme: &Theme) {
        let mut action: Option<UiCommand> = None;
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() * 0.08).max(6.0));
            let (rect, _) = ui.allocate_exact_size(egui::vec2(76.0, 76.0), egui::Sense::hover());
            let painter = ui.painter();
            painter.circle_filled(rect.center(), 36.0, theme.palette.accent.alpha(0.16));
            painter.circle_stroke(
                rect.center(),
                36.0,
                Stroke::new(2.0, theme.palette.accent.alpha(0.55)),
            );
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "N",
                egui::FontId::proportional(34.0),
                theme.palette.accent.0,
            );

            ui.add_space(12.0);
            ui.label(
                RichText::new("Nexus")
                    .size(theme.metrics.font_title + 6.0)
                    .strong()
                    .color(theme.palette.text.0),
            );
            ui.label(
                RichText::new("a themeable Discord client, written in Rust")
                    .size(theme.metrics.font_small + 1.0)
                    .color(theme.palette.text_muted.0),
            );
            ui.add_space(18.0);

            // ---- sign-in method ----
            ui.horizontal(|ui| {
                let radius = egui::CornerRadius::same(theme.metrics.radius_small as u8);
                for (tab, label) in [
                    (LoginTab::Qr, "QR code"),
                    (LoginTab::Password, "Password"),
                    (LoginTab::Token, "Token"),
                ] {
                    let selected = self.login_tab == tab;
                    let text = RichText::new(label)
                        .size(theme.metrics.font_small + 1.0)
                        .color(if selected {
                            theme.palette.on_accent.0
                        } else {
                            theme.palette.text_muted.0
                        });
                    let button = egui::Button::new(text)
                        .fill(if selected {
                            theme.palette.accent.0
                        } else {
                            theme.palette.bg_elevated.alpha(0.8)
                        })
                        .corner_radius(radius);
                    if ui.add(button).clicked() {
                        self.login_tab = tab;
                        self.login_error = None;
                        self.logging_in = false;
                        if tab != LoginTab::Qr {
                            self.qr_url = None;
                            self.challenge = None;
                            action = Some(UiCommand::LoginQrCancel);
                        }
                    }
                }
            });
            ui.add_space(12.0);

            egui::Frame::NONE
                .fill(theme.palette.bg_panel.alpha(0.9))
                .stroke(Stroke::new(1.0, theme.palette.border.0))
                .corner_radius(egui::CornerRadius::same(theme.metrics.radius as u8))
                .inner_margin(egui::Margin::same((theme.metrics.padding * 1.6) as i8))
                .show(ui, |ui| {
                    ui.set_width(380.0);
                    let dim = theme.palette.text_faint.0;
                    let small = theme.metrics.font_small - 1.0;

                    match self.login_tab {
                        LoginTab::Password => {
                            ui.label(RichText::new("EMAIL OR USERNAME").size(small).color(dim));
                            ui.add_space(4.0);
                            ui.add(
                                egui::TextEdit::singleline(&mut self.login_name)
                                    .hint_text("you@example.com")
                                    .desired_width(f32::INFINITY),
                            );
                            ui.add_space(8.0);
                            ui.label(RichText::new("PASSWORD").size(small).color(dim));
                            ui.add_space(4.0);
                            ui.add(
                                egui::TextEdit::singleline(&mut self.login_password)
                                    .password(true)
                                    .hint_text("your password")
                                    .desired_width(f32::INFINITY),
                            );
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new(
                                    "The password is used once to obtain a session token and is never stored.",
                                )
                                .size(small)
                                .color(dim),
                            );
                            ui.add_space(10.0);
                            let enabled = !self.login_name.trim().is_empty()
                                && !self.login_password.is_empty()
                                && !self.logging_in;
                            if accent_button(ui, theme, "Sign in", enabled).clicked() {
                                self.logging_in = true;
                                self.login_error = None;
                                let login = self.login_name.trim().to_string();
                                let password = std::mem::take(&mut self.login_password);
                                action = Some(UiCommand::LoginPassword { login, password });
                            }
                        }
                        LoginTab::Token => {
                            ui.label(RichText::new("ACCOUNT TOKEN").size(small).color(dim));
                            ui.add_space(4.0);
                            ui.add(
                                egui::TextEdit::singleline(&mut self.login_token)
                                    .password(true)
                                    .hint_text("paste your token")
                                    .desired_width(f32::INFINITY)
                                    .font(egui::TextStyle::Monospace),
                            );
                            ui.add_space(8.0);
                            ui.checkbox(&mut self.prefs.remember_token, "remember the token");
                            ui.add_space(10.0);
                            let enabled = !self.login_token.trim().is_empty() && !self.logging_in;
                            if accent_button(ui, theme, "Connect", enabled).clicked() {
                                self.logging_in = true;
                                self.login_error = None;
                                self.prefs.token = self.login_token.trim().to_string();
                                self.prefs.save();
                                action = Some(UiCommand::Login {
                                    token: self.login_token.trim().to_string(),
                                });
                            }
                            ui.add_space(10.0);
                            ui.separator();
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new(
                                    "Discord captcha-gates this IP, so it also has to be solved in a browser. Let the app open one, sign in there, and it will pick the token up.",
                                )
                                .size(small)
                                .color(dim),
                            );
                            ui.add_space(6.0);
                            if accent_button(ui, theme, "Sign in through a browser", !self.logging_in)
                                .clicked()
                            {
                                self.logging_in = true;
                                self.login_error = None;
                                action = Some(UiCommand::LoginBrowser);
                            }
                        }
                        LoginTab::Qr => {
                            ui.label(
                                RichText::new(
                                    "Open Discord on your phone, then Settings -> Scan QR Code.",
                                )
                                .size(small + 0.5)
                                .color(dim),
                            );
                            ui.add_space(10.0);
                            let in_flow = matches!(
                                self.challenge,
                                Some(LoginChallenge::Qr { .. })
                                    | Some(LoginChallenge::QrScanned { .. })
                            );
                            if let Some(url) = self.qr_url.clone() {
                                ui.vertical_centered(|ui| {
                                    widgets::qr_code(ui, theme, &url, 212.0);
                                });
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new("waiting for approval...")
                                        .size(small)
                                        .color(dim),
                                );
                                if let Some(LoginChallenge::QrScanned { user }) =
                                    self.challenge.clone()
                                {
                                    ui.label(
                                        RichText::new(format!("scanning as {user}"))
                                            .size(small + 0.5)
                                            .color(theme.palette.success.0),
                                    );
                                }
                                ui.add_space(8.0);
                                if ui.button("Cancel").clicked() {
                                    self.qr_url = None;
                                    self.challenge = None;
                                    action = Some(UiCommand::LoginQrCancel);
                                }
                            } else if in_flow {
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    ui.label(
                                        RichText::new("creating a QR code...")
                                            .size(small + 0.5)
                                            .color(dim),
                                    );
                                });
                                if ui.button("Cancel").clicked() {
                                    self.challenge = None;
                                    action = Some(UiCommand::LoginQrCancel);
                                }
                            } else if accent_button(ui, theme, "Generate QR code", !self.logging_in)
                                .clicked()
                            {
                                self.logging_in = true;
                                self.login_error = None;
                                action = Some(UiCommand::LoginQr);
                            }
                        }
                    }

                    // ---- second factor ----
                    if let Some(LoginChallenge::Mfa { methods }) = self.challenge.clone() {
                        ui.add_space(10.0);
                        ui.separator();
                        ui.add_space(6.0);
                        let hint = if methods.iter().any(|m| m == "totp") {
                            "6-digit code, or a backup code"
                        } else {
                            "two-factor code"
                        };
                        ui.label(RichText::new("TWO-FACTOR CODE").size(small).color(dim));
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.mfa_code)
                                    .hint_text(hint)
                                    .desired_width(214.0)
                                    .font(egui::TextStyle::Monospace),
                            );
                            let enabled = !self.mfa_code.trim().is_empty();
                            if accent_button(ui, theme, "Verify", enabled).clicked() {
                                action = Some(UiCommand::LoginMfa {
                                    code: self.mfa_code.trim().to_string(),
                                });
                            }
                        });
                    }

                    // ---- captcha wall ----
                    if let Some(LoginChallenge::Captcha { service, message }) =
                        self.challenge.clone()
                    {
                        ui.add_space(10.0);
                        egui::Frame::NONE
                            .fill(theme.palette.warning.alpha(0.12))
                            .stroke(Stroke::new(1.0, theme.palette.warning.alpha(0.5)))
                            .corner_radius(egui::CornerRadius::same(
                                theme.metrics.radius_small as u8,
                            ))
                            .inner_margin(egui::Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(format!("{service} required"))
                                        .size(small + 1.0)
                                        .strong()
                                        .color(theme.palette.warning.0),
                                );
                                ui.label(
                                    RichText::new(message)
                                        .size(small)
                                        .color(theme.palette.text_muted.0),
                                );
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new(
                                        "A captcha has to be solved by a human in a browser, so it cannot be automated here. The QR code needs no captcha.",
                                    )
                                    .size(small)
                                    .color(theme.palette.text_muted.0),
                                );
                                ui.horizontal(|ui| {
                                    if ui.button("Switch to QR code").clicked() {
                                        self.login_tab = LoginTab::Qr;
                                        self.challenge = None;
                                    }
                                    if ui.button("Sign in through a browser").clicked() {
                                        self.logging_in = true;
                                        self.login_error = None;
                                        action = Some(UiCommand::LoginBrowser);
                                    }
                                });
                            });
                    }

                    if let Some(error) = &self.login_error {
                        ui.add_space(8.0);
                        ui.label(RichText::new(error).size(small).color(theme.palette.danger.0));
                    }
                    if self.logging_in && self.login_tab != LoginTab::Qr {
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(
                                RichText::new(
                                    "waiting for a session... sign in in the browser window,                                      the token is picked up automatically",
                                )
                                .size(small)
                                .color(dim),
                            );
                        });
                    }
                });

            ui.add_space(16.0);
            ui.label(
                RichText::new("theme")
                    .size(theme.metrics.font_small - 1.0)
                    .color(theme.palette.text_faint.0),
            );
            let listing: Vec<(String, [Color32; 5], bool, String)> = self
                .themes
                .themes
                .iter()
                .map(|t| (t.name.clone(), t.swatches(), t.dark, t.author.clone()))
                .collect();
            ui.horizontal(|ui| {
                for (name, swatches, dark, author) in listing {
                    let selected = name == theme.name;
                    let response = ui
                        .selectable_label(selected, RichText::new(&name).size(12.0))
                        .on_hover_text(format!(
                            "{} . {}",
                            if dark { "dark" } else { "light" },
                            author
                        ));
                    if response.clicked() {
                        self.themes.select_by_name(&name);
                        self.prefs.theme = name.clone();
                        self.prefs.save();
                        self.themes.active_theme().apply(ui.ctx());
                    }
                    widgets::swatches(ui, &swatches[..2], 8.0);
                }
            });
        });

        if let Some(command) = action {
            let _ = self.cmd_tx.send(command);
        }
    }
    fn draw(&mut self, ui: &mut Ui) {
        self.time += ui.input(|i| i.stable_dt) as f64;
        self.logo_pulse = (self.time as f32 * 1.6).sin() * 0.5 + 0.5;
        ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
        let mut theme = self.themes.active_theme().clone();
        let ui_prefs = self.prefs.ui.clone();
        if ui_prefs.compact {
            theme.metrics.avatar_message = 32.0;
            theme.metrics.channel_row = 28.0;
            theme.metrics.message_gap = 1.0;
        }
        theme.metrics.font_body *= ui_prefs.message_font_scale;

        if self.me.is_none() {
            egui::CentralPanel::default().show(ui, |ui| {
                self.login_screen(ui, &theme);
            });
            return;
        }

        let m = theme.metrics.clone();
        let mut toggle_members = false;

        let (open_settings_key, mute_key, deafen_key) = ui.input(|i| {
            (
                i.modifiers.command && i.key_pressed(egui::Key::Comma),
                i.modifiers.command && i.modifiers.shift && i.key_pressed(egui::Key::M),
                i.modifiers.command && i.modifiers.shift && i.key_pressed(egui::Key::D),
            )
        });
        if open_settings_key {
            self.settings.open = true;
        }
        if mute_key {
            self.muted = !self.muted;
            self.engine.set_muted(self.muted);
        }
        if deafen_key {
            self.deafened = !self.deafened;
            self.engine.set_deafened(self.deafened);
        }

        let channels = self.current_channels();
        // Open the first text channel like Discord does instead of an empty pane.
        if self.selected_channel.is_none() {
            if let Some(first) = channels
                .iter()
                .find(|c| c.kind().is_text_like())
                .map(|c| c.id)
            {
                self.select_channel(first);
            }
        }
        let guild = self
            .selected_guild
            .and_then(|id| self.guilds.iter().find(|g| g.id == id))
            .cloned();

        // Member list: everyone who wrote in the open channel. Rebuilt only when
        // the channel or its message count changes.
        let member_key = self.selected_channel.map(|channel| {
            (
                channel,
                self.messages.get(&channel).map(|list| list.len()).unwrap_or(0),
            )
        });
        let participants = match (member_key, &self.participants) {
            (Some((channel, count)), Some((cached_channel, cached_count, list)))
                if *cached_channel == channel && *cached_count == count =>
            {
                list.clone()
            }
            _ => {
                let mut list: Vec<discord::members::Member> = Vec::new();
                let mut seen: HashSet<Id> = HashSet::new();
                if let Some(messages) = self.selected_channel.and_then(|id| self.messages.get(&id)) {
                    for message in messages.iter().rev() {
                        if seen.insert(message.author.id) {
                            list.push(discord::members::Member {
                                name: message.author.display_name().to_string(),
                                color: chat::user_color(&theme, &message.author),
                                avatar: message.author.avatar_url(96),
                                status: discord::Status::Online,
                                bot: message.author.bot,
                                is_me: self.me.as_ref().map(|u| u.id) == Some(message.author.id),
                            });
                        }
                        if list.len() >= 48 {
                            break;
                        }
                    }
                }
                if let Some(me) = &self.me {
                    if seen.insert(me.id) {
                        list.push(discord::members::Member {
                            name: me.display_name().to_string(),
                            color: chat::user_color(&theme, me),
                            avatar: me.avatar_url(96),
                            status: discord::Status::Online,
                            bot: me.bot,
                            is_me: true,
                        });
                    }
                }
                if let Some((channel, count)) = member_key {
                    self.participants = Some((channel, count, list.clone()));
                }
                list
            }
        };

        // Unread markers for the rail.
        let mut rail_unread: HashMap<Id, u32> = HashMap::new();
        for (guild, channels) in &self.channels {
            if channels.iter().any(|channel| self.unread.contains(&channel.id)) {
                rail_unread.insert(*guild, 1);
            }
        }

        let mut voice_users: HashMap<Id, Vec<(String, discord::Status)>> = HashMap::new();
        if self.voice.connected {
            if let Some(channel) = self.voice.channel {
                let name = self
                    .me
                    .as_ref()
                    .map(|u| u.display_name().to_string())
                    .unwrap_or_default();
                voice_users.insert(channel, vec![(name, discord::Status::Online)]);
            }
        }

        // ---- server rail ----
        if ui_prefs.show_rail {
            egui::Panel::left("nexus-rail")
                .frame(egui::Frame::NONE)
                .exact_size(m.rail_width)
                .resizable(false)
                .show(ui, |ui| {
                    let mentions: HashMap<Id, u32> = HashMap::new();
                    let action = discord::rail::rail(
                        ui,
                        &theme,
                        &self.guilds,
                        self.selected_guild,
                        &rail_unread,
                        &mentions,
                    );
                    if let Some(target) = action.select {
                        match target {
                            None => {
                                self.selected_guild = None;
                                let _ = self.cmd_tx.send(UiCommand::FetchDms);
                                if let Some(first) = self
                                    .dms
                                    .iter()
                                    .find(|c| c.kind().is_text_like())
                                    .map(|c| c.id)
                                {
                                    self.select_channel(first);
                                } else {
                                    self.selected_channel = None;
                                }
                            }
                            Some(guild_id) => {
                                self.selected_guild = Some(guild_id);
                                self.selected_channel = None;
                                let _ =
                                    self.cmd_tx.send(UiCommand::FetchChannels { guild: guild_id });
                            }
                        }
                    }
                    if action.add_server {
                        self.toast("Создание серверов доступно в официальном клиенте");
                    }
                    if action.explore {
                        self.toast("Обзор серверов появится позже");
                    }
                });
        }

        // ---- channel sidebar with the user panel pinned to the bottom ----
        egui::Panel::left("nexus-channels")
            .frame(egui::Frame::NONE)
            .exact_size(m.sidebar_width)
            .resizable(false)
            .show(ui, |ui| {
                let full = ui.available_rect_before_wrap();
                let voice_h = if self.voice.connected { 66.0 } else { 0.0 };
                let user_h = if ui_prefs.show_user_panel {
                    m.user_panel_height
                } else {
                    0.0
                };
                let bottom_h = (voice_h + user_h).min((full.height() - 90.0).max(0.0));
                let top_h = (full.height() - bottom_h).max(60.0);

                let mut top_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(egui::Rect::from_min_size(
                            full.min,
                            egui::vec2(full.width(), top_h),
                        ))
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                );
                let action = discord::sidebar::sidebar(
                    &mut top_ui,
                    &theme,
                    guild.as_ref(),
                    &channels,
                    &self.dms,
                    self.selected_channel,
                    &self.collapsed,
                    &self.unread,
                    self.me.as_ref(),
                    if self.voice.connected {
                        self.voice.channel
                    } else {
                        None
                    },
                    &voice_users,
                );
                if top_ui.min_rect().right() > full.right() + 1.0 {
                    tracing::warn!(
                        used = top_ui.min_rect().right(),
                        limit = full.right(),
                        "sidebar overflows"
                    );
                }
                if let Some(id) = action.toggle_category {
                    if self.collapsed.contains(&id) {
                        self.collapsed.remove(&id);
                    } else {
                        self.collapsed.insert(id);
                    }
                }
                if let Some(id) = action.select_channel.or(action.select_dm) {
                    self.select_channel(id);
                }
                if let Some(id) = action.join_voice {
                    if let Some(guild_id) = self.selected_guild {
                        self.voice_pending = Some((guild_id, id));
                        self.toast("Подключаюсь к голосовому каналу…");
                        let _ = self
                            .cmd_tx
                            .send(UiCommand::JoinVoice { guild: guild_id, channel: id });
                    }
                }
                if action.friends {
                    self.selected_channel = None;
                }
                if action.create_channel {
                    self.toast("Каналы создаются в официальном клиенте");
                }
                if action.new_dm {
                    self.toast("Личные сообщения открываются в официальном клиенте");
                }
                if action.open_guild_menu {
                    self.toast("Меню сервера появится в следующей сборке");
                }

                if bottom_h > 0.0 {
                    let mut bottom_ui = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(egui::Rect::from_min_max(
                                egui::pos2(full.min.x, full.min.y + top_h),
                                full.max,
                            ))
                            .layout(egui::Layout::top_down(egui::Align::Min)),
                    );
                    if self.voice.connected {
                        let channel = self.voice.channel_name.clone();
                        let guild_name = self.voice.guild_name.clone();
                        let action = discord::userpanel::voice_block(
                            &mut bottom_ui,
                            &theme,
                            &channel,
                            Some(&guild_name),
                            0,
                        );
                        if action.leave_voice {
                            if let Some(guild_id) = self.voice.guild {
                                let _ =
                                    self.cmd_tx.send(UiCommand::LeaveVoice { guild: guild_id });
                            }
                            self.voice.connected = false;
                            self.engine.disconnect_voice();
                        }
                    }
                    if ui_prefs.show_user_panel {
                        let action = discord::userpanel::user_panel(
                            &mut bottom_ui,
                            &theme,
                            self.me.as_ref(),
                            self.muted,
                            self.deafened,
                        );
                        if action.open_settings {
                            self.settings.open = true;
                        }
                        if action.toggle_mute {
                            self.muted = !self.muted;
                            self.engine.set_muted(self.muted);
                        }
                        if action.toggle_deafen {
                            self.deafened = !self.deafened;
                            self.engine.set_deafened(self.deafened);
                        }
                    }
                }
            });

        // ---- members ----
        if self.show_members {
            egui::Panel::right("nexus-members")
                .frame(egui::Frame::NONE)
                .exact_size(m.member_width)
                .resizable(false)
                .show(ui, |ui| {
                    if participants.is_empty() {
                        discord::members::empty_members(ui, &theme);
                    } else {
                        discord::members::members(ui, &theme, &participants);
                    }
                });
        }

        // ---- chat ----
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
            ui.painter().rect_filled(
                ui.available_rect_before_wrap(),
                egui::CornerRadius::ZERO,
                theme.palette.bg_chat.0,
            );
            let Some(channel) = self.current_channel() else {
                ui.centered_and_justified(|ui| {
                    ui.vertical_centered(|ui| {
                        ui.label(
                            egui::RichText::new("Нет выбранного канала")
                                .font(discord::bold(20.0))
                                .color(theme.palette.text.0),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            egui::RichText::new("Выберите канал слева, чтобы начать")
                                .size(14.0)
                                .color(theme.palette.text_muted.0),
                        );
                    });
                });
                return;
            };

            let member_count = participants.len() as u32;
            // Manual split: header on top, composer at the bottom, messages
            // in between. Nested panels inside the central area are fragile.
            let full = ui.available_rect_before_wrap();
            let header_h = m.header_height.min(full.height() * 0.4);
            let header_rect = egui::Rect::from_min_size(
                full.min,
                egui::vec2(full.width(), header_h),
            );
            let composer_h = if self.reply_to.is_some() { 82.0 } else { 62.0 };
            let composer_rect = egui::Rect::from_min_max(
                egui::pos2(full.min.x, full.max.y - composer_h),
                full.max,
            );
            let body_rect = egui::Rect::from_min_max(
                egui::pos2(full.min.x, full.min.y + header_h),
                egui::pos2(full.max.x, full.max.y - composer_h),
            );

            let channel_label = channel.label();
            let channel_id = channel.id;

            {
                let mut header_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(header_rect)
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                );
                let header = discord::chat::channel_header(
                    &mut header_ui,
                    &theme,
                    &channel,
                    member_count,
                    self.show_members,
                );
                if header.toggle_members {
                    toggle_members = true;
                }
                if header.focus_search {
                    self.toast("Поиск по сообщениям появится позже");
                }
            }

            {
                let mut composer_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(composer_rect)
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                );
                composer_ui.add_space(6.0);
                composer_ui.horizontal(|ui| {
                    ui.add_space(m.padding_chat);
                    ui.vertical(|ui| {
                        ui.set_width((ui.available_width() - m.padding_chat).max(80.0));
                let action = discord::chat::composer(
                    ui,
                    &theme,
                    &mut self.composer,
                    &format!("#{channel_label}"),
                    self.reply_to.as_ref(),
                );
                if action.send {
                    self.send_message();
                }
                if action.typing && self.last_typing_sent.elapsed() > Duration::from_secs(4) {
                    self.last_typing_sent = Instant::now();
                    let _ = self.cmd_tx.send(UiCommand::Typing { channel: channel_id });
                }
                if action.cancel_reply {
                    self.reply_to = None;
                }
                    });
                });
            }

            let prev = *self.list_state.last_count.get(&channel_id).unwrap_or(&0);
            let len = self
                .messages
                .get(&channel_id)
                .map(|list| list.len())
                .unwrap_or(0);
            let grow = len > prev || (len > 0 && (prev == 0 || self.list_state.scroll_to_bottom));
            self.list_state.last_count.insert(channel_id, len);
            self.list_state.scroll_to_bottom = false;
            let typing = self.typing.get(&channel_id).cloned().unwrap_or_default();

            let (reply, load_more) = {
                let mut body_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(body_rect)
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                );
                body_ui.set_clip_rect(body_rect);
                let empty: Vec<Message> = Vec::new();
                let all = self.messages.get(&channel_id).unwrap_or(&empty);
                // Long histories are laid out entirely by egui, so only the
                // newest page is drawn; older pages come back with "Загрузить ещё".
                let start = all.len().saturating_sub(200);
                let messages = &all[start..];
                let action = discord::chat::messages(
                    &mut body_ui,
                    &theme,
                    self.me.as_ref(),
                    messages,
                    &typing,
                    grow,
                    self.prefs.ui.show_avatars,
                    self.prefs.ui.show_timestamps,
                    self.prefs.ui.show_hover_toolbar,
                );
                if body_ui.min_rect().right() > body_rect.right() + 1.0 {
                    tracing::warn!(
                        used = body_ui.min_rect().right(),
                        limit = body_rect.right(),
                        "chat content overflows the message column"
                    );
                }
                (action.reply, action.load_more)
            };
            if let Some(message) = reply {
                self.reply_to = Some(message);
            }
            if load_more {
                let before = self
                    .messages
                    .get(&channel_id)
                    .and_then(|list| list.first())
                    .map(|m| m.id);
                let _ = self.cmd_tx.send(UiCommand::FetchMessages {
                    channel: channel_id,
                    before,
                });
            }
        });

        if toggle_members {
            self.show_members = !self.show_members;
            self.prefs.show_members = self.show_members;
        }
    }

}

impl eframe::App for NexusApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.poll_events();
        self.tick_background(&ui.ctx().clone());

        {
            let theme = self.themes.active_theme().clone();
            let chrome = egui::Panel::top("nexus-titlebar")
                .frame(egui::Frame::NONE)
                .exact_size(discord::titlebar::HEIGHT)
                .show(ui, |ui| discord::titlebar::titlebar(ui, &theme))
                .inner;
            if chrome.close {
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::Close);
            }
            discord::titlebar::edge_resize(ui.ctx());
        }

        let target_ppp = self.base_ppp * self.prefs.ui.scale.clamp(0.7, 1.5);
        if (ui.ctx().pixels_per_point() - target_ppp).abs() > 0.01 {
            ui.ctx().set_pixels_per_point(target_ppp);
        }

        self.draw(ui);

        let mut logout = false;
        let mut theme_changed = false;
        {
            let theme = self.themes.active_theme().clone();
            let mut args = discord::settings::Args {
                theme,
                themes: &mut self.themes,
                prefs: &mut self.prefs,
                engine: &mut self.engine,
                me: self.me.as_ref(),
                connection: &self.connection,
                logout: &mut logout,
                theme_changed: &mut theme_changed,
            };
            theme_changed |= discord::settings::window(ui.ctx(), &mut self.settings, &mut args);
        }
        if theme_changed {
            self.themes.active_theme().apply(ui.ctx());
            self.prefs.theme = self.themes.active_theme().name.clone();
        }
        if logout {
            let _ = self.cmd_tx.send(UiCommand::Logout);
            self.me = None;
            self.guilds.clear();
            self.channels.clear();
            self.dms.clear();
            self.messages.clear();
            self.selected_guild = None;
            self.selected_channel = None;
            self.voice = VoiceBarState::default();
            self.engine.disconnect_voice();
            self.prefs.save();
        }

        if let Some((message, _)) = &self.toast {
            egui::Area::new(egui::Id::unique("nexus-toast"))
                .anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -70.0))
                .show(ui.ctx(), |ui| {
                    let theme = self.themes.active_theme();
                    egui::Frame::NONE
                        .fill(theme.palette.bg_elevated.0)
                        .stroke(Stroke::new(1.0, theme.palette.accent.alpha(0.6)))
                        .corner_radius(egui::CornerRadius::same(10))
                        .inner_margin(egui::Margin::symmetric(14, 8))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(message)
                                    .size(theme.metrics.font_small + 1.0)
                                    .color(theme.palette.text.0),
                            );
                        });
                });
        }

        // Fast frames only while something actually moves: voice meters, typing
        // indicators, open dialogs or a pointer over the window. Idle screens
        // drop to 5 Hz instead of burning a full core.
        let busy = self.voice.connected
            || self.engine.in_voice()
            || !self.typing.is_empty()
            || self.settings.open
            || self.toast.is_some();
        // Any real input restarts a short 30 Hz window for hover transitions.
        let active = ui.ctx().input(|i| {
            i.pointer.delta() != egui::Vec2::ZERO
                || i.events.iter().any(|event| {
                    matches!(
                        event,
                        egui::Event::Key { .. }
                            | egui::Event::PointerButton { .. }
                            | egui::Event::MouseWheel { .. }
                            | egui::Event::Text(_)
                    )
                })
        });
        if active {
            self.last_input = Instant::now();
        }
        let delay = if busy || self.last_input.elapsed() < Duration::from_millis(400) {
            33
        } else {
            250
        };
        ui.ctx()
            .request_repaint_after(Duration::from_millis(delay));

        if self.last_save.elapsed() > Duration::from_secs(30) {
            self.last_save = Instant::now();
            self.prefs.save();
        }
    }

    fn save(&mut self, _storage: &mut dyn eframe::Storage) {
        self.prefs.save();
    }

    fn on_exit(&mut self) {
        self.prefs.save();
    }
}
