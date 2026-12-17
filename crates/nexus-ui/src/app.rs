//! The main window: login, guild rail, channel list, conversation, voice bar,
//! quick switcher (`Ctrl+K`), search (`Ctrl+F`), pinned messages, image lightbox, and file picker.

use crate::bridge::{LoginChallenge, UiCommand, UiEvent};
use crate::chat::{self, MessageListState};
use crate::prefs::Prefs;
use crate::theme::{self, Theme, ThemeManager};
use crate::ui as discord;
use crate::voicebar::VoiceBarState;
use crate::widgets;
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Rect, RichText, Sense, Stroke, Ui, Vec2,
};
use nexus_audio::{AudioHandle, EngineConfig};
use nexus_core::models::{
    Channel, ConnectionStatus, Event, Guild, GuildMember, Message, UploadFile, User,
};
use nexus_core::Id;
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;

const MAX_CHANNEL_MESSAGES: usize = 500;
const MAX_HISTORY_MESSAGES: usize = 1000;
const MAX_TOTAL_MESSAGES: usize = 5000;
const MAX_UPLOAD_BYTES: usize = 25 * 1024 * 1024;

/// Which sign-in method the login card shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginTab {
    Qr,
    Password,
    Token,
}

pub struct NexusApp {
    cmd_tx: UnboundedSender<UiCommand>,
    evt_rx: Receiver<UiEvent>,

    me: Option<User>,
    my_status: String,
    status_menu_open: bool,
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
    guild_members: HashMap<Id, Vec<GuildMember>>,
    presences: HashMap<Id, discord::Status>,
    guild_voice_states: HashMap<Id, HashMap<Id, Id>>,
    user_cache: HashMap<Id, User>,

    selected_guild: Option<Id>,
    selected_channel: Option<Id>,
    typing: HashMap<Id, Vec<(String, Instant)>>,
    reply_to: Option<Message>,
    editing_message: Option<Message>,
    pending_files: Vec<UploadFile>,
    emoji_picker_open: bool,
    reaction_picker_for: Option<Id>,
    composer: String,
    last_typing_sent: Instant,

    search_query: String,
    focus_search_now: bool,
    pins_open: bool,
    pins_cache: HashMap<Id, Vec<Message>>,
    quick_switcher_open: bool,
    quick_switcher_query: String,
    preview_image: Option<String>,

