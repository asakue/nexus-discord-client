//! The main window: login, guild rail, channel list, conversation, voice bar,
//! quick switcher (`Ctrl+K`), search (`Ctrl+F`), pinned messages, image lightbox, and file picker.

use crate::bridge::{LoginChallenge, UiCommand, UiEvent};
use crate::chat::MessageListState;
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
    compute_channel_permissions, permissions, Channel, ConnectionStatus, Event, Guild, GuildMember,
    Message, Relationship, UploadFile, User,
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
    relationships: Vec<Relationship>,
    friends_tab: discord::friends::FriendsTab,
    friends_filter: String,
    friends_add_username: String,

    selected_guild: Option<Id>,
    selected_channel: Option<Id>,
    typing: HashMap<Id, Vec<(String, Instant)>>,
    reply_to: Option<Message>,
    editing_message: Option<Message>,
    pending_files: Vec<UploadFile>,
    emoji_picker_open: bool,
    reaction_picker_for: Option<Id>,
    message_context_menu: Option<(Id, egui::Pos2)>,
    composer: String,
    last_typing_sent: Instant,

    search_query: String,
    focus_search_now: bool,
    server_search_results: Option<(Id, String, Vec<Message>)>,
    pins_open: bool,
    pins_just_opened: bool,
    pins_cache: HashMap<Id, Vec<Message>>,
    quick_switcher_open: bool,
    quick_switcher_query: String,
    quick_switcher_focus_pending: bool,
    quick_switcher_index: usize,
    guild_menu_open: bool,
    guild_menu_just_opened: bool,
    confirm_leave_guild: Option<Id>,
    add_server_open: bool,
    add_server_tab: usize,
    add_server_input: String,
    create_channel_open: bool,
    create_channel_name: String,
    create_channel_kind: u8,
    new_dm_open: bool,
    new_dm_query: String,
    create_thread_for: Option<Message>,
    create_thread_name: String,
    profile_popout_user: Option<Id>,
    profile_popout_just_opened: bool,
    preview_image: Option<String>,

    themes: ThemeManager,
    prefs: Prefs,
    audio: AudioHandle,
    settings: discord::settings::SettingsState,
    collapsed: HashSet<Id>,
    base_ppp: f32,
    participants_cache: Vec<discord::members::Member>,
    participants_dirty: bool,
    fetched_history: HashSet<Id>,
    read_marks_map: HashMap<Id, u64>,
    last_ack_sent: HashMap<Id, Instant>,
    channel_names_cache: HashMap<Id, String>,
    channel_names_dirty: bool,
    rail_unread_cache: HashMap<Id, u32>,
    rail_mentions_cache: HashMap<Id, u32>,
    unread_mentions: HashMap<Id, u32>,
    rail_unread_dirty: bool,
    voice_users_cache: HashMap<Id, Vec<(String, Option<String>, discord::Status)>>,
    voice_users_dirty: bool,
    filtered_indices: Vec<usize>,
    filtered_cache_key: Option<(Id, usize, String)>,
    unread: HashSet<Id>,
    last_input: Instant,
    last_window_size: [f32; 2],
    window_resized_at: Option<Instant>,
    list_state: MessageListState,
    voice: VoiceBarState,
    voice_pending: Option<(Option<Id>, Id)>,
    rate_limit_hits: u64,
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
        let read_marks_map = prefs.parsed_read_marks();
        let last_window_size = prefs.window;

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
            relationships: Vec::new(),
            friends_tab: discord::friends::FriendsTab::Online,
            friends_filter: String::new(),
            friends_add_username: String::new(),
            selected_guild: None,
            selected_channel: None,
            typing: HashMap::new(),
            reply_to: None,
            editing_message: None,
            pending_files: Vec::new(),
            emoji_picker_open: false,
            reaction_picker_for: None,
            message_context_menu: None,
            composer: String::new(),
            last_typing_sent: Instant::now() - Duration::from_secs(10),
            search_query: String::new(),
            focus_search_now: false,
            server_search_results: None,
            pins_open: false,
            pins_just_opened: false,
            pins_cache: HashMap::new(),
            quick_switcher_open: false,
            quick_switcher_query: String::new(),
            quick_switcher_focus_pending: false,
            quick_switcher_index: 0,
            guild_menu_open: false,
            guild_menu_just_opened: false,
            confirm_leave_guild: None,
            add_server_open: false,
            add_server_tab: 0,
            add_server_input: String::new(),
            create_channel_open: false,
            create_channel_name: String::new(),
            create_channel_kind: 0,
            new_dm_open: false,
            new_dm_query: String::new(),
            create_thread_for: None,
            create_thread_name: String::new(),
            profile_popout_user: None,
            profile_popout_just_opened: false,
            preview_image: None,
            themes,
            prefs,
            audio,
            settings: settings_state,
            collapsed: HashSet::new(),
            base_ppp: cc.egui_ctx.pixels_per_point(),
            participants_cache: Vec::new(),
            participants_dirty: true,
            fetched_history: HashSet::new(),
            read_marks_map,
            last_ack_sent: HashMap::new(),
            channel_names_cache: HashMap::new(),
            channel_names_dirty: true,
            rail_unread_cache: HashMap::new(),
            rail_mentions_cache: HashMap::new(),
            unread_mentions: HashMap::new(),
            rail_unread_dirty: true,
            voice_users_cache: HashMap::new(),
            voice_users_dirty: true,
            filtered_indices: Vec::new(),
            filtered_cache_key: None,
            unread: HashSet::new(),
            last_input: Instant::now(),
            last_window_size,
            window_resized_at: None,
            list_state: MessageListState::default(),
            voice: VoiceBarState::default(),
            voice_pending: None,
            rate_limit_hits: 0,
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

    fn close_transient_popups(&mut self) {
        self.status_menu_open = false;
        self.emoji_picker_open = false;
        self.reaction_picker_for = None;
        self.message_context_menu = None;
        self.pins_open = false;
        self.guild_menu_open = false;
        self.profile_popout_user = None;
    }

    fn set_read_mark(&mut self, channel: Id, msg_id: u64) -> bool {
        if self.read_marks_map.get(&channel).copied() != Some(msg_id) {
            self.read_marks_map.insert(channel, msg_id);
            self.prefs.read_marks.insert(channel.0.to_string(), msg_id);
            self.unread.remove(&channel);
            self.unread_mentions.remove(&channel);
            self.rail_unread_dirty = true;
            let should_ack = self
                .last_ack_sent
                .get(&channel)
                .map(|t| t.elapsed() > Duration::from_secs(3))
                .unwrap_or(true);
            if should_ack {
                self.last_ack_sent.insert(channel, Instant::now());
                let _ = self.cmd_tx.send(UiCommand::AckMessage {
                    channel,
                    message: Id(msg_id),
                });
            }
            true
        } else {
            false
        }
    }

    fn is_mention_or_dm(&self, message: &Message) -> bool {
        let Some(me) = &self.me else {
            return false;
        };
        if message.author.id == me.id {
            return false;
        }
        if message.guild_id.is_none() {
            return true;
        }
        if message.mentions.iter().any(|u| u.id == me.id) {
            return true;
        }
        let my_tag = format!("<@{}>", me.id.0);
        message.content.contains(&my_tag)
            || message.content.contains("@everyone")
            || message.content.contains("@here")
    }

    fn current_can_send(&self, channel: &Channel) -> bool {
        let Some(guild_id) = channel.guild_id else {
            return true;
        };
        let Some(me) = &self.me else {
            return true;
        };
        let Some(guild) = self.guilds.iter().find(|g| g.id == guild_id) else {
            return true;
        };
        if guild.roles.is_empty() {
            return true;
        }
        let member_roles: &[Id] = self
            .guild_members
            .get(&guild_id)
            .and_then(|list| {
                list.iter()
                    .find(|m| m.user.as_ref().is_some_and(|u| u.id == me.id))
            })
            .map(|m| m.roles.as_slice())
            .unwrap_or(&[]);
        let perms = compute_channel_permissions(guild, channel, me.id, member_roles);
        let needed = if matches!(channel.kind(), nexus_core::models::ChannelKind::Thread) {
            permissions::SEND_MESSAGES_IN_THREADS
        } else {
            permissions::SEND_MESSAGES
        };
        (perms & needed) != 0
    }

    fn overlay_modal_open(&self) -> bool {
        self.quick_switcher_open
            || self.preview_image.is_some()
            || self.settings.open
            || self.add_server_open
            || self.create_channel_open
            || self.new_dm_open
            || self.create_thread_for.is_some()
            || self.confirm_leave_guild.is_some()
    }

    // ------------------------------------------------------------- events --

    fn poll_events(&mut self, ctx: &egui::Context) {
        let window_focused = ctx.input(|i| i.focused);
        let mut had_events = false;
        while let Ok(event) = self.evt_rx.try_recv() {
            had_events = true;
            match event {
                UiEvent::LoggedIn { user, token } => {
                    self.cache_user(&user);
                    self.presences.insert(user.id, discord::Status::Online);
                    self.me = Some(user);
                    self.settings.profile_name_synced = false;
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
                    self.participants_dirty = true;
                    let _ = self.cmd_tx.send(UiCommand::FetchDms);
                    let _ = self.cmd_tx.send(UiCommand::FetchRelationships);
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
                    self.participants_dirty = true;
                    self.channel_names_dirty = true;
                    self.rail_unread_dirty = true;
                    self.voice_users_dirty = true;
                    if let Some(guild) = self.selected_guild {
                        let _ = self.cmd_tx.send(UiCommand::FetchChannels { guild });
                        let _ = self.cmd_tx.send(UiCommand::FetchGuildMembers { guild });
                    }
                }
                UiEvent::GuildChannels { guild, channels } => {
                    let mut sorted = channels;
                    // Preserve active threads received from GUILD_CREATE / THREAD_CREATE.
                    if let Some(prev) = self.channels.get(&guild) {
                        for ch in prev {
                            if matches!(ch.kind(), nexus_core::models::ChannelKind::Thread)
                                && !sorted.iter().any(|c| c.id == ch.id)
                            {
                                sorted.push(ch.clone());
                            }
                        }
                    }
                    sorted.sort_by_key(|c| (c.position.unwrap_or(0), c.id.0));
                    self.channels.insert(guild, sorted);
                    self.channel_names_dirty = true;
                    self.rail_unread_dirty = true;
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
                    self.channel_names_dirty = true;
                }
                UiEvent::DmOpened(ch) => {
                    for u in &ch.recipients {
                        self.cache_user(u);
                    }
                    let ch_id = ch.id;
                    match self.dms.iter_mut().find(|d| d.id == ch_id) {
                        Some(slot) => *slot = ch,
                        None => self.dms.insert(0, ch),
                    }
                    self.selected_guild = None;
                    self.channel_names_dirty = true;
                    self.select_channel(ch_id);
                }
                UiEvent::Relationships(list) => {
                    for rel in &list {
                        if let Some(u) = &rel.user {
                            self.cache_user(u);
                        }
                    }
                    self.relationships = list;
                }
                UiEvent::InviteCreated(url) => {
                    ctx.copy_text(url.clone());
                    self.toast(format!("Приглашение скопировано: {url}"));
                }
                UiEvent::SearchResults {
                    channel,
                    query,
                    messages,
                } => {
                    for m in &messages {
                        self.cache_user(&m.author);
                    }
                    self.server_search_results = Some((channel, query, messages));
                }
                UiEvent::ProfileUpdated(user) => {
                    self.cache_user(&user);
                    self.me = Some(user);
                    self.settings.profile_name_synced = false;
                    self.participants_dirty = true;
                }
                UiEvent::RateLimitHits(hits) => {
                    self.rate_limit_hits = hits;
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
                    self.participants_dirty = true;
                    self.filtered_cache_key = None;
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
                    self.participants_dirty = true;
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
                        self.set_read_mark(ch, mid.0);
                    }
                    self.participants_dirty = true;
                    self.filtered_cache_key = None;
                    self.enforce_message_budget(ch);
                }
                UiEvent::Gateway(event) => self.handle_gateway_with_focus(event, window_focused),
                UiEvent::VoiceReady(session) => {
                    self.voice.connected = true;
                    if let Some((guild, channel)) = self.voice_pending.take() {
                        self.voice.guild = guild;
                        self.voice.channel = Some(channel);
                        if let Some(gid) = guild {
                            self.voice.channel_name = self
                                .channels
                                .get(&gid)
                                .and_then(|list| list.iter().find(|c| c.id == channel))
                                .map(|c| c.label())
                                .unwrap_or_default();
                            self.voice.guild_name = self
                                .guilds
                                .iter()
                                .find(|g| g.id == gid)
                                .map(|g| g.name.clone())
                                .unwrap_or_default();
                        } else {
                            self.voice.channel_name = self
                                .dms
                                .iter()
                                .find(|c| c.id == channel)
                                .map(|c| c.label())
                                .unwrap_or_else(|| "Звонок".into());
                            self.voice.guild_name.clear();
                        }
                    }
                    self.voice_users_dirty = true;
                    self.audio.connect_voice(*session);
                    self.toast("Подключено к голосовому каналу");
                }
                UiEvent::VoiceFailed(reason) => {
                    self.voice_pending = None;
                    self.voice.connected = false;
                    self.voice_users_dirty = true;
                    self.toast(format!("voice: {reason}"));
                }
                UiEvent::Notice(message) => self.toast(message),
            }
        }
        if had_events {
            self.after_events();
        }
    }

    fn after_events(&mut self) {
        self.recompute_unread();
    }

    #[cfg_attr(not(test), allow(dead_code))]
    fn handle_gateway(&mut self, event: Event) {
        self.handle_gateway_with_focus(event, true);
    }

    fn handle_gateway_with_focus(&mut self, event: Event, window_focused: bool) {
        match event {
            Event::Status(status) => self.connection = status,
            Event::MessageCreate(message) => {
                self.cache_user(&message.author);
                let ch = message.channel_id;
                let mid = message.id;
                let is_ping = self.is_mention_or_dm(&message);
                let is_active = self.selected_channel == Some(ch) && window_focused;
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
                    self.set_read_mark(ch, mid.0);
                } else if is_ping {
                    *self.unread_mentions.entry(ch).or_insert(0) += 1;
                    self.rail_unread_dirty = true;
                }
                if is_ping && !is_active {
                    notify_os(
                        self.prefs.ui.notify_flash && !window_focused,
                        self.prefs.ui.notify_sound,
                    );
                }
                self.participants_dirty = true;
                self.filtered_cache_key = None;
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
                self.filtered_cache_key = None;
            }
            Event::MessageDelete { id, channel_id } => {
                if let Some(list) = self.messages.get_mut(&channel_id) {
                    list.retain(|m| m.id != id);
                }
                self.filtered_cache_key = None;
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
                self.participants_dirty = true;
                self.voice_users_dirty = true;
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
                let is_me = self
                    .me
                    .as_ref()
                    .map(|u| u.id == state.user_id)
                    .unwrap_or(false);
                if is_me {
                    if state.channel_id.is_none() {
                        self.voice_pending = None;
                        if self.voice.connected {
                            self.voice.connected = false;
                            self.voice.guild = None;
                            self.voice.channel = None;
                            self.voice.channel_name.clear();
                            self.voice.guild_name.clear();
                            self.audio.disconnect_voice();
                        }
                    } else if let Some(ch) = state.channel_id {
                        if self.voice.connected {
                            self.voice.channel = Some(ch);
                        }
                    }
                }
                self.voice_users_dirty = true;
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
                let mut channels = guild.channels.clone();
                for thread in &guild.threads {
                    if !channels.iter().any(|c| c.id == thread.id) {
                        channels.push(thread.clone());
                    }
                }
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
                    channels.sort_by_key(|c| (c.position.unwrap_or(0), c.id.0));
                    self.channels.insert(id, channels);
                }
                self.participants_dirty = true;
                self.channel_names_dirty = true;
                self.rail_unread_dirty = true;
                self.voice_users_dirty = true;
            }
            Event::GuildMembersChunk(chunk) => {
                let entry = self.guild_members.entry(chunk.guild_id).or_default();
                for member in chunk.members {
                    if let Some(u) = &member.user {
                        self.user_cache.insert(u.id, u.clone());
                        if let Some(slot) = entry
                            .iter_mut()
                            .find(|m| m.user.as_ref().is_some_and(|eu| eu.id == u.id))
                        {
                            *slot = member;
                            continue;
                        }
                    }
                    entry.push(member);
                }
                for p in chunk.presences {
                    self.presences.insert(p.user.id, parse_status(&p.status));
                }
                self.participants_dirty = true;
                self.voice_users_dirty = true;
            }
            Event::GuildRoleCreate { guild_id, role }
            | Event::GuildRoleUpdate { guild_id, role } => {
                if let Some(guild) = self.guilds.iter_mut().find(|g| g.id == guild_id) {
                    match guild.roles.iter_mut().find(|r| r.id == role.id) {
                        Some(slot) => *slot = role,
                        None => guild.roles.push(role),
                    }
                }
                self.participants_dirty = true;
            }
            Event::GuildRoleDelete { guild_id, role_id } => {
                if let Some(guild) = self.guilds.iter_mut().find(|g| g.id == guild_id) {
                    guild.roles.retain(|r| r.id != role_id);
                }
                self.participants_dirty = true;
            }
            Event::ThreadCreate(thread) | Event::ThreadUpdate(thread) => {
                if let Some(guild_id) = thread.guild_id {
                    let list = self.channels.entry(guild_id).or_default();
                    match list.iter_mut().find(|c| c.id == thread.id) {
                        Some(slot) => *slot = thread,
                        None => list.push(thread),
                    }
                }
                self.channel_names_dirty = true;
                self.rail_unread_dirty = true;
            }
            Event::ThreadDelete { id, guild_id, .. } => {
                if let Some(gid) = guild_id {
                    if let Some(list) = self.channels.get_mut(&gid) {
                        list.retain(|c| c.id != id);
                    }
                } else {
                    for list in self.channels.values_mut() {
                        list.retain(|c| c.id != id);
                    }
                }
                if self.selected_channel == Some(id) {
                    self.selected_channel = None;
                    self.participants_dirty = true;
                    self.filtered_cache_key = None;
                }
                self.channel_names_dirty = true;
            }
            Event::RelationshipAdd(rel) => {
                if let Some(u) = &rel.user {
                    self.cache_user(u);
                }
                match self.relationships.iter_mut().find(|r| r.id == rel.id) {
                    Some(slot) => *slot = rel,
                    None => self.relationships.push(rel),
                }
            }
            Event::RelationshipRemove { id } => {
                self.relationships.retain(|r| r.id != id);
            }
            Event::GuildDelete(id) => {
                self.guilds.retain(|g| g.id != id);
                self.channels.remove(&id);
                self.guild_members.remove(&id);
                self.guild_voice_states.remove(&id);
                if self.selected_guild == Some(id) {
                    self.selected_guild = self.guilds.first().map(|g| g.id);
                }
                self.participants_dirty = true;
                self.channel_names_dirty = true;
                self.rail_unread_dirty = true;
                self.voice_users_dirty = true;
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
                self.channel_names_dirty = true;
                self.rail_unread_dirty = true;
            }
            Event::ChannelDelete(id) => {
                for list in self.channels.values_mut() {
                    list.retain(|c| c.id != id);
                }
                self.dms.retain(|c| c.id != id);
                if self.selected_channel == Some(id) {
                    self.selected_channel = None;
                    self.participants_dirty = true;
                    self.filtered_cache_key = None;
                }
                self.channel_names_dirty = true;
                self.rail_unread_dirty = true;
            }
            Event::Ready(ready) => {
                self.cache_user(&ready.user);
                self.presences
                    .insert(ready.user.id, discord::Status::Online);
                if self.me.is_none() {
                    self.me = Some(ready.user);
                }
                self.fetched_history.clear();
                self.participants_dirty = true;
            }
            _ => {}
        }
    }

    fn select_channel(&mut self, channel: Id) {
        self.selected_channel = Some(channel);
        self.reply_to = None;
        self.editing_message = None;
        self.search_query.clear();
        self.server_search_results = None;
        self.close_transient_popups();
        self.participants_dirty = true;
        self.filtered_cache_key = None;
        self.mark_read(channel);
        if let Some(guild) = self.selected_guild {
            let _ = self
                .cmd_tx
                .send(UiCommand::SubscribeGuild { guild, channel });
        }
        if !self.fetched_history.contains(&channel) {
            self.fetched_history.insert(channel);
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
            .iter()
            .chain(self.dms.iter())
            .find(|c| c.id == channel)
            .and_then(|c| c.last_message_id)
            .map(|id| id.0);
        if let Some(id) = last {
            if self.set_read_mark(channel, id) {
                self.recompute_unread();
            }
        }
    }

    /// Channels with something newer than the read mark.
    fn recompute_unread(&mut self) {
        let mut unread = HashSet::new();
        for channel in self.dms.iter() {
            if let Some(last) = channel.last_message_id {
                let mark = self.read_marks_map.get(&channel.id).copied().unwrap_or(0);
                if last.0 > mark {
                    unread.insert(channel.id);
                }
            }
        }
        for list in self.channels.values() {
            for channel in list {
                if let Some(last) = channel.last_message_id {
                    let mark = self.read_marks_map.get(&channel.id).copied().unwrap_or(0);
                    if last.0 > mark {
                        unread.insert(channel.id);
                    }
                }
            }
        }
        self.unread = unread;
        self.rail_unread_dirty = true;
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

    fn current_channels(&self) -> &[Channel] {
        match self.selected_guild {
            Some(guild) => self.channels.get(&guild).map(Vec::as_slice).unwrap_or(&[]),
            None => &self.dms,
        }
    }

    fn current_channel(&self) -> Option<&Channel> {
        let id = self.selected_channel?;
        self.current_channels()
            .iter()
            .chain(self.dms.iter())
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

    fn ensure_participants(&mut self, theme_dark: bool) {
        if !self.participants_dirty {
            return;
        }
        self.participants_dirty = false;
        self.participants_cache.clear();
        let mut seen: HashSet<Id> = HashSet::new();
        let my_id = self.me.as_ref().map(|u| u.id);
        let user_color_dark = |user: &User| -> Color32 {
            const PALETTE: [(u8, u8, u8); 6] = [
                (0x58, 0x65, 0xF2),
                (0x57, 0xF2, 0x87),
                (0xF2, 0x87, 0x57),
                (0xF2, 0x57, 0x57),
                (0xA5, 0x57, 0xF2),
                (0x57, 0xC8, 0xF2),
            ];
            let base = PALETTE[((user.id.0 >> 22) % 6) as usize];
            if theme_dark {
                Color32::from_rgb(base.0, base.1, base.2)
            } else {
                Color32::from_rgb(
                    (base.0 as f32 * 0.8) as u8,
                    (base.1 as f32 * 0.8) as u8,
                    (base.2 as f32 * 0.8) as u8,
                )
            }
        };

        let role_color_for = |guild_opt: Option<Id>,
                              roles: &[Id],
                              fallback: Color32|
         -> (Color32, Vec<(String, Color32)>, i32) {
            let Some(gid) = guild_opt else {
                return (fallback, Vec::new(), 0);
            };
            let Some(guild) = self.guilds.iter().find(|g| g.id == gid) else {
                return (fallback, Vec::new(), 0);
            };
            let mut matched: Vec<&nexus_core::models::Role> = guild
                .roles
                .iter()
                .filter(|r| r.id != gid && roles.contains(&r.id))
                .collect();
            matched.sort_by_key(|r| std::cmp::Reverse(r.position));
            let top_pos = matched
                .iter()
                .find(|r| r.hoist)
                .map(|r| r.position)
                .unwrap_or(0);
            let top_color = matched
                .iter()
                .find(|r| r.color != 0)
                .map(|r| {
                    let c = r.color;
                    Color32::from_rgb(
                        ((c >> 16) & 0xff) as u8,
                        ((c >> 8) & 0xff) as u8,
                        (c & 0xff) as u8,
                    )
                })
                .unwrap_or(fallback);
            let badges: Vec<(String, Color32)> = matched
                .into_iter()
                .take(8)
                .map(|r| {
                    let c = if r.color != 0 {
                        Color32::from_rgb(
                            ((r.color >> 16) & 0xff) as u8,
                            ((r.color >> 8) & 0xff) as u8,
                            (r.color & 0xff) as u8,
                        )
                    } else {
                        fallback
                    };
                    (r.name.clone(), c)
                })
                .collect();
            (top_color, badges, top_pos)
        };
        let mut sort_keys: Vec<(i32, u8)> = Vec::new();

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
                        let (color, roles, hoist_pos) =
                            role_color_for(Some(guild), &gm.roles, user_color_dark(user));
                        self.participants_cache.push(discord::members::Member {
                            user_id: user.id,
                            name,
                            handle: user.handle(),
                            color,
                            avatar: user.avatar_url(96),
                            status,
                            bot: user.bot,
                            is_me: my_id == Some(user.id),
                            roles,
                        });
                        sort_keys.push((hoist_pos, u8::from(status == discord::Status::Offline)));
                    }
                    if self.participants_cache.len() >= 150 {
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
                    self.participants_cache.push(discord::members::Member {
                        user_id: message.author.id,
                        name: message.author.display_name().to_string(),
                        handle: message.author.handle(),
                        color: user_color_dark(&message.author),
                        avatar: message.author.avatar_url(96),
                        status,
                        bot: message.author.bot,
                        is_me: my_id == Some(message.author.id),
                        roles: Vec::new(),
                    });
                    sort_keys.push((0, u8::from(status == discord::Status::Offline)));
                }
                if self.participants_cache.len() >= 150 {
                    break;
                }
            }
        }
        if let Some(me) = &self.me {
            if seen.insert(me.id) {
                let st = parse_status(&self.my_status);
                self.participants_cache.push(discord::members::Member {
                    user_id: me.id,
                    name: me.display_name().to_string(),
                    handle: me.handle(),
                    color: user_color_dark(me),
                    avatar: me.avatar_url(96),
                    status: st,
                    bot: me.bot,
                    is_me: true,
                    roles: Vec::new(),
                });
                sort_keys.push((0, u8::from(st == discord::Status::Offline)));
            }
        }
        if self.participants_cache.len() > 1 {
            let mut order: Vec<usize> = (0..self.participants_cache.len()).collect();
            order.sort_by_key(|&i| {
                let (hoist_pos, is_off) = sort_keys[i];
                (is_off, std::cmp::Reverse(hoist_pos), i)
            });
            let prev = std::mem::take(&mut self.participants_cache);
            let mut opts: Vec<Option<discord::members::Member>> =
                prev.into_iter().map(Some).collect();
            self.participants_cache = order.into_iter().filter_map(|i| opts[i].take()).collect();
        }
    }

    fn ensure_channel_names(&mut self) {
        if !self.channel_names_dirty {
            return;
        }
        self.channel_names_dirty = false;
        self.channel_names_cache.clear();
        let channels = match self.selected_guild {
            Some(guild) => self.channels.get(&guild).map(Vec::as_slice).unwrap_or(&[]),
            None => self.dms.as_slice(),
        };
        for c in channels {
            self.channel_names_cache.insert(c.id, c.label());
        }
    }

    fn ensure_rail_unread(&mut self) {
        if !self.rail_unread_dirty {
            return;
        }
        self.rail_unread_dirty = false;
        self.rail_unread_cache.clear();
        self.rail_mentions_cache.clear();
        for (guild, channels) in &self.channels {
            let mut guild_mentions = 0u32;
            let mut any_unread = false;
            for channel in channels {
                if self.unread.contains(&channel.id) {
                    any_unread = true;
                }
                if let Some(&count) = self.unread_mentions.get(&channel.id) {
                    guild_mentions = guild_mentions.saturating_add(count);
                }
            }
            if any_unread {
                self.rail_unread_cache.insert(*guild, 1);
            }
            if guild_mentions > 0 {
                self.rail_mentions_cache.insert(*guild, guild_mentions);
            }
        }
    }

    fn ensure_voice_users(&mut self) {
        if !self.voice_users_dirty {
            return;
        }
        self.voice_users_dirty = false;
        self.voice_users_cache.clear();
        if let Some(gid) = self.selected_guild {
            if let Some(vs_map) = self.guild_voice_states.get(&gid) {
                for (uid, ch_id) in vs_map {
                    if let Some(u) = self.user_cache.get(uid) {
                        let st = self
                            .presences
                            .get(uid)
                            .copied()
                            .unwrap_or(discord::Status::Online);
                        self.voice_users_cache.entry(*ch_id).or_default().push((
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
                let list = self.voice_users_cache.entry(channel).or_default();
                if !list.iter().any(|(n, _, _)| n == &me_name) {
                    list.push((
                        me_name,
                        self.me.as_ref().and_then(|u| u.avatar_url(64)),
                        discord::Status::Online,
                    ));
                }
            }
        }
    }

    fn quick_switcher_matches(&self, q_lower: &str, limit: usize) -> Vec<(Option<Id>, Id, String)> {
        let mut matches: Vec<(Option<Id>, Id, String)> = Vec::with_capacity(limit);
        let mut scratch = String::with_capacity(64);
        let needs_composite = q_lower.contains('#')
            || q_lower.contains('@')
            || q_lower.contains('·')
            || q_lower.contains(' ');

        for dm in &self.dms {
            let hit = if !needs_composite {
                if let Some(name) = dm.name.as_deref() {
                    contains_case_insensitive(name, q_lower)
                } else {
                    scratch.clear();
                    push_channel_label(&mut scratch, dm);
                    contains_case_insensitive(&scratch, q_lower)
                }
            } else {
                scratch.clear();
                scratch.push_str("@ ");
                push_channel_label(&mut scratch, dm);
                contains_case_insensitive(&scratch, q_lower)
            };
            if hit {
                scratch.clear();
                scratch.push_str("@ ");
                push_channel_label(&mut scratch, dm);
                matches.push((None, dm.id, scratch.clone()));
                if matches.len() >= limit {
                    return matches;
                }
            }
        }
        for g in &self.guilds {
            if let Some(chs) = self.channels.get(&g.id) {
                let guild_hit = !needs_composite && contains_case_insensitive(&g.name, q_lower);
                for c in chs {
                    if c.kind().is_text_like() {
                        let hit = if !needs_composite {
                            guild_hit
                                || if let Some(name) = c.name.as_deref() {
                                    contains_case_insensitive(name, q_lower)
                                } else {
                                    scratch.clear();
                                    push_channel_label(&mut scratch, c);
                                    contains_case_insensitive(&scratch, q_lower)
                                }
                        } else {
                            scratch.clear();
                            scratch.push_str("# ");
                            push_channel_label(&mut scratch, c);
                            scratch.push_str(" · ");
                            scratch.push_str(&g.name);
                            contains_case_insensitive(&scratch, q_lower)
                        };
                        if hit {
                            scratch.clear();
                            scratch.push_str("# ");
                            push_channel_label(&mut scratch, c);
                            scratch.push_str(" · ");
                            scratch.push_str(&g.name);
                            matches.push((Some(g.id), c.id, scratch.clone()));
                            if matches.len() >= limit {
                                return matches;
                            }
                        }
                    }
                }
            }
        }
        matches
    }

    fn draw_quick_switcher(&mut self, ctx: &egui::Context, theme: &Theme) {
        if !self.quick_switcher_open {
            return;
        }
        if !egui::Popup::is_any_open(ctx)
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.quick_switcher_open = false;
            return;
        }
        let screen = ctx.content_rect();
        let mut close_from_backdrop = false;
        egui::Area::new(egui::Id::unique("nexus-quick-switcher-backdrop"))
            .fixed_pos(screen.min)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                let (bg, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter()
                    .rect_filled(bg, CornerRadius::ZERO, Color32::from_black_alpha(120));
                if resp.clicked() {
                    close_from_backdrop = true;
                }
            });
        if close_from_backdrop {
            self.quick_switcher_open = false;
            return;
        }

        let focus_now = std::mem::take(&mut self.quick_switcher_focus_pending);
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
                                .id(egui::Id::unique("nexus-quick-switcher-input"))
                                .return_key(None)
                                .hint_text("Введите название канала, сервера или ЛС...")
                                .desired_width(f32::INFINITY),
                        );
                        if focus_now {
                            resp.request_focus();
                        }
                        if resp.changed() {
                            self.quick_switcher_index = 0;
                        }
                        ui.add_space(8.0);

                        let q = self.quick_switcher_query.trim().to_lowercase();
                        let matches = self.quick_switcher_matches(&q, 12);

                        if !matches.is_empty() {
                            if self.quick_switcher_index >= matches.len() {
                                self.quick_switcher_index = matches.len() - 1;
                            }
                            if ui.input_mut(|i| {
                                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown)
                            }) {
                                self.quick_switcher_index =
                                    (self.quick_switcher_index + 1) % matches.len();
                            }
                            if ui.input_mut(|i| {
                                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp)
                            }) {
                                self.quick_switcher_index = if self.quick_switcher_index == 0 {
                                    matches.len() - 1
                                } else {
                                    self.quick_switcher_index - 1
                                };
                            }
                        } else {
                            self.quick_switcher_index = 0;
                        }

                        let enter_pick = !matches.is_empty()
                            && ui.input_mut(|i| {
                                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
                            });
                        let mut chosen: Option<(Option<Id>, Id)> = if enter_pick {
                            let idx = self.quick_switcher_index.min(matches.len() - 1);
                            Some((matches[idx].0, matches[idx].1))
                        } else {
                            None
                        };

                        for (idx, (guild_opt, chan_id, label)) in matches.iter().enumerate() {
                            let selected = idx == self.quick_switcher_index;
                            if ui
                                .selectable_label(selected, RichText::new(label).size(13.5))
                                .clicked()
                            {
                                chosen = Some((*guild_opt, *chan_id));
                            }
                        }

                        if let Some((guild_opt, chan_id)) = chosen {
                            if self.selected_guild != guild_opt {
                                self.selected_guild = guild_opt;
                                self.channel_names_dirty = true;
                                self.voice_users_dirty = true;
                            }
                            if let Some(gid) = guild_opt {
                                let _ = self
                                    .cmd_tx
                                    .send(UiCommand::FetchGuildMembers { guild: gid });
                            }
                            self.select_channel(chan_id);
                            self.quick_switcher_open = false;
                            self.quick_switcher_query.clear();
                            self.quick_switcher_focus_pending = false;
                            self.quick_switcher_index = 0;
                        }
                    });
            });
    }

    fn draw_pins_modal(&mut self, ctx: &egui::Context, theme: &Theme, channel_id: Id) {
        if !self.pins_open {
            self.pins_just_opened = false;
            return;
        }
        if !egui::Popup::is_any_open(ctx)
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.pins_open = false;
            self.pins_just_opened = false;
            return;
        }
        let just_opened = std::mem::take(&mut self.pins_just_opened);
        let area_resp = egui::Area::new(egui::Id::unique("nexus-pins-modal"))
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
                                                ui.horizontal(|ui| {
                                                    ui.label(
                                                        RichText::new(msg.author.display_name())
                                                            .font(discord::bold(13.0))
                                                            .color(theme.text_strong()),
                                                    );
                                                    ui.with_layout(
                                                        egui::Layout::right_to_left(
                                                            egui::Align::Center,
                                                        ),
                                                        |ui| {
                                                            if ui
                                                                .small_button("Открепить")
                                                                .clicked()
                                                            {
                                                                let _ = self.cmd_tx.send(
                                                                    UiCommand::PinMessage {
                                                                        channel: channel_id,
                                                                        message: msg.id,
                                                                        pin: false,
                                                                    },
                                                                );
                                                            }
                                                        },
                                                    );
                                                });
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
            })
            .response;

        if !just_opened && area_resp.clicked_elsewhere() {
            self.pins_open = false;
        }
    }

    fn draw_image_lightbox(&mut self, ctx: &egui::Context, theme: &Theme) {
        let Some(url) = self.preview_image.clone() else {
            return;
        };
        if !egui::Popup::is_any_open(ctx)
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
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

    fn draw_guild_menu(&mut self, ctx: &egui::Context, theme: &Theme) {
        if !self.guild_menu_open {
            self.guild_menu_just_opened = false;
            return;
        }
        let Some(guild_id) = self.selected_guild else {
            self.guild_menu_open = false;
            return;
        };
        let just_opened = std::mem::take(&mut self.guild_menu_just_opened);
        let x = if self.prefs.ui.show_rail {
            theme.metrics.rail_width + 8.0
        } else {
            8.0
        };
        let y = discord::titlebar::HEIGHT + theme.metrics.header_height + 4.0;
        let area_resp = egui::Area::new(egui::Id::unique("nexus-guild-menu"))
            .fixed_pos(egui::pos2(x, y))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::NONE
                    .fill(theme.floating())
                    .stroke(Stroke::new(1.0, theme.palette.border.0))
                    .corner_radius(theme.radius(6.0))
                    .inner_margin(egui::Margin::same(6))
                    .show(ui, |ui| {
                        ui.set_width(216.0);
                        let item = |ui: &mut Ui, label: &str, danger: bool| -> bool {
                            let (r, resp) =
                                ui.allocate_exact_size(Vec2::new(204.0, 28.0), Sense::click());
                            if resp.hovered() {
                                ui.painter().rect_filled(
                                    r,
                                    theme.radius(4.0),
                                    if danger {
                                        theme.palette.danger.alpha(0.18)
                                    } else {
                                        theme.overlay(0.08)
                                    },
                                );
                            }
                            ui.painter().text(
                                egui::pos2(r.min.x + 10.0, r.center().y),
                                Align2::LEFT_CENTER,
                                label,
                                FontId::proportional(13.0),
                                if danger {
                                    theme.palette.danger.0
                                } else {
                                    theme.text_strong()
                                },
                            );
                            resp.clicked()
                        };

                        if item(ui, "Создать приглашение", false) {
                            let target_ch = self.selected_channel.or_else(|| {
                                self.channels
                                    .get(&guild_id)
                                    .and_then(|list| list.iter().find(|c| c.kind().is_text_like()))
                                    .map(|c| c.id)
                            });
                            if let Some(ch) = target_ch {
                                let _ = self.cmd_tx.send(UiCommand::CreateInvite { channel: ch });
                            }
                            self.guild_menu_open = false;
                        }
                        if item(ui, "Создать канал", false) {
                            self.create_channel_open = true;
                            self.create_channel_name.clear();
                            self.create_channel_kind = 0;
                            self.guild_menu_open = false;
                        }
                        if item(ui, "Отметить прочитанным", false) {
                            let marks: Vec<(Id, u64)> = self
                                .channels
                                .get(&guild_id)
                                .map(|list| {
                                    list.iter()
                                        .filter_map(|c| c.last_message_id.map(|m| (c.id, m.0)))
                                        .collect()
                                })
                                .unwrap_or_default();
                            for (cid, mid) in marks {
                                self.set_read_mark(cid, mid);
                            }
                            self.recompute_unread();
                            self.guild_menu_open = false;
                        }
                        if item(ui, "Копировать ID сервера", false) {
                            ctx.copy_text(guild_id.0.to_string());
                            self.toast("ID сервера скопирован");
                            self.guild_menu_open = false;
                        }
                        ui.separator();
                        if item(ui, "Покинуть сервер", true) {
                            self.confirm_leave_guild = Some(guild_id);
                            self.guild_menu_open = false;
                        }
                    });
            })
            .response;
        if !just_opened && area_resp.clicked_elsewhere() {
            self.guild_menu_open = false;
        }
    }

    fn draw_user_popout(&mut self, ctx: &egui::Context, theme: &Theme) {
        let Some(uid) = self.profile_popout_user else {
            self.profile_popout_just_opened = false;
            return;
        };
        let just_opened = std::mem::take(&mut self.profile_popout_just_opened);
        let member_info = self
            .participants_cache
            .iter()
            .find(|m| m.user_id == uid)
            .cloned();
        let cached_user = self.user_cache.get(&uid).cloned();
        let name = member_info
            .as_ref()
            .map(|m| m.name.clone())
            .or_else(|| cached_user.as_ref().map(|u| u.display_name().to_string()))
            .unwrap_or_else(|| format!("Пользователь {}", uid.0));
        let handle = member_info
            .as_ref()
            .map(|m| m.handle.clone())
            .or_else(|| cached_user.as_ref().map(|u| u.handle()))
            .unwrap_or_default();
        let avatar_url = member_info
            .as_ref()
            .and_then(|m| m.avatar.clone())
            .or_else(|| cached_user.as_ref().and_then(|u| u.avatar_url(128)));
        let status = self
            .presences
            .get(&uid)
            .copied()
            .unwrap_or(discord::Status::Offline);
        let roles = member_info.map(|m| m.roles).unwrap_or_default();
        let is_me = self.me.as_ref().is_some_and(|u| u.id == uid);

        let area_resp = egui::Area::new(egui::Id::unique("nexus-user-popout"))
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::NONE
                    .fill(theme.floating())
                    .stroke(Stroke::new(1.0, theme.palette.border.0))
                    .corner_radius(theme.radius(10.0))
                    .inner_margin(egui::Margin::same(14))
                    .show(ui, |ui| {
                        ui.set_width(280.0);
                        ui.horizontal(|ui| {
                            let (av_r, _) =
                                ui.allocate_exact_size(Vec2::splat(52.0), Sense::hover());
                            discord::face(
                                ui,
                                av_r,
                                &name,
                                discord::name_color(&name),
                                avatar_url.as_deref(),
                            );
                            let dot = egui::pos2(av_r.max.x - 6.0, av_r.max.y - 6.0);
                            ui.painter().circle_filled(dot, 8.0, theme.floating());
                            ui.painter().circle_filled(dot, 5.5, status.color(theme));
                            ui.add_space(10.0);
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new(&name)
                                        .font(discord::bold(16.0))
                                        .color(theme.text_strong()),
                                );
                                if !handle.is_empty() {
                                    ui.label(
                                        RichText::new(format!("@{handle}"))
                                            .size(12.5)
                                            .color(theme.palette.text_muted.0),
                                    );
                                }
                                ui.label(
                                    RichText::new(status.label())
                                        .size(11.5)
                                        .color(theme.palette.text_faint.0),
                                );
                            });
                        });
                        if !roles.is_empty() {
                            ui.add_space(8.0);
                            ui.label(
                                RichText::new("РОЛИ")
                                    .font(discord::bold(11.0))
                                    .color(theme.palette.text_faint.0),
                            );
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = Vec2::splat(4.0);
                                for (rname, rcol) in &roles {
                                    egui::Frame::NONE
                                        .fill(theme.palette.bg_panel.0)
                                        .stroke(Stroke::new(1.0, *rcol))
                                        .corner_radius(theme.radius(4.0))
                                        .inner_margin(egui::Margin::symmetric(6, 2))
                                        .show(ui, |ui| {
                                            ui.label(RichText::new(rname).size(11.5).color(*rcol));
                                        });
                                }
                            });
                        }
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            if !is_me && accent_button(ui, theme, "Написать в ЛС", true).clicked()
                            {
                                let _ = self.cmd_tx.send(UiCommand::OpenDm { user: uid });
                                self.profile_popout_user = None;
                            }
                            if ui.button("Копировать ID").clicked() {
                                ctx.copy_text(uid.0.to_string());
                                self.toast("ID пользователя скопирован");
                                self.profile_popout_user = None;
                            }
                        });
                    });
            })
            .response;
        if !just_opened && area_resp.clicked_elsewhere() {
            self.profile_popout_user = None;
        }
    }

    fn draw_add_server_modal(&mut self, ctx: &egui::Context, theme: &Theme) {
        if !self.add_server_open {
            return;
        }
        let screen = ctx.content_rect();
        let mut close = false;
        egui::Area::new(egui::Id::unique("nexus-add-server-backdrop"))
            .fixed_pos(screen.min)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                let (bg, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter()
                    .rect_filled(bg, CornerRadius::ZERO, Color32::from_black_alpha(120));
                if resp.clicked() {
                    close = true;
                }
            });
        egui::Area::new(egui::Id::unique("nexus-add-server-modal"))
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::NONE
                    .fill(theme.floating())
                    .stroke(Stroke::new(1.0, theme.palette.border.0))
                    .corner_radius(theme.radius(theme.metrics.radius_modal))
                    .inner_margin(egui::Margin::same(16))
                    .show(ui, |ui| {
                        ui.set_width(380.0);
                        ui.label(
                            RichText::new("Добавить сервер")
                                .font(discord::bold(16.0))
                                .color(theme.text_strong()),
                        );
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            if ui
                                .selectable_label(self.add_server_tab == 0, "Войти по приглашению")
                                .clicked()
                            {
                                self.add_server_tab = 0;
                            }
                            if ui
                                .selectable_label(self.add_server_tab == 1, "Создать сервер")
                                .clicked()
                            {
                                self.add_server_tab = 1;
                            }
                        });
                        ui.add_space(10.0);
                        let hint = if self.add_server_tab == 0 {
                            "https://discord.gg/код или код"
                        } else {
                            "Название сервера"
                        };
                        ui.add(
                            egui::TextEdit::singleline(&mut self.add_server_input)
                                .id(egui::Id::unique("nexus-add-server-input"))
                                .hint_text(hint)
                                .desired_width(f32::INFINITY),
                        );
                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            let valid = !self.add_server_input.trim().is_empty();
                            let ok_label = if self.add_server_tab == 0 {
                                "Присоединиться"
                            } else {
                                "Создать"
                            };
                            if accent_button(ui, theme, ok_label, valid).clicked() {
                                let val = self.add_server_input.trim().to_string();
                                if self.add_server_tab == 0 {
                                    let _ = self.cmd_tx.send(UiCommand::AcceptInvite { code: val });
                                } else {
                                    let _ = self.cmd_tx.send(UiCommand::CreateGuild { name: val });
                                }
                                self.add_server_input.clear();
                                close = true;
                            }
                            if ui.button("Отмена").clicked() {
                                close = true;
                            }
                        });
                    });
            });
        if close {
            self.add_server_open = false;
        }
    }

    fn draw_create_channel_modal(&mut self, ctx: &egui::Context, theme: &Theme) {
        if !self.create_channel_open {
            return;
        }
        let Some(guild) = self.selected_guild else {
            self.create_channel_open = false;
            return;
        };
        let screen = ctx.content_rect();
        let mut close = false;
        egui::Area::new(egui::Id::unique("nexus-create-channel-backdrop"))
            .fixed_pos(screen.min)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                let (bg, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter()
                    .rect_filled(bg, CornerRadius::ZERO, Color32::from_black_alpha(120));
                if resp.clicked() {
                    close = true;
                }
            });
        egui::Area::new(egui::Id::unique("nexus-create-channel-modal"))
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::NONE
                    .fill(theme.floating())
                    .stroke(Stroke::new(1.0, theme.palette.border.0))
                    .corner_radius(theme.radius(theme.metrics.radius_modal))
                    .inner_margin(egui::Margin::same(16))
                    .show(ui, |ui| {
                        ui.set_width(360.0);
                        ui.label(
                            RichText::new("Создать канал")
                                .font(discord::bold(16.0))
                                .color(theme.text_strong()),
                        );
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            for (code, label) in
                                [(0u8, "Текстовый"), (2u8, "Голосовой"), (4u8, "Категория")]
                            {
                                if ui
                                    .selectable_label(self.create_channel_kind == code, label)
                                    .clicked()
                                {
                                    self.create_channel_kind = code;
                                }
                            }
                        });
                        ui.add_space(8.0);
                        ui.add(
                            egui::TextEdit::singleline(&mut self.create_channel_name)
                                .id(egui::Id::unique("nexus-create-channel-input"))
                                .hint_text("новый-канал")
                                .desired_width(f32::INFINITY),
                        );
                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            let valid = !self.create_channel_name.trim().is_empty();
                            if accent_button(ui, theme, "Создать", valid).clicked() {
                                let _ = self.cmd_tx.send(UiCommand::CreateChannel {
                                    guild,
                                    name: self.create_channel_name.trim().to_string(),
                                    kind: self.create_channel_kind,
                                    parent_id: None,
                                });
                                self.create_channel_name.clear();
                                close = true;
                            }
                            if ui.button("Отмена").clicked() {
                                close = true;
                            }
                        });
                    });
            });
        if close {
            self.create_channel_open = false;
        }
    }

    fn draw_new_dm_modal(&mut self, ctx: &egui::Context, theme: &Theme) {
        if !self.new_dm_open {
            return;
        }
        let screen = ctx.content_rect();
        let mut close = false;
        egui::Area::new(egui::Id::unique("nexus-new-dm-backdrop"))
            .fixed_pos(screen.min)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                let (bg, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter()
                    .rect_filled(bg, CornerRadius::ZERO, Color32::from_black_alpha(120));
                if resp.clicked() {
                    close = true;
                }
            });
        let q = self.new_dm_query.trim().to_lowercase();
        let my_id = self.me.as_ref().map(|u| u.id);
        let candidates: Vec<(Id, String)> = self
            .user_cache
            .values()
            .filter(|u| Some(u.id) != my_id)
            .filter(|u| {
                q.is_empty()
                    || u.username.to_lowercase().contains(&q)
                    || u.display_name().to_lowercase().contains(&q)
                    || u.id.0.to_string().contains(&q)
            })
            .take(10)
            .map(|u| (u.id, format!("{} (@{})", u.display_name(), u.handle())))
            .collect();
        let parsed_id = self.new_dm_query.trim().parse::<u64>().ok().map(Id);

        egui::Area::new(egui::Id::unique("nexus-new-dm-modal"))
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::NONE
                    .fill(theme.floating())
                    .stroke(Stroke::new(1.0, theme.palette.border.0))
                    .corner_radius(theme.radius(theme.metrics.radius_modal))
                    .inner_margin(egui::Margin::same(16))
                    .show(ui, |ui| {
                        ui.set_width(380.0);
                        ui.label(
                            RichText::new("Новое личное сообщение")
                                .font(discord::bold(16.0))
                                .color(theme.text_strong()),
                        );
                        ui.add_space(8.0);
                        ui.add(
                            egui::TextEdit::singleline(&mut self.new_dm_query)
                                .id(egui::Id::unique("nexus-new-dm-input"))
                                .hint_text("Имя пользователя или числовой ID")
                                .desired_width(f32::INFINITY),
                        );
                        ui.add_space(8.0);
                        for (uid, label) in &candidates {
                            if ui.selectable_label(false, label).clicked() {
                                let _ = self.cmd_tx.send(UiCommand::OpenDm { user: *uid });
                                close = true;
                            }
                        }
                        if let Some(uid) = parsed_id {
                            ui.add_space(6.0);
                            if accent_button(ui, theme, &format!("Открыть ЛС с ID {}", uid.0), true)
                                .clicked()
                            {
                                let _ = self.cmd_tx.send(UiCommand::OpenDm { user: uid });
                                close = true;
                            }
                        }
                        ui.add_space(8.0);
                        if ui.button("Отмена").clicked() {
                            close = true;
                        }
                    });
            });
        if close {
            self.new_dm_open = false;
        }
    }

    fn draw_create_thread_modal(&mut self, ctx: &egui::Context, theme: &Theme) {
        let Some(msg) = self.create_thread_for.clone() else {
            return;
        };
        let screen = ctx.content_rect();
        let mut close = false;
        egui::Area::new(egui::Id::unique("nexus-create-thread-backdrop"))
            .fixed_pos(screen.min)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                let (bg, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter()
                    .rect_filled(bg, CornerRadius::ZERO, Color32::from_black_alpha(120));
                if resp.clicked() {
                    close = true;
                }
            });
        egui::Area::new(egui::Id::unique("nexus-create-thread-modal"))
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::NONE
                    .fill(theme.floating())
                    .stroke(Stroke::new(1.0, theme.palette.border.0))
                    .corner_radius(theme.radius(theme.metrics.radius_modal))
                    .inner_margin(egui::Margin::same(16))
                    .show(ui, |ui| {
                        ui.set_width(360.0);
                        ui.label(
                            RichText::new("Создать ветку")
                                .font(discord::bold(16.0))
                                .color(theme.text_strong()),
                        );
                        ui.add_space(6.0);
                        ui.add(
                            egui::TextEdit::singleline(&mut self.create_thread_name)
                                .id(egui::Id::unique("nexus-create-thread-input"))
                                .hint_text("Название ветки")
                                .desired_width(f32::INFINITY),
                        );
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            let valid = !self.create_thread_name.trim().is_empty();
                            if accent_button(ui, theme, "Создать", valid).clicked() {
                                let _ = self.cmd_tx.send(UiCommand::CreateThread {
                                    channel: msg.channel_id,
                                    message: msg.id,
                                    name: self.create_thread_name.trim().to_string(),
                                });
                                self.create_thread_name.clear();
                                close = true;
                            }
                            if ui.button("Отмена").clicked() {
                                close = true;
                            }
                        });
                    });
            });
        if close {
            self.create_thread_for = None;
        }
    }

    fn draw_confirm_leave_guild(&mut self, ctx: &egui::Context, theme: &Theme) {
        let Some(guild_id) = self.confirm_leave_guild else {
            return;
        };
        let guild_name = self
            .guilds
            .iter()
            .find(|g| g.id == guild_id)
            .map(|g| g.name.clone())
            .unwrap_or_else(|| "сервер".into());
        let mut close = false;
        egui::Area::new(egui::Id::unique("nexus-confirm-leave-modal"))
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::NONE
                    .fill(theme.floating())
                    .stroke(Stroke::new(1.0, theme.palette.border.0))
                    .corner_radius(theme.radius(theme.metrics.radius_modal))
                    .inner_margin(egui::Margin::same(16))
                    .show(ui, |ui| {
                        ui.set_width(340.0);
                        ui.label(
                            RichText::new(format!("Покинуть «{guild_name}»?"))
                                .font(discord::bold(15.0)),
                        );
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("Покинуть").color(Color32::WHITE),
                                    )
                                    .fill(theme.palette.danger.0),
                                )
                                .clicked()
                            {
                                let _ = self.cmd_tx.send(UiCommand::LeaveGuild { guild: guild_id });
                                close = true;
                            }
                            if ui.button("Отмена").clicked() {
                                close = true;
                            }
                        });
                    });
            });
        if close {
            self.confirm_leave_guild = None;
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
        let overlay_blocks_input = self.overlay_modal_open();

        if !overlay_blocks_input {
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
            // Clipboard image paste (Ctrl+V) when composer is active or no modal blocks input.
            let paste_img = ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::V));
            if paste_img {
                if let Some(file) = read_clipboard_image() {
                    self.pending_files.push(file);
                    self.toast("Изображение вставлено из буфера обмена");
                }
            }
        }

        if self.selected_guild.is_some() && self.selected_channel.is_none() {
            if let Some(first) = self
                .current_channels()
                .iter()
                .find(|c| c.kind().is_text_like())
                .map(|c| c.id)
            {
                self.select_channel(first);
            }
        }

        self.ensure_participants(theme.dark);
        self.ensure_channel_names();
        self.ensure_rail_unread();
        self.ensure_voice_users();

        // ---- server rail ----
        if ui_prefs.show_rail {
            egui::Panel::left("nexus-rail")
                .frame(egui::Frame::NONE)
                .exact_size(m.rail_width)
                .resizable(false)
                .show(ui, |ui| {
                    let action = discord::rail::rail(
                        ui,
                        &theme,
                        &self.guilds,
                        self.selected_guild,
                        &self.rail_unread_cache,
                        &self.rail_mentions_cache,
                        ui_prefs.rail_glow,
                    );
                    if let Some(target) = action.select {
                        self.close_transient_popups();
                        self.participants_dirty = true;
                        self.channel_names_dirty = true;
                        self.voice_users_dirty = true;
                        match target {
                            None => {
                                self.selected_guild = None;
                                self.selected_channel = None;
                                let _ = self.cmd_tx.send(UiCommand::FetchDms);
                                let _ = self.cmd_tx.send(UiCommand::FetchRelationships);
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
                        self.add_server_open = true;
                        self.add_server_input.clear();
                        self.close_transient_popups();
                    }
                    if action.explore {
                        self.quick_switcher_open = true;
                        self.quick_switcher_query.clear();
                        self.quick_switcher_focus_pending = true;
                        self.quick_switcher_index = 0;
                        self.close_transient_popups();
                    }
                });
        }

        // Refresh caches if rail switched guilds/channels.
        self.ensure_participants(theme.dark);
        self.ensure_channel_names();
        self.ensure_voice_users();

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
                let action = {
                    let guild = self
                        .selected_guild
                        .and_then(|id| self.guilds.iter().find(|g| g.id == id));
                    let channels = match self.selected_guild {
                        Some(gid) => self.channels.get(&gid).map(Vec::as_slice).unwrap_or(&[]),
                        None => self.dms.as_slice(),
                    };
                    discord::sidebar::sidebar(
                        &mut top_ui,
                        &theme,
                        guild,
                        channels,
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
                        &self.voice_users_cache,
                    )
                };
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
                        self.voice_pending = Some((Some(guild_id), id));
                        self.toast("Подключаюсь к голосовому каналу…");
                        let _ = self.cmd_tx.send(UiCommand::JoinVoice {
                            guild: Some(guild_id),
                            channel: id,
                        });
                    }
                }
                if action.friends {
                    self.selected_channel = None;
                    self.participants_dirty = true;
                    self.filtered_cache_key = None;
                    self.close_transient_popups();
                    let _ = self.cmd_tx.send(UiCommand::FetchRelationships);
                }
                if action.create_channel {
                    if self.selected_guild.is_some() {
                        self.create_channel_open = true;
                        self.create_channel_name.clear();
                        self.create_channel_kind = 0;
                        self.close_transient_popups();
                    } else {
                        self.new_dm_open = true;
                        self.new_dm_query.clear();
                        self.close_transient_popups();
                    }
                }
                if action.new_dm {
                    self.new_dm_open = true;
                    self.new_dm_query.clear();
                    self.close_transient_popups();
                }
                if action.open_guild_menu && self.selected_guild.is_some() {
                    self.guild_menu_open = !self.guild_menu_open;
                    self.guild_menu_just_opened = self.guild_menu_open;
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
                        let snap = self.audio.snapshot();
                        let guild_name = if self.voice.guild_name.is_empty() {
                            None
                        } else {
                            Some(self.voice.guild_name.as_str())
                        };
                        let action = discord::userpanel::voice_block(
                            &mut bottom_ui,
                            &theme,
                            &self.voice.channel_name,
                            guild_name,
                            snap.voice_ping_ms,
                            snap.dave_active,
                            snap.dave_protocol_version,
                            snap.dave_privacy_code.as_deref(),
                        );
                        if action.leave_voice {
                            let _ = self.cmd_tx.send(UiCommand::LeaveVoice {
                                guild: self.voice.guild,
                            });
                            self.voice.connected = false;
                            self.voice.guild = None;
                            self.voice.channel = None;
                            self.voice_users_dirty = true;
                            self.audio.disconnect_voice();
                        }
                    }
                    if ui_prefs.show_user_panel {
                        let was_status_open = self.status_menu_open;
                        let action = discord::userpanel::user_panel(
                            &mut bottom_ui,
                            &theme,
                            self.me.as_ref(),
                            self.muted,
                            self.deafened,
                            &self.my_status,
                            &mut self.status_menu_open,
                        );
                        if !was_status_open && self.status_menu_open {
                            self.emoji_picker_open = false;
                            self.reaction_picker_for = None;
                            self.message_context_menu = None;
                            self.pins_open = false;
                            self.guild_menu_open = false;
                            self.profile_popout_user = None;
                        }
                        if action.open_settings {
                            self.settings.open = true;
                            self.close_transient_popups();
                            self.quick_switcher_open = false;
                            self.preview_image = None;
                        }
                        if action.toggle_mute {
                            self.muted = !self.muted;
                            self.audio.set_muted(self.muted);
                            if self.voice.connected {
                                let _ = self.cmd_tx.send(UiCommand::SetSelfMute {
                                    guild: self.voice.guild,
                                    mute: self.muted,
                                    deaf: self.deafened,
                                });
                            }
                        }
                        if action.toggle_deafen {
                            self.deafened = !self.deafened;
                            self.audio.set_deafened(self.deafened);
                            if self.voice.connected {
                                let _ = self.cmd_tx.send(UiCommand::SetSelfMute {
                                    guild: self.voice.guild,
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
                            self.participants_dirty = true;
                            self.voice_users_dirty = true;
                            let _ = self.cmd_tx.send(UiCommand::SetStatus {
                                status,
                                activity: None,
                            });
                        }
                    }
                }
            });

        self.ensure_participants(theme.dark);
        self.ensure_channel_names();

        // ---- members ----
        if self.show_members && self.selected_channel.is_some() {
            egui::Panel::right("nexus-members")
                .frame(egui::Frame::NONE)
                .exact_size(m.member_width)
                .resizable(false)
                .show(ui, |ui| {
                    if self.participants_cache.is_empty() {
                        discord::members::empty_members(ui, &theme);
                    } else if let Some(uid) = discord::members::members(
                        ui,
                        &theme,
                        &self.participants_cache,
                        ui_prefs.show_member_groups,
                    ) {
                        self.profile_popout_user = Some(uid);
                        self.profile_popout_just_opened = true;
                    }
                });
        }

        // ---- chat or Friends view ----
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                ui.painter().rect_filled(
                    ui.available_rect_before_wrap(),
                    egui::CornerRadius::ZERO,
                    theme.palette.bg_chat.0,
                );
                let Some(channel) = self.current_channel().cloned() else {
                    if self.selected_guild.is_none() {
                        let f_act = discord::friends::friends_view(
                            ui,
                            &theme,
                            &self.relationships,
                            &self.presences,
                            &mut self.friends_tab,
                            &mut self.friends_filter,
                            &mut self.friends_add_username,
                        );
                        if let Some(uid) = f_act.open_dm {
                            let _ = self.cmd_tx.send(UiCommand::OpenDm { user: uid });
                        }
                        if let Some(uid) = f_act.accept_friend {
                            let _ = self.cmd_tx.send(UiCommand::AcceptFriend { user: uid });
                        }
                        if let Some(uid) = f_act.remove_friend {
                            let _ = self.cmd_tx.send(UiCommand::RemoveFriend { user: uid });
                        }
                        if let Some(username) = f_act.send_request {
                            let _ = self.cmd_tx.send(UiCommand::SendFriendRequest { username });
                        }
                        return;
                    }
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

                let member_count = self.participants_cache.len() as u32;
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
                    let focus_now =
                        !overlay_blocks_input && std::mem::take(&mut self.focus_search_now);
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
                            self.pins_just_opened = true;
                            self.status_menu_open = false;
                            self.emoji_picker_open = false;
                            self.reaction_picker_for = None;
                            self.message_context_menu = None;
                            let _ = self.cmd_tx.send(UiCommand::FetchPins {
                                channel: channel_id,
                            });
                        }
                    }
                    if header.clear_search {
                        self.search_query.clear();
                        self.server_search_results = None;
                    }
                    if header.call_dm {
                        self.voice_pending = Some((None, channel_id));
                        self.toast("Начинаю голосовой звонок…");
                        let _ = self.cmd_tx.send(UiCommand::JoinVoice {
                            guild: None,
                            channel: channel_id,
                        });
                    }
                    if header.submit_search {
                        let q = self.search_query.trim().to_string();
                        if !q.is_empty() {
                            let _ = self.cmd_tx.send(UiCommand::SearchMessages {
                                guild: channel.guild_id,
                                channel: channel_id,
                                query: q,
                            });
                        }
                    }
                }

                let can_send = self.current_can_send(&channel);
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
                                overlay_blocks_input,
                                can_send,
                            );
                            if action.toggle_emoji_picker && self.emoji_picker_open {
                                self.status_menu_open = false;
                                self.reaction_picker_for = None;
                                self.message_context_menu = None;
                                self.pins_open = false;
                            }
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

                let q_trimmed = self.search_query.trim();
                let is_filtered = !q_trimmed.is_empty();
                if is_filtered {
                    let needs_refilter = match &self.filtered_cache_key {
                        Some((cid, cached_len, cached_q)) => {
                            *cid != channel_id || *cached_len != len || cached_q != q_trimmed
                        }
                        None => true,
                    };
                    if needs_refilter {
                        let q_lower = q_trimmed.to_lowercase();
                        self.filtered_indices.clear();
                        if let Some(all) = self.messages.get(&channel_id) {
                            for (idx, msg) in all.iter().enumerate() {
                                if contains_case_insensitive(&msg.content, &q_lower)
                                    || contains_case_insensitive(
                                        msg.author.display_name(),
                                        &q_lower,
                                    )
                                {
                                    self.filtered_indices.push(idx);
                                }
                            }
                        }
                        self.filtered_cache_key = Some((channel_id, len, q_trimmed.to_string()));
                    }
                } else {
                    self.filtered_cache_key = None;
                }

                let msg_action = {
                    let mut body_ui = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(body_rect)
                            .layout(egui::Layout::top_down(egui::Align::Min)),
                    );
                    body_ui.set_clip_rect(body_rect);
                    let empty_msgs: &[Message] = &[];
                    let server_hits = if is_filtered {
                        self.server_search_results
                            .as_ref()
                            .filter(|(cid, q, _)| *cid == channel_id && q.trim() == q_trimmed)
                            .map(|(_, _, list)| list.as_slice())
                    } else {
                        None
                    };
                    let all_msgs: &[Message] = server_hits.unwrap_or_else(|| {
                        self.messages
                            .get(&channel_id)
                            .map(Vec::as_slice)
                            .unwrap_or(empty_msgs)
                    });
                    let empty_typing: &[(String, Instant)] = &[];
                    let typing: &[(String, Instant)] = self
                        .typing
                        .get(&channel_id)
                        .map(Vec::as_slice)
                        .unwrap_or(empty_typing);

                    if is_filtered {
                        let count = if server_hits.is_some() {
                            all_msgs.len()
                        } else {
                            self.filtered_indices.len()
                        };
                        let label = if server_hits.is_some() {
                            format!("Результаты поиска Discord: {count}")
                        } else {
                            format!("Найдено сообщений (локально): {count} · Enter для поиска на сервере")
                        };
                        body_ui.horizontal(|ui| {
                            ui.add_space(m.padding_chat);
                            ui.label(
                                RichText::new(label)
                                    .size(12.0)
                                    .color(theme.palette.accent.0),
                            );
                        });
                    }
                    discord::chat::messages(
                        &mut body_ui,
                        &theme,
                        self.me.as_ref(),
                        all_msgs,
                        if is_filtered && server_hits.is_none() {
                            Some(self.filtered_indices.as_slice())
                        } else {
                            None
                        },
                        &self.channel_names_cache,
                        typing,
                        &mut self.reaction_picker_for,
                        &mut self.message_context_menu,
                        overlay_blocks_input,
                        grow,
                        ui_prefs.show_avatars,
                        ui_prefs.show_timestamps,
                        ui_prefs.show_hover_toolbar,
                        ui_prefs.show_reactions,
                        ui_prefs.highlight_mentions,
                        ui_prefs.clock_24h,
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
                if let Some((msg_id, pin)) = msg_action.toggle_pin {
                    let _ = self.cmd_tx.send(UiCommand::PinMessage {
                        channel: channel_id,
                        message: msg_id,
                        pin,
                    });
                }
                if let Some(msg) = msg_action.create_thread {
                    self.create_thread_name.clear();
                    self.create_thread_for = Some(msg);
                    self.close_transient_popups();
                }
                if let Some(uid) = msg_action.open_user_profile {
                    self.profile_popout_user = Some(uid);
                    self.profile_popout_just_opened = true;
                }
                if let Some(url) = msg_action.preview_image {
                    self.preview_image = Some(url);
                    self.close_transient_popups();
                    self.quick_switcher_open = false;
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

        self.draw_guild_menu(ui.ctx(), &theme);
        self.draw_user_popout(ui.ctx(), &theme);
        self.draw_add_server_modal(ui.ctx(), &theme);
        self.draw_create_channel_modal(ui.ctx(), &theme);
        self.draw_new_dm_modal(ui.ctx(), &theme);
        self.draw_create_thread_modal(ui.ctx(), &theme);
        self.draw_confirm_leave_guild(ui.ctx(), &theme);
        self.draw_quick_switcher(ui.ctx(), &theme);
        self.draw_image_lightbox(ui.ctx(), &theme);

        if toggle_members {
            self.show_members = !self.show_members;
            self.prefs.show_members = self.show_members;
        }
    }
}

impl NexusApp {
    fn perform_logout(&mut self) {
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
        self.relationships.clear();
        self.friends_filter.clear();
        self.friends_add_username.clear();
        self.typing.clear();
        self.unread.clear();
        self.unread_mentions.clear();
        self.last_ack_sent.clear();
        self.fetched_history.clear();
        self.participants_cache.clear();
        self.participants_dirty = true;
        self.channel_names_cache.clear();
        self.channel_names_dirty = true;
        self.rail_unread_cache.clear();
        self.rail_mentions_cache.clear();
        self.rail_unread_dirty = true;
        self.voice_users_cache.clear();
        self.voice_users_dirty = true;
        self.filtered_indices.clear();
        self.filtered_cache_key = None;
        self.server_search_results = None;
        self.pins_cache.clear();
        self.close_transient_popups();
        self.add_server_open = false;
        self.create_channel_open = false;
        self.new_dm_open = false;
        self.create_thread_for = None;
        self.confirm_leave_guild = None;
        self.rate_limit_hits = 0;
        self.settings.open = false;
        self.settings.profile_name_synced = false;
        self.settings.profile_name_draft.clear();
        self.settings.devices_loaded = false;
        self.settings.devices_gen = 0;
        self.settings.devices_refresh_requested = false;
        self.settings.cached_inputs.clear();
        self.settings.cached_outputs.clear();
        self.pending_files.clear();
        self.editing_message = None;
        self.reply_to = None;
        self.preview_image = None;
        self.quick_switcher_open = false;
        self.quick_switcher_query.clear();
        self.quick_switcher_focus_pending = false;
        self.quick_switcher_index = 0;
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

    fn render(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.poll_events(&ctx);
        self.tick_background(&ctx);

        let screen_size = ctx.content_rect().size();
        if screen_size.x >= 860.0
            && screen_size.y >= 560.0
            && ((screen_size.x - self.last_window_size[0]).abs() > 1.0
                || (screen_size.y - self.last_window_size[1]).abs() > 1.0)
        {
            self.last_window_size = [screen_size.x, screen_size.y];
            self.window_resized_at = Some(Instant::now());
        }
        if let Some(at) = self.window_resized_at {
            if at.elapsed() > Duration::from_millis(500) {
                self.prefs.window = self.last_window_size;
                self.window_resized_at = None;
                self.prefs.save();
            }
        }

        {
            let theme = self.themes.active_theme();
            let chrome = egui::Panel::top("nexus-titlebar")
                .frame(egui::Frame::NONE)
                .exact_size(discord::titlebar::HEIGHT)
                .show(ui, |ui| discord::titlebar::titlebar(ui, theme))
                .inner;
            if chrome.close {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            discord::titlebar::edge_resize(&ctx);
        }

        let target_ppp = self.base_ppp * self.prefs.ui.scale.clamp(0.7, 1.5);
        if (ctx.pixels_per_point() - target_ppp).abs() > 0.01
            && !ctx.input(|i| i.pointer.any_down())
        {
            ctx.set_pixels_per_point(target_ppp);
        }

        if self.me.is_some() {
            let (open_settings_key, mute_key, deafen_key, search_key, quick_key) =
                ctx.input_mut(|i| {
                    let open_settings = i.consume_key(egui::Modifiers::COMMAND, egui::Key::Comma);
                    let mute = i.consume_key(
                        egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                        egui::Key::M,
                    );
                    let deafen = i.consume_key(
                        egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                        egui::Key::D,
                    );
                    let search = if !self.settings.open
                        && self.preview_image.is_none()
                        && !self.quick_switcher_open
                    {
                        i.consume_key(egui::Modifiers::COMMAND, egui::Key::F)
                    } else {
                        false
                    };
                    let quick = if !self.settings.open && self.preview_image.is_none() {
                        i.consume_key(egui::Modifiers::COMMAND, egui::Key::K)
                    } else {
                        false
                    };
                    (open_settings, mute, deafen, search, quick)
                });
            if open_settings_key {
                self.settings.open = !self.settings.open;
                if self.settings.open {
                    self.close_transient_popups();
                    self.quick_switcher_open = false;
                    self.preview_image = None;
                }
            }
            if mute_key {
                self.muted = !self.muted;
                self.audio.set_muted(self.muted);
                if self.voice.connected {
                    let _ = self.cmd_tx.send(UiCommand::SetSelfMute {
                        guild: self.voice.guild,
                        mute: self.muted,
                        deaf: self.deafened,
                    });
                }
            }
            if deafen_key {
                self.deafened = !self.deafened;
                self.audio.set_deafened(self.deafened);
                if self.voice.connected {
                    let _ = self.cmd_tx.send(UiCommand::SetSelfMute {
                        guild: self.voice.guild,
                        mute: self.muted,
                        deaf: self.deafened,
                    });
                }
            }
            if search_key {
                self.focus_search_now = true;
            }
            if quick_key {
                self.quick_switcher_open = !self.quick_switcher_open;
                if self.quick_switcher_open {
                    self.quick_switcher_query.clear();
                    self.quick_switcher_focus_pending = true;
                    self.quick_switcher_index = 0;
                    self.focus_search_now = false;
                    self.close_transient_popups();
                }
            }
        }

        // Strict top-most Escape priority (never steals Esc from open egui popups).
        if !egui::Popup::is_any_open(&ctx) {
            let consume_esc =
                || ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
            if self.preview_image.is_some() {
                if consume_esc() {
                    self.preview_image = None;
                }
            } else if self.settings.open {
                if consume_esc() {
                    self.settings.open = false;
                }
            } else if self.confirm_leave_guild.is_some() {
                if consume_esc() {
                    self.confirm_leave_guild = None;
                }
            } else if self.create_thread_for.is_some() {
                if consume_esc() {
                    self.create_thread_for = None;
                }
            } else if self.new_dm_open {
                if consume_esc() {
                    self.new_dm_open = false;
                }
            } else if self.create_channel_open {
                if consume_esc() {
                    self.create_channel_open = false;
                }
            } else if self.add_server_open {
                if consume_esc() {
                    self.add_server_open = false;
                }
            } else if self.quick_switcher_open {
                if consume_esc() {
                    self.quick_switcher_open = false;
                }
            } else if self.profile_popout_user.is_some() {
                if consume_esc() {
                    self.profile_popout_user = None;
                }
            } else if self.guild_menu_open {
                if consume_esc() {
                    self.guild_menu_open = false;
                }
            } else if self.pins_open {
                if consume_esc() {
                    self.pins_open = false;
                }
            } else if self.message_context_menu.is_some() {
                if consume_esc() {
                    self.message_context_menu = None;
                }
            } else if self.reaction_picker_for.is_some() {
                if consume_esc() {
                    self.reaction_picker_for = None;
                }
            } else if self.emoji_picker_open {
                if consume_esc() {
                    self.emoji_picker_open = false;
                }
            } else if self.status_menu_open && consume_esc() {
                self.status_menu_open = false;
            }
        }

        if !self.settings.open {
            self.draw(ui);
        } else {
            self.time += ctx.input(|i| i.stable_dt) as f64;
        }

        let mut logout = false;
        let mut theme_changed = false;
        let mut edit_profile = None;
        if self.settings.open {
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
                edit_profile: &mut edit_profile,
                rate_limit_hits: self.rate_limit_hits,
            };
            theme_changed |= discord::settings::window(&ctx, &mut self.settings, &mut args);
        }
        if let Some(global_name) = edit_profile {
            let _ = self.cmd_tx.send(UiCommand::EditProfile { global_name });
        }
        if theme_changed {
            self.themes.active_theme().apply(&ctx);
            self.prefs.theme = self.themes.active_theme().name.clone();
            self.participants_dirty = true;
        }
        if logout {
            self.perform_logout();
        }

        if let Some((message, _)) = &self.toast {
            egui::Area::new(egui::Id::unique("nexus-toast"))
                .anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -70.0))
                .show(&ctx, |ui| {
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

        let monitor = self.settings.open
            && matches!(
                self.settings.tab,
                discord::settings::Tab::Voice | discord::settings::Tab::ClientAudio
            );
        let busy = self.voice.connected
            || self.audio.in_voice()
            || !self.typing.is_empty()
            || monitor
            || (self.settings.open && self.settings.devices_refresh_requested);
        let active = ctx.input(|i| {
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
        let mut delay = if busy || self.last_input.elapsed() < Duration::from_millis(400) {
            Duration::from_millis(33)
        } else {
            Duration::from_millis(250)
        };
        if let Some((_, at)) = &self.toast {
            let rem = Duration::from_secs(4).saturating_sub(at.elapsed());
            delay = delay.min(rem.max(Duration::from_millis(16)));
        }
        if self.settings.open {
            if let Some((_, at)) = &self.settings.flash {
                let flash_ttl = Duration::from_millis(2500);
                let elapsed = at.elapsed();
                if elapsed < flash_ttl {
                    let rem = flash_ttl - elapsed;
                    delay = delay.min(rem.max(Duration::from_millis(16)));
                }
            }
        }
        if let Some(at) = self.window_resized_at {
            let rem = Duration::from_millis(500).saturating_sub(at.elapsed());
            delay = delay.min(rem.max(Duration::from_millis(16)));
        }
        ctx.request_repaint_after(delay);

        if self.last_save.elapsed() > Duration::from_secs(30) {
            self.last_save = Instant::now();
            self.prefs.save();
        }
    }
}

impl eframe::App for NexusApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.render(ui);
    }

    fn save(&mut self, _storage: &mut dyn eframe::Storage) {
        self.prefs.save();
    }

    fn on_exit(&mut self) {
        self.prefs.save();
    }
}

fn push_channel_label(out: &mut String, channel: &Channel) {
    if let Some(n) = channel.name.as_deref() {
        out.push_str(n);
        return;
    }
    if channel.recipients.is_empty() {
        out.push_str("direct message");
        return;
    }
    for (i, u) in channel.recipients.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        out.push_str(u.display_name());
    }
}

fn contains_case_insensitive(haystack: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    if needle_lower.is_ascii() {
        let nb = needle_lower.as_bytes();
        let hb = haystack.as_bytes();
        if hb.len() < nb.len() {
            return false;
        }
        let first_lo = nb[0];
        let first_hi = first_lo.to_ascii_uppercase();
        let end = hb.len() - nb.len();
        let mut i = 0;
        while i <= end {
            let b = hb[i];
            if (b == first_lo || b == first_hi) && hb[i..i + nb.len()].eq_ignore_ascii_case(nb) {
                return true;
            }
            i += 1;
        }
        return false;
    }
    for (start, _) in haystack.char_indices() {
        let mut h_chars = haystack[start..].chars().flat_map(|c| c.to_lowercase());
        let mut matched = true;
        for nc in needle_lower.chars() {
            if h_chars.next() != Some(nc) {
                matched = false;
                break;
            }
        }
        if matched {
            return true;
        }
    }
    false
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

#[cfg(target_os = "windows")]
fn read_clipboard_image() -> Option<UploadFile> {
    use std::ffi::c_void;
    const CF_DIB: u32 = 8;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn IsClipboardFormatAvailable(format: u32) -> i32;
        fn OpenClipboard(hwnd: *mut c_void) -> i32;
        fn CloseClipboard() -> i32;
        fn GetClipboardData(format: u32) -> *mut c_void;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalLock(hmem: *mut c_void) -> *mut u8;
        fn GlobalUnlock(hmem: *mut c_void) -> i32;
        fn GlobalSize(hmem: *mut c_void) -> usize;
    }

    if unsafe { IsClipboardFormatAvailable(CF_DIB) } == 0 {
        return None;
    }
    if unsafe { OpenClipboard(std::ptr::null_mut()) } == 0 {
        return None;
    }
    let dib = unsafe {
        let handle = GetClipboardData(CF_DIB);
        if handle.is_null() {
            CloseClipboard();
            return None;
        }
        let size = GlobalSize(handle);
        let ptr = GlobalLock(handle);
        let data = if !ptr.is_null() && size >= 40 {
            Some(std::slice::from_raw_parts(ptr, size).to_vec())
        } else {
            None
        };
        if !ptr.is_null() {
            GlobalUnlock(handle);
        }
        CloseClipboard();
        data?
    };
    // Prepend 14-byte BITMAPFILEHEADER so `image` decodes the DIB as BMP cleanly.
    let header_size = u32::from_le_bytes([dib[0], dib[1], dib[2], dib[3]]) as usize;
    let total_size = 14u32.saturating_add(dib.len() as u32);
    let data_offset = 14u32.saturating_add(header_size as u32);
    let mut bmp = Vec::with_capacity(14 + dib.len());
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&total_size.to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    bmp.extend_from_slice(&data_offset.to_le_bytes());
    bmp.extend_from_slice(&dib);

    let img = image::load_from_memory_with_format(&bmp, image::ImageFormat::Bmp).ok()?;
    let mut png = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .ok()?;
    Some(UploadFile {
        filename: "clipboard.png".into(),
        bytes: png,
        content_type: "image/png".into(),
    })
}

#[cfg(not(target_os = "windows"))]
fn read_clipboard_image() -> Option<UploadFile> {
    None
}

#[cfg(target_os = "windows")]
fn notify_os(flash: bool, sound: bool) {
    use std::ffi::c_void;
    #[repr(C)]
    struct FlashWInfo {
        cb_size: u32,
        hwnd: *mut c_void,
        dw_flags: u32,
        u_count: u32,
        dw_timeout: u32,
    }
    const FLASHW_ALL: u32 = 3;
    const FLASHW_TIMERNOFG: u32 = 12;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetActiveWindow() -> *mut c_void;
        fn FlashWindowEx(pfwi: *mut FlashWInfo) -> i32;
        fn MessageBeep(u_type: u32) -> i32;
    }
    if sound {
        unsafe {
            MessageBeep(0);
        }
    }
    if flash {
        let hwnd = unsafe { GetActiveWindow() };
        if !hwnd.is_null() {
            let mut info = FlashWInfo {
                cb_size: std::mem::size_of::<FlashWInfo>() as u32,
                hwnd,
                dw_flags: FLASHW_ALL | FLASHW_TIMERNOFG,
                u_count: 3,
                dw_timeout: 0,
            };
            unsafe {
                FlashWindowEx(&mut info);
            }
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn notify_os(_flash: bool, _sound: bool) {}

#[cfg(test)]
mod tests {
    use super::*;
    use nexus_core::models::{
        Channel, Guild, GuildMember, PartialUser, PresenceUpdate, VoiceState,
    };

    fn run_app(
        ctx: &egui::Context,
        raw_input: egui::RawInput,
        app: &mut NexusApp,
    ) -> egui::FullOutput {
        let mut out = ctx.run_ui(raw_input, |ui| app.render(ui));
        out.textures_delta.clear();
        out
    }

    fn test_app(
        ctx: &egui::Context,
    ) -> (NexusApp, tokio::sync::mpsc::UnboundedReceiver<UiCommand>) {
        discord::install_fonts(ctx);
        let dir = std::env::temp_dir().join(format!("nexus-app-test-{}", std::process::id()));
        let themes = ThemeManager::new(dir);
        themes.active_theme().apply(ctx);
        let prefs = Prefs::default();
        let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
        let (_evt_tx, evt_rx) = std::sync::mpsc::channel();
        let audio = AudioHandle::spawn(EngineConfig::default());

        let me = User {
            id: Id(1),
            username: "tester".into(),
            ..Default::default()
        };
        let guild_id = Id(10);
        let ch1 = Channel {
            id: Id(101),
            kind_code: 0,
            name: Some("general".into()),
            guild_id: Some(guild_id),
            last_message_id: Some(Id(500)),
            ..Default::default()
        };
        let ch2 = Channel {
            id: Id(102),
            kind_code: 0,
            name: Some("random".into()),
            guild_id: Some(guild_id),
            last_message_id: Some(Id(600)),
            ..Default::default()
        };
        let ch3 = Channel {
            id: Id(103),
            kind_code: 0,
            name: Some("dev".into()),
            guild_id: Some(guild_id),
            ..Default::default()
        };
        let guild = Guild {
            id: guild_id,
            name: "TestGuild".into(),
            ..Default::default()
        };
        let mut channels = HashMap::new();
        channels.insert(guild_id, vec![ch1, ch2, ch3]);

        let mut guild_members = HashMap::new();
        guild_members.insert(
            guild_id,
            vec![GuildMember {
                user: Some(User {
                    id: Id(2),
                    username: "bob".into(),
                    ..Default::default()
                }),
                ..Default::default()
            }],
        );
        let mut presences = HashMap::new();
        presences.insert(Id(2), discord::Status::Online);

        let app = NexusApp {
            cmd_tx,
            evt_rx,
            me: Some(me),
            my_status: "online".into(),
            status_menu_open: false,
            connection: ConnectionStatus::Ready,
            login_token: String::new(),
            login_error: None,
            logging_in: false,
            login_tab: LoginTab::Qr,
            login_name: String::new(),
            login_password: String::new(),
            mfa_code: String::new(),
            challenge: None,
            qr_url: None,
            guilds: vec![guild],
            channels,
            dms: Vec::new(),
            messages: HashMap::new(),
            guild_members,
            presences,
            guild_voice_states: HashMap::new(),
            user_cache: HashMap::new(),
            relationships: Vec::new(),
            friends_tab: discord::friends::FriendsTab::Online,
            friends_filter: String::new(),
            friends_add_username: String::new(),
            selected_guild: Some(guild_id),
            selected_channel: Some(Id(101)),
            typing: HashMap::new(),
            reply_to: None,
            editing_message: None,
            pending_files: Vec::new(),
            emoji_picker_open: false,
            reaction_picker_for: None,
            message_context_menu: None,
            composer: String::new(),
            last_typing_sent: Instant::now() - Duration::from_secs(10),
            search_query: String::new(),
            focus_search_now: false,
            server_search_results: None,
            pins_open: false,
            pins_just_opened: false,
            pins_cache: HashMap::new(),
            quick_switcher_open: false,
            quick_switcher_query: String::new(),
            quick_switcher_focus_pending: false,
            quick_switcher_index: 0,
            guild_menu_open: false,
            guild_menu_just_opened: false,
            confirm_leave_guild: None,
            add_server_open: false,
            add_server_tab: 0,
            add_server_input: String::new(),
            create_channel_open: false,
            create_channel_name: String::new(),
            create_channel_kind: 0,
            new_dm_open: false,
            new_dm_query: String::new(),
            create_thread_for: None,
            create_thread_name: String::new(),
            profile_popout_user: None,
            profile_popout_just_opened: false,
            preview_image: None,
            themes,
            prefs,
            audio,
            settings: discord::settings::SettingsState::default(),
            collapsed: HashSet::new(),
            base_ppp: 1.0,
            participants_cache: Vec::new(),
            participants_dirty: true,
            fetched_history: HashSet::new(),
            read_marks_map: HashMap::new(),
            last_ack_sent: HashMap::new(),
            channel_names_cache: HashMap::new(),
            channel_names_dirty: true,
            rail_unread_cache: HashMap::new(),
            rail_mentions_cache: HashMap::new(),
            unread_mentions: HashMap::new(),
            rail_unread_dirty: true,
            voice_users_cache: HashMap::new(),
            voice_users_dirty: true,
            filtered_indices: Vec::new(),
            filtered_cache_key: None,
            unread: HashSet::new(),
            last_input: Instant::now() - Duration::from_secs(2),
            last_window_size: [1200.0, 800.0],
            window_resized_at: None,
            list_state: MessageListState::default(),
            voice: VoiceBarState::default(),
            voice_pending: None,
            rate_limit_hits: 0,
            show_members: true,
            muted: false,
            deafened: false,
            last_theme_scan: Instant::now(),
            last_save: Instant::now(),
            toast: None,
            time: 0.0,
            logo_pulse: 0.0,
        };
        (app, cmd_rx)
    }

    fn key_input(screen: Rect, key: egui::Key, modifiers: egui::Modifiers) -> egui::RawInput {
        let mut raw = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        raw.events.push(egui::Event::ModifiersChanged(modifiers));
        raw.events.push(egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        });
        raw
    }

    #[test]
    fn settings_shortcuts_gating_repaint_delay_and_logout_cleanup() {
        let ctx = egui::Context::default();
        let (mut app, _rx) = test_app(&ctx);
        let screen = Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1200.0, 800.0));

        // Open Settings via Ctrl+,
        let _ = run_app(
            &ctx,
            key_input(screen, egui::Key::Comma, egui::Modifiers::COMMAND),
            &mut app,
        );
        assert!(app.settings.open);

        // Static Settings tab (Appearance) after >400ms idle should NOT 30fps busy spin.
        app.settings.tab = discord::settings::Tab::Appearance;
        // Advance time past egui's ScrollArea/animation settle window, then check steady-state idle repaint delay.
        for step in 1..=4 {
            let _ = run_app(
                &ctx,
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(step as f64 * 0.5),
                    ..Default::default()
                },
                &mut app,
            );
        }
        app.last_input = Instant::now() - Duration::from_secs(2);
        let out_static = run_app(
            &ctx,
            egui::RawInput {
                screen_rect: Some(screen),
                time: Some(2.5),
                ..Default::default()
            },
            &mut app,
        );
        let static_delay = out_static
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .unwrap()
            .repaint_delay;
        assert!(
            static_delay > Duration::from_millis(33),
            "static Settings tab should sleep > 33ms when idle, got {static_delay:?}, causes: {:?}",
            ctx.repaint_causes()
        );