    themes: ThemeManager,
    prefs: Prefs,
    audio: AudioHandle,
    settings: discord::settings::SettingsState,
    collapsed: HashSet<Id>,
    base_ppp: f32,
    participants: Option<(Id, usize, usize, usize, Vec<discord::members::Member>)>,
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

fn parse_status(raw: &str) -> discord::Status {
    match raw {
        "online" => discord::Status::Online,
        "idle" => discord::Status::Idle,
        "dnd" => discord::Status::Dnd,
        _ => discord::Status::Offline,
    }
}

impl NexusApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        cmd_tx: UnboundedSender<UiCommand>,
        evt_rx: Receiver<UiEvent>,
        mut prefs: Prefs,
    ) -> Self {
        discord::install_fonts(&cc.egui_ctx);
        let dir = theme::theme_dir();
        let mut themes = ThemeManager::new(dir);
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

        let config = EngineConfig {
            input_device: prefs.input_device.clone(),
            output_device: prefs.output_device.clone(),
            dsp: prefs.dsp.clone(),
            volume: prefs.volume,
            push_to_talk: prefs.push_to_talk,
            jitter_target: prefs.jitter_target,
            ..Default::default()
        };
        let audio = AudioHandle::spawn(config);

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
            my_status: "online".into(),
            status_menu_open: false,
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
            guild_members: HashMap::new(),
            presences: HashMap::new(),
            guild_voice_states: HashMap::new(),
            user_cache: HashMap::new(),
            selected_guild: None,
            selected_channel: None,
            typing: HashMap::new(),
            reply_to: None,
            editing_message: None,
            pending_files: Vec::new(),
            emoji_picker_open: false,
            reaction_picker_for: None,
            composer: String::new(),
            last_typing_sent: Instant::now() - Duration::from_secs(10),
            search_query: String::new(),
            focus_search_now: false,
            pins_open: false,
            pins_cache: HashMap::new(),
            quick_switcher_open: false,
            quick_switcher_query: String::new(),
            preview_image: None,
            themes,
            prefs,
            audio,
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
            toast: None,
            time: 0.0,
            logo_pulse: 0.0,
        }
    }

    fn toast(&mut self, message: impl Into<String>) {
        self.toast = Some((message.into(), Instant::now()));
    }

    fn cache_user(&mut self, user: &User) {
        self.user_cache.insert(user.id, user.clone());
    }

    fn enforce_message_budget(&mut self, active_channel: Id) {
        let total: usize = self.messages.values().map(|v| v.len()).sum();
        if total <= MAX_TOTAL_MESSAGES {
            return;
        }
        let current = self.selected_channel;
        let mut keys: Vec<(Id, usize)> = self
            .messages
            .iter()
            .filter(|(&id, _)| Some(id) != current && id != active_channel)
            .map(|(&id, v)| (id, v.len()))
            .collect();
        keys.sort_by_key(|a| std::cmp::Reverse(a.1));
        let mut remaining = total;
        for (id, len) in keys {
            if remaining <= MAX_TOTAL_MESSAGES {
                break;
            }
            if len > 100 {
                if let Some(list) = self.messages.get_mut(&id) {
                    let drop_n = len - 100;
                    list.drain(..drop_n);
                    remaining -= drop_n;
                }
            }
        }
    }

    fn update_channel_last_message(&mut self, channel_id: Id, msg_id: Id) {
        for dm in &mut self.dms {
            if dm.id == channel_id {
                dm.last_message_id = Some(msg_id);
            }
        }
        for list in self.channels.values_mut() {
            for ch in list {
                if ch.id == channel_id {
                    ch.last_message_id = Some(msg_id);
                }
            }
        }
    }

    // ------------------------------------------------------------- events --

    fn poll_events(&mut self) {
        while let Ok(event) = self.evt_rx.try_recv() {
            match event {
                UiEvent::LoggedIn { user, token } => {
                    self.cache_user(&user);
                    self.presences.insert(user.id, discord::Status::Online);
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
                    if self.login_tab == LoginTab::Qr {
                        self.qr_url = None;
                        self.challenge = None;
                    }
                    self.login_error = Some(reason);
                }
                UiEvent::Guilds(guilds) => {
                    let first = guilds.first().map(|g| g.id);
                    for g in &guilds {
                        for m in &g.members {
                            if let Some(u) = &m.user {
                                self.cache_user(u);
                            }
                        }
                        for p in &g.presences {
                            self.presences.insert(p.user.id, parse_status(&p.status));
                        }
                    }
                    self.guilds = guilds;
                    if self.selected_guild.is_none() {
                        self.selected_guild = first;
                    }
                    if let Some(guild) = self.selected_guild {
                        let _ = self.cmd_tx.send(UiCommand::FetchChannels { guild });
                        let _ = self.cmd_tx.send(UiCommand::FetchGuildMembers { guild });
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
                UiEvent::Dms(dms) => {
                    for dm in &dms {
                        for u in &dm.recipients {
                            self.cache_user(u);
                        }
                    }
                    self.dms = dms;
                }
                UiEvent::Messages {
                    channel,
                    messages,
                    prepend,
                } => {
                    for m in &messages {
                        self.cache_user(&m.author);
                    }
                    let entry = self.messages.entry(channel).or_default();
                    if prepend {
                        let existing: HashSet<Id> = entry.iter().map(|m| m.id).collect();
                        let mut older: Vec<Message> = messages
                            .into_iter()
                            .filter(|m| !existing.contains(&m.id))
                            .collect();
                        older.sort_by_key(|m| m.id.0);
                        older.extend(std::mem::take(entry));
                        if older.len() > MAX_HISTORY_MESSAGES {
                            let drop_n = older.len() - MAX_HISTORY_MESSAGES;
                            older.drain(..drop_n);
                        }
                        *entry = older;
                    } else {
                        let mut newest = messages;
                        newest.sort_by_key(|m| m.id.0);
                        if newest.len() > MAX_CHANNEL_MESSAGES {
                            let drop_n = newest.len() - MAX_CHANNEL_MESSAGES;
                            newest.drain(..drop_n);
                        }
                        *entry = newest;
                    }
                    self.enforce_message_budget(channel);
                }
                UiEvent::PinnedMessages { channel, messages } => {
                    for m in &messages {
                        self.cache_user(&m.author);
                    }
                    self.pins_cache.insert(channel, messages);
                }
                UiEvent::GuildMembers { guild, members } => {
                    for m in &members {
                        if let Some(u) = &m.user {
                            self.cache_user(u);
                        }
                    }
                    self.guild_members.insert(guild, members);
                }
                UiEvent::MessageSent(message) => {
                    self.cache_user(&message.author);
                    let ch = message.channel_id;
                    let mid = message.id;
                    let entry = self.messages.entry(ch).or_default();
                    if !entry.iter().any(|m| m.id == mid) {
                        entry.push(message);
                        if entry.len() > MAX_CHANNEL_MESSAGES {
                            let drop_n = entry.len() - MAX_CHANNEL_MESSAGES;
                            entry.drain(..drop_n);
                        }
                    }
                    self.update_channel_last_message(ch, mid);
                    if self.selected_channel == Some(ch) {
                        self.prefs.read_marks.insert(ch.0.to_string(), mid.0);
                    }
                    self.enforce_message_budget(ch);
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
                    self.audio.connect_voice(*session);
                    self.toast("Подключено к голосовому каналу");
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
                self.cache_user(&message.author);
                let ch = message.channel_id;
                let mid = message.id;
                let entry = self.messages.entry(ch).or_default();
                if !entry.iter().any(|m| m.id == mid) {
                    entry.push(message);
                    if entry.len() > MAX_CHANNEL_MESSAGES {
                        let drop_n = entry.len() - MAX_CHANNEL_MESSAGES;
                        entry.drain(..drop_n);
                    }
                }
                self.update_channel_last_message(ch, mid);
                if self.selected_channel == Some(ch) {
                    self.prefs.read_marks.insert(ch.0.to_string(), mid.0);
                }
                self.enforce_message_budget(ch);
            }
            Event::MessageUpdate(partial) => {
                if let Some(list) = self.messages.get_mut(&partial.channel_id) {
                    if let Some(slot) = list.iter_mut().find(|m| m.id == partial.id) {
                        if let Some(content) = partial.content {
                            slot.content = content;
                        }
                        if let Some(edited) = partial.edited_timestamp {
                            slot.edited_timestamp = Some(edited);
                        }
                        if let Some(embeds) = partial.embeds {
                            slot.embeds = embeds;
                        }
                        if let Some(attachments) = partial.attachments {
                            slot.attachments = attachments;
                        }
                        if let Some(pinned) = partial.pinned {
                            slot.pinned = pinned;
                        }
                    }
                }
            }
            Event::MessageDelete { id, channel_id } => {
                if let Some(list) = self.messages.get_mut(&channel_id) {
                    list.retain(|m| m.id != id);
                }
            }
            Event::MessageReactionAdd(ev) => {
                let is_me = self
                    .me
                    .as_ref()
                    .map(|u| u.id == ev.user_id)
                    .unwrap_or(false);
                if let Some(list) = self.messages.get_mut(&ev.channel_id) {
                    if let Some(msg) = list.iter_mut().find(|m| m.id == ev.message_id) {
                        let ev_name = ev.emoji.get("name").and_then(|v| v.as_str());
                        let ev_id = ev.emoji.get("id").and_then(|v| v.as_str());
                        if let Some(r) = msg.reactions.iter_mut().find(|r| {
                            r.emoji.get("name").and_then(|v| v.as_str()) == ev_name
                                && r.emoji.get("id").and_then(|v| v.as_str()) == ev_id
                        }) {
                            r.count += 1;
                            if is_me {
                                r.me = true;
                            }
                        } else {
                            msg.reactions.push(nexus_core::models::Reaction {
                                count: 1,
                                me: is_me,
                                emoji: ev.emoji,
                            });
                        }
                    }
                }
            }
            Event::MessageReactionRemove(ev) => {
                let is_me = self
                    .me
                    .as_ref()
                    .map(|u| u.id == ev.user_id)
                    .unwrap_or(false);
                if let Some(list) = self.messages.get_mut(&ev.channel_id) {
                    if let Some(msg) = list.iter_mut().find(|m| m.id == ev.message_id) {
                        let ev_name = ev.emoji.get("name").and_then(|v| v.as_str());
                        let ev_id = ev.emoji.get("id").and_then(|v| v.as_str());
                        msg.reactions.retain_mut(|r| {
                            if r.emoji.get("name").and_then(|v| v.as_str()) == ev_name
                                && r.emoji.get("id").and_then(|v| v.as_str()) == ev_id
                            {
                                r.count = r.count.saturating_sub(1);
                                if is_me {
                                    r.me = false;
                                }
                                r.count > 0
                            } else {
                                true
                            }
                        });
                    }
                }
            }
            Event::PresenceUpdate(p) => {
                self.presences.insert(p.user.id, parse_status(&p.status));
            }
            Event::VoiceStateUpdate(state) => {
                if let Some(guild_id) = state.guild_id {
                    let map = self.guild_voice_states.entry(guild_id).or_default();
                    match state.channel_id {
                        Some(ch) => {
                            map.insert(state.user_id, ch);
                        }
                        None => {
                            map.remove(&state.user_id);
                        }
                    }
                }
            }
            Event::TypingStart(typing) => {
                if typing.user_id == self.me.as_ref().map(|u| u.id).unwrap_or_default() {
                    return;
                }
                let name = self
                    .user_cache
                    .get(&typing.user_id)
                    .map(|u| u.display_name().to_string())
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
                if !guild.members.is_empty() {
                    for m in &guild.members {
                        if let Some(u) = &m.user {
                            self.cache_user(u);
                        }
                    }
                    self.guild_members.insert(id, guild.members.clone());
                }
                for p in &guild.presences {
                    self.presences.insert(p.user.id, parse_status(&p.status));
                }
                if !guild.voice_states.is_empty() {
                    let map = self.guild_voice_states.entry(id).or_default();
                    for vs in &guild.voice_states {
                        if let Some(ch) = vs.channel_id {
                            map.insert(vs.user_id, ch);
                        }
                    }
                }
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
                self.guild_members.remove(&id);
                self.guild_voice_states.remove(&id);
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
                } else {
                    for u in &channel.recipients {
                        self.cache_user(u);
                    }
                    match self.dms.iter_mut().find(|c| c.id == channel.id) {
                        Some(slot) => *slot = channel,
                        None => self.dms.push(channel),
                    }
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
                self.cache_user(&ready.user);
                self.presences
                    .insert(ready.user.id, discord::Status::Online);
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
        self.editing_message = None;
        self.pins_open = false;
        self.search_query.clear();
        self.reaction_picker_for = None;
        self.mark_read(channel);
        if self
            .messages
            .get(&channel)
            .map(|m| m.is_empty())
            .unwrap_or(true)
        {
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
            self.prefs.read_marks.insert(channel.0.to_string(), id);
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
        if let Some(editing) = self.editing_message.take() {
            if !content.is_empty() && content != editing.content {
                let _ = self.cmd_tx.send(UiCommand::EditMessage {
                    channel,
                    message: editing.id,
                    content,
                });
            }
            self.composer.clear();
            return;
        }
        if content.is_empty() && self.pending_files.is_empty() {
            return;
        }
        let reply = self.reply_to.as_ref().map(|m| m.id);
        let files = std::mem::take(&mut self.pending_files);
        let _ = self.cmd_tx.send(UiCommand::SendMessage {
            channel,
            content,
            reply,
            files,
        });
        self.composer.clear();
        self.reply_to = None;
        self.emoji_picker_open = false;
    }

    fn attach_paths(&mut self, paths: Vec<std::path::PathBuf>) {
        for path in paths {
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            match std::fs::metadata(&path) {
                Ok(meta) if meta.len() > MAX_UPLOAD_BYTES as u64 => {
                    self.toast(format!("Файл {name} превышает лимит 25 МиБ"));
                    continue;
                }
                Err(e) => {
                    self.toast(format!("Не удалось открыть {name}: {e}"));
                    continue;
                }
                _ => {}
            }
            match std::fs::read(&path) {
                Ok(bytes) => {
                    let ext = path
                        .extension()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    let content_type = match ext.as_str() {
                        "png" => "image/png",
                        "jpg" | "jpeg" => "image/jpeg",
                        "gif" => "image/gif",
                        "webp" => "image/webp",
                        "txt" | "log" | "rs" | "toml" | "json" | "md" => "text/plain",
                        "pdf" => "application/pdf",
                        _ => "application/octet-stream",
                    }
                    .to_string();
                    self.pending_files.push(UploadFile {
                        filename: name.to_string(),
                        bytes,
                        content_type,
                    });
                }
                Err(e) => self.toast(format!("Ошибка чтения {name}: {e}")),
            }
        }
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
        let monitor = self.settings.open
            && matches!(
                self.settings.tab,
                discord::settings::Tab::Voice | discord::settings::Tab::ClientAudio
            );
        self.audio.set_monitor(monitor);

        if self.prefs.push_to_talk && self.voice.connected && !ctx.egui_wants_keyboard_input() {
            let space_down = ctx.input(|i| i.key_down(egui::Key::Space));
            self.audio.set_ptt(true, space_down);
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
        self.typing.retain(|_, list| {
            list.retain(|(_, when)| when.elapsed() < Duration::from_secs(8));
            !list.is_empty()
        });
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
                                    "waiting for a session... sign in in the browser window, the token is picked up automatically",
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

    fn build_participants(&mut self, theme: &Theme) -> Vec<discord::members::Member> {
        let guild_members = self
            .selected_guild
            .and_then(|g| self.guild_members.get(&g))
            .map(|v| v.len())
            .unwrap_or(0);
        let msg_count = self
            .selected_channel
            .and_then(|c| self.messages.get(&c))
            .map(|v| v.len())
            .unwrap_or(0);
        let presence_count = self.presences.len();

        if let (Some(ch), Some((cached_ch, cached_msgs, cached_gm, cached_pr, list))) =
            (self.selected_channel, &self.participants)
        {
            if *cached_ch == ch
                && *cached_msgs == msg_count
                && *cached_gm == guild_members
                && *cached_pr == presence_count
            {
                return list.clone();
            }
        }

        let mut list: Vec<discord::members::Member> = Vec::new();
        let mut seen: HashSet<Id> = HashSet::new();
        let my_id = self.me.as_ref().map(|u| u.id);

        if let Some(guild) = self.selected_guild {
            if let Some(members) = self.guild_members.get(&guild) {
                for gm in members {
                    let Some(user) = &gm.user else { continue };
                    if seen.insert(user.id) {
                        let name = gm
                            .nick
                            .as_deref()
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| user.display_name())
                            .to_string();
                        let status = self
                            .presences
                            .get(&user.id)
                            .copied()
                            .unwrap_or(discord::Status::Offline);
                        list.push(discord::members::Member {
                            name,
                            color: chat::user_color(theme, user),
                            avatar: user.avatar_url(96),
                            status,
                            bot: user.bot,
                            is_me: my_id == Some(user.id),
                        });
                    }
                    if list.len() >= 150 {
                        break;
                    }
                }
            }
        }

        if let Some(messages) = self.selected_channel.and_then(|id| self.messages.get(&id)) {
            for message in messages.iter().rev() {
                if seen.insert(message.author.id) {
                    let status = self
                        .presences
                        .get(&message.author.id)
                        .copied()
                        .unwrap_or(discord::Status::Online);
                    list.push(discord::members::Member {
                        name: message.author.display_name().to_string(),
                        color: chat::user_color(theme, &message.author),
                        avatar: message.author.avatar_url(96),
                        status,
                        bot: message.author.bot,
                        is_me: my_id == Some(message.author.id),
                    });
                }
                if list.len() >= 150 {
                    break;
                }
            }
        }
        if let Some(me) = &self.me {
            if seen.insert(me.id) {
                list.push(discord::members::Member {
                    name: me.display_name().to_string(),
                    color: chat::user_color(theme, me),
                    avatar: me.avatar_url(96),
                    status: parse_status(&self.my_status),
                    bot: me.bot,
                    is_me: true,
                });
            }
        }

        if let Some(ch) = self.selected_channel {
            self.participants = Some((ch, msg_count, guild_members, presence_count, list.clone()));
        }
        list
    }

    fn draw_quick_switcher(&mut self, ctx: &egui::Context, theme: &Theme) {
        if !self.quick_switcher_open {
            return;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.quick_switcher_open = false;
            return;
        }
        egui::Area::new(egui::Id::unique("nexus-quick-switcher"))
            .anchor(Align2::CENTER_TOP, Vec2::new(0.0, 96.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::NONE
                    .fill(theme.floating())
                    .stroke(Stroke::new(1.0, theme.palette.border.0))
                    .corner_radius(theme.radius(theme.metrics.radius_modal))
                    .inner_margin(egui::Margin::same(14))
                    .show(ui, |ui| {
                        ui.set_width(480.0);
                        ui.label(
                            RichText::new("Быстрый переход к каналу")
                                .font(discord::bold(14.0))
                                .color(theme.text_strong()),
                        );
                        ui.add_space(6.0);
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.quick_switcher_query)
                                .hint_text("Введите название канала, сервера или ЛС...")
                                .desired_width(f32::INFINITY),
                        );
                        resp.request_focus();
                        ui.add_space(8.0);

                        let q = self.quick_switcher_query.trim().to_lowercase();
                        let mut matches: Vec<(Option<Id>, Id, String)> = Vec::new();
                        for dm in &self.dms {
                            let label = format!("@ {}", dm.label());
                            if q.is_empty() || label.to_lowercase().contains(&q) {
                                matches.push((None, dm.id, label));
                            }
                        }
                        for g in &self.guilds {
                            if let Some(chs) = self.channels.get(&g.id) {
                                for c in chs {
                                    if c.kind().is_text_like() {
                                        let label = format!("# {} · {}", c.label(), g.name);
                                        if q.is_empty() || label.to_lowercase().contains(&q) {
                                            matches.push((Some(g.id), c.id, label));
                                        }
                                    }
                                }
                            }
                        }
                        matches.truncate(12);

                        let enter_pick =
                            ui.input(|i| i.key_pressed(egui::Key::Enter)) && !matches.is_empty();
                        let mut chosen: Option<(Option<Id>, Id)> = if enter_pick {
                            Some((matches[0].0, matches[0].1))
                        } else {
                            None
                        };

                        for (guild_opt, chan_id, label) in matches {
                            if ui
                                .selectable_label(false, RichText::new(&label).size(13.5))
                                .clicked()
                            {
                                chosen = Some((guild_opt, chan_id));
                            }
                        }

                        if let Some((guild_opt, chan_id)) = chosen {
                            self.selected_guild = guild_opt;
                            if let Some(gid) = guild_opt {
                                let _ = self
                                    .cmd_tx
                                    .send(UiCommand::FetchGuildMembers { guild: gid });
                            }
                            self.select_channel(chan_id);
                            self.quick_switcher_open = false;
                            self.quick_switcher_query.clear();
                        }
                    });
            });
    }

    fn draw_pins_modal(&mut self, ctx: &egui::Context, theme: &Theme, channel_id: Id) {
        if !self.pins_open {
            return;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.pins_open = false;
            return;
        }
        egui::Area::new(egui::Id::unique("nexus-pins-modal"))
            .anchor(Align2::RIGHT_TOP, Vec2::new(-24.0, 84.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::NONE
                    .fill(theme.floating())
                    .stroke(Stroke::new(1.0, theme.palette.border.0))
                    .corner_radius(theme.radius(8.0))
                    .inner_margin(egui::Margin::same(12))
                    .show(ui, |ui| {
                        ui.set_width(380.0);
                        ui.set_max_height(440.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("Закреплённые сообщения")
                                    .font(discord::bold(14.0))
                                    .color(theme.text_strong()),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.button("✕").clicked() {
                                        self.pins_open = false;
                                    }
                                },
                            );
                        });
                        ui.separator();
                        egui::ScrollArea::vertical()
                            .id_salt("nexus-pins-scroll")
                            .max_height(380.0)
                            .show(ui, |ui| match self.pins_cache.get(&channel_id) {
                                None => {
                                    ui.spinner();
                                }
                                Some(list) if list.is_empty() => {
                                    ui.label(
                                        RichText::new("В этом канале нет закреплённых сообщений")
                                            .size(13.0)
                                            .color(theme.palette.text_muted.0),
                                    );
                                }
                                Some(list) => {
                                    for msg in list {
                                        egui::Frame::NONE
                                            .fill(theme.palette.bg_panel.0)
                                            .corner_radius(theme.radius(6.0))
                                            .inner_margin(egui::Margin::same(8))
                                            .show(ui, |ui| {
                                                ui.label(
                                                    RichText::new(msg.author.display_name())
                                                        .font(discord::bold(13.0))
                                                        .color(theme.text_strong()),
                                                );
                                                ui.label(
                                                    RichText::new(&msg.content)
                                                        .size(13.0)
                                                        .color(theme.palette.text_muted.0),
                                                );
                                            });
                                        ui.add_space(6.0);
                                    }
                                }
                            });
                    });
            });
    }

    fn draw_image_lightbox(&mut self, ctx: &egui::Context, theme: &Theme) {
        let Some(url) = self.preview_image.clone() else {
            return;
        };
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.preview_image = None;
            return;
        }
        let screen = ctx.content_rect();
        egui::Area::new(egui::Id::unique("nexus-image-lightbox"))
            .fixed_pos(screen.min)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                let (bg, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter()
                    .rect_filled(bg, CornerRadius::ZERO, Color32::from_black_alpha(200));
                if let Some((tex, nat_size)) = discord::images::texture_with_size(ctx, &url) {
                    let max_size = screen.size() * 0.85;
                    let scale = (max_size.x / nat_size.x.max(1.0))
                        .min(max_size.y / nat_size.y.max(1.0))
                        .min(1.5);
                    let draw_size = nat_size * scale;
                    let img_rect = Rect::from_center_size(screen.center(), draw_size);
                    ui.put(
                        img_rect,
                        egui::Image::new(&tex)
                            .corner_radius(theme.radius(6.0))
                            .fit_to_exact_size(draw_size),
                    );
                } else {
                    ui.painter().text(
                        screen.center(),
                        Align2::CENTER_CENTER,
                        "Загрузка...",
                        FontId::proportional(16.0),
                        Color32::WHITE,
                    );
                }
                if resp.clicked() {
                    self.preview_image = None;
                }
            });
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

        let (open_settings_key, mute_key, deafen_key, search_key, quick_key) = ui.input(|i| {
            (
                i.modifiers.command && i.key_pressed(egui::Key::Comma),
                i.modifiers.command && i.modifiers.shift && i.key_pressed(egui::Key::M),
                i.modifiers.command && i.modifiers.shift && i.key_pressed(egui::Key::D),
                i.modifiers.command && i.key_pressed(egui::Key::F),
                i.modifiers.command && i.key_pressed(egui::Key::K),
            )
        });
        if open_settings_key {
            self.settings.open = true;
        }
        if search_key {
            self.focus_search_now = true;
        }
        if quick_key {
            self.quick_switcher_open = !self.quick_switcher_open;
            self.quick_switcher_query.clear();
        }
        if mute_key {
            self.muted = !self.muted;
            self.audio.set_muted(self.muted);
            if let Some(guild) = self.voice.guild {
                let _ = self.cmd_tx.send(UiCommand::SetSelfMute {
                    guild,
                    mute: self.muted,
                    deaf: self.deafened,
                });
            }
        }
        if deafen_key {
            self.deafened = !self.deafened;
            self.audio.set_deafened(self.deafened);
            if let Some(guild) = self.voice.guild {
                let _ = self.cmd_tx.send(UiCommand::SetSelfMute {
                    guild,
                    mute: self.muted,
                    deaf: self.deafened,
                });
            }
        }

        let dropped: Vec<std::path::PathBuf> = ui.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if !dropped.is_empty() {
            self.attach_paths(dropped);
        }

        let channels = self.current_channels();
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

        let participants = self.build_participants(&theme);

        // Channel ID -> name map for resolving <#id> mentions.
        let mut channel_names: HashMap<Id, String> = HashMap::new();
        for c in &channels {
            channel_names.insert(c.id, c.label());
        }

        // Unread markers for the rail.
        let mut rail_unread: HashMap<Id, u32> = HashMap::new();
        for (guild, channels) in &self.channels {
            if channels
                .iter()
                .any(|channel| self.unread.contains(&channel.id))
            {
                rail_unread.insert(*guild, 1);
            }
        }

        // Build voice channel participants from gateway voice states.
        let mut voice_users: HashMap<Id, Vec<(String, Option<String>, discord::Status)>> =
            HashMap::new();
        if let Some(gid) = self.selected_guild {
            if let Some(vs_map) = self.guild_voice_states.get(&gid) {
                for (uid, ch_id) in vs_map {
                    if let Some(u) = self.user_cache.get(uid) {
                        let st = self
                            .presences
                            .get(uid)
                            .copied()
                            .unwrap_or(discord::Status::Online);
                        voice_users.entry(*ch_id).or_default().push((
                            u.display_name().to_string(),
                            u.avatar_url(64),
                            st,
                        ));
                    }
                }
            }
        }
        if self.voice.connected {
            if let Some(channel) = self.voice.channel {
                let me_name = self
                    .me
                    .as_ref()
                    .map(|u| u.display_name().to_string())
                    .unwrap_or_default();
                let list = voice_users.entry(channel).or_default();
                if !list.iter().any(|(n, _, _)| n == &me_name) {
                    list.push((
                        me_name,
                        self.me.as_ref().and_then(|u| u.avatar_url(64)),
                        discord::Status::Online,
                    ));
                }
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
                        ui_prefs.rail_glow,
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
                                let _ = self
                                    .cmd_tx
                                    .send(UiCommand::FetchChannels { guild: guild_id });
                                let _ = self
                                    .cmd_tx
                                    .send(UiCommand::FetchGuildMembers { guild: guild_id });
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
                    &self.presences,
                    if self.voice.connected {
                        self.voice.channel
                    } else {
                        None
                    },
                    &voice_users,
                );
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
                        let _ = self.cmd_tx.send(UiCommand::JoinVoice {
                            guild: guild_id,
                            channel: id,
                        });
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
                                let _ = self.cmd_tx.send(UiCommand::LeaveVoice { guild: guild_id });
                            }
                            self.voice.connected = false;
                            self.audio.disconnect_voice();
                        }
                    }
                    if ui_prefs.show_user_panel {
                        let action = discord::userpanel::user_panel(
                            &mut bottom_ui,
                            &theme,
                            self.me.as_ref(),
                            self.muted,
                            self.deafened,
                            &self.my_status,
                            &mut self.status_menu_open,
                        );
                        if action.open_settings {
                            self.settings.open = true;
                        }
                        if action.toggle_mute {
                            self.muted = !self.muted;
                            self.audio.set_muted(self.muted);
                            if let Some(guild) = self.voice.guild {
                                let _ = self.cmd_tx.send(UiCommand::SetSelfMute {
                                    guild,
                                    mute: self.muted,
                                    deaf: self.deafened,
                                });
                            }
                        }
                        if action.toggle_deafen {
                            self.deafened = !self.deafened;
                            self.audio.set_deafened(self.deafened);
                            if let Some(guild) = self.voice.guild {
                                let _ = self.cmd_tx.send(UiCommand::SetSelfMute {
                                    guild,
                                    mute: self.muted,
                                    deaf: self.deafened,
                                });
                            }
                        }
                        if let Some(status) = action.set_status {
                            self.my_status = status.clone();
                            if let Some(me) = &self.me {
                                self.presences.insert(me.id, parse_status(&status));
                            }
                            let _ = self.cmd_tx.send(UiCommand::SetStatus {
                                status,
                                activity: None,
                            });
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
                        discord::members::members(
                            ui,
                            &theme,
                            &participants,
                            ui_prefs.show_member_groups,
                        );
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
                let full = ui.available_rect_before_wrap();
                let header_h = m.header_height.min(full.height() * 0.4);
                let header_rect =
                    egui::Rect::from_min_size(full.min, egui::vec2(full.width(), header_h));

                let lines = self.composer.lines().count().clamp(1, 5);
                let mut composer_h = 58.0 + (lines - 1) as f32 * 18.0;
                if self.reply_to.is_some() || self.editing_message.is_some() {
                    composer_h += 22.0;
                }
                if !self.pending_files.is_empty() {
                    composer_h += 28.0;
                }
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
                let is_dm = matches!(
                    channel.kind(),
                    nexus_core::models::ChannelKind::Dm | nexus_core::models::ChannelKind::Group
                );
                let placeholder = if is_dm {
                    format!("Написать @{channel_label}")
                } else {
                    format!("Написать в #{channel_label}")
                };

                {
                    let mut header_ui = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(header_rect)
                            .layout(egui::Layout::top_down(egui::Align::Min)),
                    );
                    let focus_now = std::mem::take(&mut self.focus_search_now);
                    let header = discord::chat::channel_header(
                        &mut header_ui,
                        &theme,
                        &channel,
                        member_count,
                        self.show_members,
                        ui_prefs.show_topic,
                        ui_prefs.show_wordmark,
                        &mut self.search_query,
                        focus_now,
                    );
                    if header.toggle_members {
                        toggle_members = true;
                    }
                    if header.toggle_pins {
                        self.pins_open = !self.pins_open;
                        if self.pins_open {
                            let _ = self.cmd_tx.send(UiCommand::FetchPins {
                                channel: channel_id,
                            });
                        }
                    }
                    if header.clear_search {
                        self.search_query.clear();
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
                                &placeholder,
                                self.reply_to.as_ref(),
                                self.editing_message.as_ref(),
                                &self.pending_files,
                                &mut self.emoji_picker_open,
                            );
                            if action.send {
                                self.send_message();
                            }
                            if action.typing
                                && ui_prefs.show_typing
                                && self.last_typing_sent.elapsed() > Duration::from_secs(4)
                            {
                                self.last_typing_sent = Instant::now();
                                let _ = self.cmd_tx.send(UiCommand::Typing {
                                    channel: channel_id,
                                });
                            }
                            if action.cancel_reply {
                                self.reply_to = None;
                            }
                            if action.cancel_edit {
                                self.editing_message = None;
                                self.composer.clear();
                            }
                            if let Some(idx) = action.remove_file {
                                if idx < self.pending_files.len() {
                                    self.pending_files.remove(idx);
                                }
                            }
                            if action.attach_files {
                                let picked = pick_files_dialog();
                                if !picked.is_empty() {
                                    self.attach_paths(picked);
                                }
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
                let grow =
                    len > prev || (len > 0 && (prev == 0 || self.list_state.scroll_to_bottom));
                self.list_state.last_count.insert(channel_id, len);
                self.list_state.scroll_to_bottom = false;
                let typing = self.typing.get(&channel_id).cloned().unwrap_or_default();

                let q = self.search_query.trim().to_lowercase();
                let is_filtered = !q.is_empty();
                let empty: Vec<Message> = Vec::new();
                let all = self.messages.get(&channel_id).unwrap_or(&empty);
                let filtered: Vec<Message> = if is_filtered {
                    all.iter()
                        .filter(|m| {
                            m.content.to_lowercase().contains(&q)
                                || m.author.display_name().to_lowercase().contains(&q)
                        })
                        .cloned()
                        .collect()
                } else {
                    Vec::new()
                };
                let slice: &[Message] = if is_filtered {
                    &filtered
                } else {
                    let start = all.len().saturating_sub(200);
                    &all[start..]
                };

                let msg_action = {
                    let mut body_ui = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(body_rect)
                            .layout(egui::Layout::top_down(egui::Align::Min)),
                    );
                    body_ui.set_clip_rect(body_rect);
                    if is_filtered {
                        body_ui.horizontal(|ui| {
                            ui.add_space(m.padding_chat);
                            ui.label(
                                RichText::new(format!("Найдено сообщений: {}", slice.len()))
                                    .size(12.0)
                                    .color(theme.palette.accent.0),
                            );
                        });
                    }
                    discord::chat::messages(
                        &mut body_ui,
                        &theme,
                        self.me.as_ref(),
                        slice,
                        &channel_names,
                        &typing,
                        &mut self.reaction_picker_for,
                        grow,
                        ui_prefs.show_avatars,
                        ui_prefs.show_timestamps,
                        ui_prefs.show_hover_toolbar,
                        ui_prefs.show_reactions,
                        ui_prefs.highlight_mentions,
                        ui_prefs.clock_24h,
                        is_filtered,
                    )
                };

                if let Some(message) = msg_action.reply {
                    self.editing_message = None;
                    self.reply_to = Some(message);
                }
                if let Some(message) = msg_action.edit {
                    self.reply_to = None;
                    self.composer = message.content.clone();
                    self.editing_message = Some(message);
                }
                if let Some(msg_id) = msg_action.delete {
                    let _ = self.cmd_tx.send(UiCommand::DeleteMessage {
                        channel: channel_id,
                        message: msg_id,
                    });
                }
                if let Some((msg_id, emoji, remove)) = msg_action.toggle_reaction {
                    let _ = self.cmd_tx.send(UiCommand::ToggleReaction {
                        channel: channel_id,
                        message: msg_id,
                        emoji,
                        remove,
                    });
                }
                if let Some(url) = msg_action.preview_image {
                    self.preview_image = Some(url);
                }
                if msg_action.load_more {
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

                self.draw_pins_modal(ui.ctx(), &theme, channel_id);
            });

        self.draw_quick_switcher(ui.ctx(), &theme);
        self.draw_image_lightbox(ui.ctx(), &theme);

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
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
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
                audio: &self.audio,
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
            self.guild_members.clear();
            self.presences.clear();
            self.guild_voice_states.clear();
            self.user_cache.clear();
            self.typing.clear();
            self.unread.clear();
            self.participants = None;
            self.pins_cache.clear();
            self.pins_open = false;
            self.pending_files.clear();
            self.editing_message = None;
            self.reply_to = None;
            self.preview_image = None;
            self.quick_switcher_open = false;
            self.selected_guild = None;
            self.selected_channel = None;
            self.login_token.clear();
            self.login_password.clear();
            self.mfa_code.clear();
            self.prefs.token.clear();
            self.voice = VoiceBarState::default();
            self.audio.disconnect_voice();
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

        let audio_snap = self.audio.snapshot();
        let busy = self.voice.connected
            || audio_snap.in_voice
            || !self.typing.is_empty()
            || self.settings.open
            || self.toast.is_some();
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
        ui.ctx().request_repaint_after(Duration::from_millis(delay));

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

#[cfg(target_os = "windows")]
fn pick_files_dialog() -> Vec<std::path::PathBuf> {
    use std::ffi::c_void;
    use std::path::PathBuf;

    #[repr(C)]
    struct OpenFileNameW {
        l_struct_size: u32,
        hwnd_owner: *mut c_void,
        h_instance: *mut c_void,
        lpstr_filter: *const u16,
        lpstr_custom_filter: *mut u16,
        n_max_cust_filter: u32,
        n_filter_index: u32,
        lpstr_file: *mut u16,
        n_max_file: u32,
        lpstr_file_title: *mut u16,
        n_max_file_title: u32,
        lpstr_initial_dir: *const u16,
        lpstr_title: *const u16,
        flags: u32,
        n_file_offset: u16,
        n_file_extension: u16,
        lpstr_def_ext: *const u16,
        l_cust_data: usize,
        lpfn_hook: *const c_void,
        lp_template_name: *const u16,
        pv_reserved: *mut c_void,
        dw_reserved: u32,
        flags_ex: u32,
    }

    const OFN_ALLOWMULTISELECT: u32 = 0x0000_0200;
    const OFN_EXPLORER: u32 = 0x0008_0000;
    const OFN_FILEMUSTEXIST: u32 = 0x0000_1000;
    const OFN_NOCHANGEDIR: u32 = 0x0000_0008;

    #[link(name = "comdlg32")]
    unsafe extern "system" {
        fn GetOpenFileNameW(lpofn: *mut OpenFileNameW) -> i32;
    }

    let mut buf = vec![0u16; 8192];
    let title: Vec<u16> = "Выберите файлы\0".encode_utf16().collect();
    let filter: Vec<u16> = "All Files\0*.*\0\0".encode_utf16().collect();
    let mut ofn = OpenFileNameW {
        l_struct_size: std::mem::size_of::<OpenFileNameW>() as u32,
        hwnd_owner: std::ptr::null_mut(),
        h_instance: std::ptr::null_mut(),
        lpstr_filter: filter.as_ptr(),
        lpstr_custom_filter: std::ptr::null_mut(),
        n_max_cust_filter: 0,
        n_filter_index: 1,
        lpstr_file: buf.as_mut_ptr(),
        n_max_file: buf.len() as u32,
        lpstr_file_title: std::ptr::null_mut(),
        n_max_file_title: 0,
        lpstr_initial_dir: std::ptr::null(),
        lpstr_title: title.as_ptr(),
        flags: OFN_ALLOWMULTISELECT | OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR,
        n_file_offset: 0,
        n_file_extension: 0,
        lpstr_def_ext: std::ptr::null(),
        l_cust_data: 0,
        lpfn_hook: std::ptr::null(),
        lp_template_name: std::ptr::null(),
        pv_reserved: std::ptr::null_mut(),
        dw_reserved: 0,
        flags_ex: 0,
    };
    let ok = unsafe { GetOpenFileNameW(&mut ofn) };
    if ok == 0 {
        return Vec::new();
    }
    let parts: Vec<String> = buf
        .split(|&c| c == 0)
        .take_while(|s| !s.is_empty())
        .map(String::from_utf16_lossy)
        .collect();
    if parts.len() <= 1 {
        parts.into_iter().map(PathBuf::from).collect()
    } else {
        let dir = PathBuf::from(&parts[0]);
        parts[1..].iter().map(|f| dir.join(f)).collect()
    }
}

#[cfg(not(target_os = "windows"))]
fn pick_files_dialog() -> Vec<std::path::PathBuf> {
    Vec::new()
}