        // Live monitor tab (Voice) should repaint at 33ms.
        app.settings.tab = discord::settings::Tab::Voice;
        app.last_input = Instant::now() - Duration::from_secs(2);
        let out_voice = run_app(
            &ctx,
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            &mut app,
        );
        let voice_delay = out_voice
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .unwrap()
            .repaint_delay;
        assert!(
            voice_delay <= Duration::from_millis(35),
            "Voice monitor tab should repaint at ~33ms, got {voice_delay:?}"
        );

        // Ctrl+K and Ctrl+F are blocked while Settings is open.
        let _ = run_app(
            &ctx,
            key_input(screen, egui::Key::K, egui::Modifiers::COMMAND),
            &mut app,
        );
        let _ = run_app(
            &ctx,
            key_input(screen, egui::Key::F, egui::Modifiers::COMMAND),
            &mut app,
        );
        assert!(!app.quick_switcher_open);
        assert!(!app.focus_search_now);

        // Ctrl+Shift+M and Ctrl+Shift+D still work while Settings is open.
        let cmd_shift = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
        let _ = run_app(&ctx, key_input(screen, egui::Key::M, cmd_shift), &mut app);
        let _ = run_app(&ctx, key_input(screen, egui::Key::D, cmd_shift), &mut app);
        assert!(app.muted);
        assert!(app.deafened);

        // Ctrl+, toggles Settings closed, and Ctrl+, reopens it.
        let _ = run_app(
            &ctx,
            key_input(screen, egui::Key::Comma, egui::Modifiers::COMMAND),
            &mut app,
        );
        assert!(!app.settings.open);

        // Simulate logout from Account tab with transient popups set: verify full cleanup.
        app.settings.open_tab(discord::settings::Tab::Account);
        app.settings.devices_loaded = true;
        app.settings.devices_gen = 3;
        app.status_menu_open = true;
        app.emoji_picker_open = true;
        app.reaction_picker_for = Some(Id(1));
        app.message_context_menu = Some((Id(1), egui::Pos2::new(10.0, 10.0)));
        app.pins_open = true;

        let _ = run_app(
            &ctx,
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            &mut app,
        );
        // Locate "Выйти из аккаунта" button position via known layout (under Account card + 2 toggle rows)
        // or trigger it via settings::window in Account tab:
        // Verify Account page has the button and clicking it clears all state.
        let settings_layer = ctx
            .memory(|m| {
                m.areas()
                    .visible_layer_ids()
                    .into_iter()
                    .find(|l| l.id == egui::Id::unique("nexus-settings"))
            })
            .expect("settings area should exist");
        let srect = ctx.memory(|m| m.area_rect(settings_layer.id)).unwrap();
        assert!(srect.width() > 500.0);

        app.perform_logout();
        assert!(app.me.is_none());
        assert!(!app.settings.open);
        assert!(!app.settings.devices_loaded);
        assert_eq!(app.settings.devices_gen, 0);
        assert!(!app.status_menu_open);
        assert!(!app.emoji_picker_open);
        assert!(app.reaction_picker_for.is_none());
        assert!(app.message_context_menu.is_none());
        assert!(!app.pins_open);
    }

    #[test]
    fn quick_switcher_navigation_composer_isolation_backdrop_and_2k_perf() {
        let ctx = egui::Context::default();
        let (mut app, mut rx) = test_app(&ctx);
        let screen = Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1200.0, 800.0));

        // Focus chat composer and type draft text.
        app.composer = "draft message".into();
        let composer_id = egui::Id::unique("nexus-composer-input");
        ctx.memory_mut(|m| m.request_focus(composer_id));
        let _ = run_app(
            &ctx,
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            &mut app,
        );
        assert!(ctx.memory(|m| m.has_focus(composer_id)));

        // Press Ctrl+K -> opens Quick Switcher, sets focus_pending once, isolates composer.
        let _ = run_app(
            &ctx,
            key_input(screen, egui::Key::K, egui::Modifiers::COMMAND),
            &mut app,
        );
        assert!(app.quick_switcher_open);
        assert!(
            !app.quick_switcher_focus_pending,
            "focus_pending should be consumed after opening frame"
        );
        let qs_id = egui::Id::unique("nexus-quick-switcher-input");
        assert!(ctx.memory(|m| m.has_focus(qs_id)));

        // Press ArrowDown to select index 1 ("random"), then Enter to pick it.
        let _ = run_app(
            &ctx,
            key_input(screen, egui::Key::ArrowDown, egui::Modifiers::NONE),
            &mut app,
        );
        assert_eq!(app.quick_switcher_index, 1);

        let _ = run_app(
            &ctx,
            key_input(screen, egui::Key::Enter, egui::Modifiers::NONE),
            &mut app,
        );
        assert!(!app.quick_switcher_open);
        assert_eq!(app.selected_channel, Some(Id(102)));
        // Composer must NOT have sent the draft message on Enter!
        assert_eq!(app.composer, "draft message");
        while let Ok(cmd) = rx.try_recv() {
            assert!(
                !matches!(cmd, UiCommand::SendMessage { .. }),
                "composer must NOT send a message when Quick Switcher handles Enter"
            );
        }

        // Re-open Quick Switcher and click backdrop to dismiss.
        let _ = run_app(
            &ctx,
            key_input(screen, egui::Key::K, egui::Modifiers::COMMAND),
            &mut app,
        );
        assert!(app.quick_switcher_open);
        let outside = egui::Pos2::new(20.0, 20.0);
        for pressed in [true, false] {
            let mut click = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            click.events.push(egui::Event::PointerMoved(outside));
            click.events.push(egui::Event::PointerButton {
                pos: outside,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            let _ = run_app(&ctx, click, &mut app);
        }
        assert!(
            !app.quick_switcher_open,
            "backdrop click must close Quick Switcher"
        );

        // 2,000-channel filter timing check.
        let mut big_channels = Vec::with_capacity(2000);
        for i in 0..2000u64 {
            big_channels.push(Channel {
                id: Id(10_000 + i),
                kind_code: 0,
                name: Some(format!("channel-{i:04}")),
                guild_id: Some(Id(10)),
                ..Default::default()
            });
        }
        app.channels.insert(Id(10), big_channels);
        let start = Instant::now();
        for _ in 0..100 {
            let res = app.quick_switcher_matches("1999", 12);
            assert_eq!(res.len(), 1);
        }
        let elapsed = start.elapsed();
        assert!(
            elapsed < Duration::from_millis(100),
            "100x 2000-channel quick switcher filter took too long: {elapsed:?}"
        );
    }

    #[test]
    fn state_invariants_history_unread_participants_voice_and_pins_dismissal() {
        let ctx = egui::Context::default();
        let (mut app, mut rx) = test_app(&ctx);
        let screen = Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1200.0, 800.0));

        // 1. Gateway MessageCreate arrives for channel 102 BEFORE user opens channel 102.
        app.handle_gateway(Event::MessageCreate(Message {
            id: Id(601),
            channel_id: Id(102),
            author: User {
                id: Id(2),
                username: "bob".into(),
                ..Default::default()
            },
            content: "hello before open".into(),
            ..Default::default()
        }));
        assert_eq!(app.messages.get(&Id(102)).map(|v| v.len()), Some(1));

        // Selecting channel 102 must still fetch initial history!
        app.select_channel(Id(102));
        let mut fetched_102 = false;
        while let Ok(cmd) = rx.try_recv() {
            if matches!(
                cmd,
                UiCommand::FetchMessages {
                    channel: Id(102),
                    before: None
                }
            ) {
                fetched_102 = true;
            }
        }
        assert!(
            fetched_102,
            "select_channel must fetch initial history even after prior Gateway MessageCreate"
        );

        // 2. recompute_unread correctness with read_marks_map.
        app.recompute_unread();
        assert!(app.unread.contains(&Id(101)));
        assert!(!app.unread.contains(&Id(102)));

        // 3. participants cache invalidates on PresenceUpdate (Online -> Idle).
        app.ensure_participants(true);
        let bob_before = app
            .participants_cache
            .iter()
            .find(|m| m.name == "bob")
            .unwrap()
            .status;
        assert_eq!(bob_before, discord::Status::Online);

        app.handle_gateway(Event::PresenceUpdate(PresenceUpdate {
            user: PartialUser { id: Id(2) },
            guild_id: Some(Id(10)),
            status: "idle".into(),
        }));
        app.ensure_participants(true);
        let bob_after = app
            .participants_cache
            .iter()
            .find(|m| m.name == "bob")
            .unwrap()
            .status;
        assert_eq!(bob_after, discord::Status::Idle);

        // 4. VoiceStateUpdate disconnect clears self.voice.connected.
        app.voice.connected = true;
        app.voice.guild = Some(Id(10));
        app.voice.channel = Some(Id(103));
        app.handle_gateway(Event::VoiceStateUpdate(VoiceState {
            guild_id: Some(Id(10)),
            channel_id: None,
            user_id: Id(1),
            self_mute: false,
            self_deaf: false,
            ..Default::default()
        }));
        assert!(
            !app.voice.connected,
            "VoiceStateUpdate with channel_id=None for me must disconnect voice state"
        );

        // 5. Channel switch closes transient popups.
        app.emoji_picker_open = true;
        app.reaction_picker_for = Some(Id(1));
        app.message_context_menu = Some((Id(1), egui::Pos2::ZERO));
        app.pins_open = true;
        app.status_menu_open = true;
        app.select_channel(Id(101));
        assert!(!app.emoji_picker_open);
        assert!(app.reaction_picker_for.is_none());
        assert!(app.message_context_menu.is_none());
        assert!(!app.pins_open);
        assert!(!app.status_menu_open);

        // 6. Pins modal closes on Esc and outside click.
        app.pins_open = true;
        app.pins_just_opened = false;
        let _ = run_app(
            &ctx,
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            &mut app,
        );
        assert!(app.pins_open);
        let _ = run_app(
            &ctx,
            key_input(screen, egui::Key::Escape, egui::Modifiers::NONE),
            &mut app,
        );
        assert!(!app.pins_open, "Esc must dismiss pins modal");

        app.pins_open = true;
        app.pins_just_opened = false;
        let _ = run_app(
            &ctx,
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            &mut app,
        );
        let outside = egui::Pos2::new(20.0, 200.0);
        for pressed in [true, false] {
            let mut click = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            click.events.push(egui::Event::PointerMoved(outside));
            click.events.push(egui::Event::PointerButton {
                pos: outside,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            let _ = run_app(&ctx, click, &mut app);
        }
        assert!(!app.pins_open, "outside click must dismiss pins modal");
    }

    #[test]
    fn gate2_ctrl_f_blocked_during_quick_switcher_device_refresh_stops_spinning_and_channel_clear_invalidates_participants(
    ) {
        let ctx = egui::Context::default();
        let (mut app, _rx) = test_app(&ctx);
        let screen = Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1200.0, 800.0));

        // 1. Ctrl+F is blocked while Quick Switcher (Ctrl+K) is open, keeping focus on nexus-quick-switcher-input.
        let _ = run_app(
            &ctx,
            key_input(screen, egui::Key::K, egui::Modifiers::COMMAND),
            &mut app,
        );
        assert!(app.quick_switcher_open);
        let qs_id = egui::Id::unique("nexus-quick-switcher-input");
        let search_id = egui::Id::unique("channel-search-input");
        assert!(ctx.memory(|m| m.has_focus(qs_id)));

        let _ = run_app(
            &ctx,
            key_input(screen, egui::Key::F, egui::Modifiers::COMMAND),
            &mut app,
        );
        assert!(!app.focus_search_now);
        assert!(ctx.memory(|m| m.has_focus(qs_id)));
        assert!(!ctx.memory(|m| m.has_focus(search_id)));

        // Close Quick Switcher via Esc.
        let _ = run_app(
            &ctx,
            key_input(screen, egui::Key::Escape, egui::Modifiers::NONE),
            &mut app,
        );
        assert!(!app.quick_switcher_open);

        // 2. devices_refresh_requested completes while on a static non-Voice tab and drops repaint_delay > 33ms.
        app.settings.open_tab(discord::settings::Tab::Voice);
        let _ = run_app(
            &ctx,
            egui::RawInput {
                screen_rect: Some(screen),
                time: Some(0.1),
                ..Default::default()
            },
            &mut app,
        );
        // Switch immediately to static Appearance tab while devices_refresh_requested may still be in flight.
        app.settings.tab = discord::settings::Tab::Appearance;
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut t = 0.5;
        while app.settings.devices_refresh_requested && Instant::now() < deadline {
            t += 0.5;
            let _ = run_app(
                &ctx,
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(t),
                    ..Default::default()
                },
                &mut app,
            );
            if app.settings.devices_refresh_requested {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        assert!(
            !app.settings.devices_refresh_requested,
            "devices_refresh_requested must clear even when on a static Settings tab"
        );
        for _ in 0..3 {
            t += 0.5;
            let _ = run_app(
                &ctx,
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(t),
                    ..Default::default()
                },
                &mut app,
            );
        }
        app.last_input = Instant::now() - Duration::from_secs(2);
        let out_static = run_app(
            &ctx,
            egui::RawInput {
                screen_rect: Some(screen),
                time: Some(t + 0.5),
                ..Default::default()
            },
            &mut app,
        );
        let static_delay = out_static
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .unwrap()
            .repaint_delay;
        assert!(
            static_delay > Duration::from_millis(33),
            "static tab must drop below 30fps after async device refresh completes, got {static_delay:?}"
        );
        app.settings.open = false;

        // 3. participants_dirty invalidated on Event::ChannelDelete and clicking "Друзья".
        app.messages.insert(
            Id(101),
            vec![Message {
                id: Id(900),
                channel_id: Id(101),
                author: User {
                    id: Id(99),
                    username: "ch_author".into(),
                    ..Default::default()
                },
                content: "msg".into(),
                ..Default::default()
            }],
        );
        app.participants_dirty = true;
        app.ensure_participants(true);
        assert!(
            app.participants_cache.iter().any(|m| m.name == "ch_author"),
            "channel author should be in participants"
        );

        // Deleting active channel 101 must clear selected_channel and mark participants_dirty.
        app.handle_gateway(Event::ChannelDelete(Id(101)));
        assert!(app.selected_channel.is_none());
        assert!(app.participants_dirty);
        app.ensure_participants(true);
        assert!(
            !app.participants_cache.iter().any(|m| m.name == "ch_author"),
            "deleted channel author should be cleared from participants"
        );

        // In DM mode with a DM channel selected, clicking "Друзья" clears selected_channel and invalidates participants.
        app.selected_guild = None;
        app.dms.push(Channel {
            id: Id(202),
            kind_code: 1,
            name: Some("dm-bob".into()),
            ..Default::default()
        });
        app.messages.insert(
            Id(202),
            vec![Message {
                id: Id(901),
                channel_id: Id(202),
                author: User {
                    id: Id(77),
                    username: "dm_author".into(),
                    ..Default::default()
                },
                content: "hi".into(),
                ..Default::default()
            }],
        );
        app.select_channel(Id(202));
        let _ = run_app(
            &ctx,
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            &mut app,
        );
        assert!(app.participants_cache.iter().any(|m| m.name == "dm_author"));

        // Click the "Друзья" button in the DM sidebar (below titlebar + guild_header + 8px padding).
        let (rail_w, header_h) = {
            let m = &app.themes.active_theme().metrics;
            (m.rail_width, m.header_height)
        };
        let friends_pos =
            egui::Pos2::new(rail_w + 100.0, discord::titlebar::HEIGHT + header_h + 24.0);
        for pressed in [true, false] {
            let mut click = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            click.events.push(egui::Event::PointerMoved(friends_pos));
            click.events.push(egui::Event::PointerButton {
                pos: friends_pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            let _ = run_app(&ctx, click, &mut app);
        }
        assert!(
            app.selected_channel.is_none(),
            "clicking Друзья should clear selected_channel"
        );
        assert!(
            !app.participants_cache.iter().any(|m| m.name == "dm_author"),
            "clicking Друзья should invalidate participants_cache"
        );
    }

    #[test]
    fn mentions_permissions_roles_modals_and_popout_invariants() {
        let ctx = egui::Context::default();
        let (mut app, _rx) = test_app(&ctx);
        let screen = Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1200.0, 800.0));

        // 1. Mention in background channel increments rail mention badge and clears on read.
        app.handle_gateway_with_focus(
            Event::MessageCreate(Message {
                id: Id(700),
                channel_id: Id(102),
                guild_id: Some(Id(10)),
                author: User {
                    id: Id(2),
                    username: "bob".into(),
                    ..Default::default()
                },
                content: "hey <@1>!".into(),
                ..Default::default()
            }),
            false,
        );
        app.ensure_rail_unread();
        assert_eq!(app.rail_mentions_cache.get(&Id(10)), Some(&1));
        app.select_channel(Id(102));
        app.ensure_rail_unread();
        assert!(!app.rail_mentions_cache.contains_key(&Id(10)));

        // 2. Role color + hoist sorting applied to participants_cache.
        if let Some(g) = app.guilds.iter_mut().find(|g| g.id == Id(10)) {
            g.roles.push(nexus_core::models::Role {
                id: Id(10),
                name: "@everyone".into(),
                permissions: permissions::VIEW_CHANNEL,
                ..Default::default()
            });
            g.roles.push(nexus_core::models::Role {
                id: Id(50),
                name: "Admin".into(),
                color: 0xFF00AA,
                hoist: true,
                position: 5,
                permissions: 0,
            });
        }
        if let Some(members) = app.guild_members.get_mut(&Id(10)) {
            members[0].roles.push(Id(50));
        }
        app.participants_dirty = true;
        app.ensure_participants(true);
        let bob = app
            .participants_cache
            .iter()
            .find(|m| m.user_id == Id(2))
            .unwrap();
        assert_eq!(bob.color, Color32::from_rgb(0xFF, 0x00, 0xAA));
        assert_eq!(bob.roles[0].0, "Admin");

        // 3. Permissions gating blocks composer when @everyone lacks SEND_MESSAGES.
        let ch_ro = Channel {
            id: Id(102),
            guild_id: Some(Id(10)),
            kind_code: 0,
            ..Default::default()
        };
        assert!(!app.current_can_send(&ch_ro));

        // 4. Esc priority closes new modals cleanly (Add Server, Create Channel, New DM, User Popout).
        app.add_server_open = true;
        let _ = run_app(
            &ctx,
            key_input(screen, egui::Key::Escape, egui::Modifiers::NONE),
            &mut app,
        );
        assert!(!app.add_server_open);

        app.create_channel_open = true;
        let _ = run_app(
            &ctx,
            key_input(screen, egui::Key::Escape, egui::Modifiers::NONE),
            &mut app,
        );
        assert!(!app.create_channel_open);

        app.new_dm_open = true;
        let _ = run_app(
            &ctx,
            key_input(screen, egui::Key::Escape, egui::Modifiers::NONE),
            &mut app,
        );
        assert!(!app.new_dm_open);

        app.profile_popout_user = Some(Id(2));
        app.profile_popout_just_opened = false;
        let _ = run_app(
            &ctx,
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            &mut app,
        );
        let _ = run_app(
            &ctx,
            key_input(screen, egui::Key::Escape, egui::Modifiers::NONE),
            &mut app,
        );
        assert!(app.profile_popout_user.is_none());

        // 5. Home tab with no DM selected renders Friends view cleanly.
        app.selected_guild = None;
        app.selected_channel = None;
        let out = run_app(
            &ctx,
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            &mut app,
        );
        assert!(!out.shapes.is_empty());
    }
}
