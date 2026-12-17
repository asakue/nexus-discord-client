//! The subset of the Discord data model that the client actually renders.

use crate::ids::Id;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct User {
    pub id: Id,
    pub username: String,
    #[serde(default)]
    pub discriminator: Option<String>,
    #[serde(default)]
    pub global_name: Option<String>,
    #[serde(default)]
    pub avatar: Option<String>,
    #[serde(default)]
    pub bot: bool,
}

impl User {
    /// Display name preference: global display name, then username.
    pub fn display_name(&self) -> &str {
        self.global_name.as_deref().unwrap_or(&self.username)
    }

    /// Full handle, `user` for migrated accounts or `user#1234` for legacy ones.
    pub fn handle(&self) -> String {
        match self.discriminator.as_deref() {
            Some("0") | None => self.username.clone(),
            Some(d) => format!("{}#{}", self.username, d),
        }
    }

    /// CDN url of the avatar, or `None` when the account uses a default avatar.
    pub fn avatar_url(&self, size: u32) -> Option<String> {
        let hash = self.avatar.as_deref()?;
        let ext = if hash.starts_with("a_") { "gif" } else { "png" };
        Some(format!(
            "https://cdn.discordapp.com/avatars/{}/{}.{}?size={}",
            self.id, hash, ext, size
        ))
    }

    /// The two colours Discord derives from the id for default avatars.
    pub fn default_avatar_colors(&self) -> (u8, u8, u8) {
        const PALETTE: [(u8, u8, u8); 6] = [
            (0x58, 0x65, 0xF2),
            (0x57, 0xF2, 0x87),
            (0xF2, 0x87, 0x57),
            (0xF2, 0x57, 0x57),
            (0xA5, 0x57, 0xF2),
            (0x57, 0xC8, 0xF2),
        ];
        PALETTE[((self.id.0 >> 22) % 6) as usize]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ChannelKind {
    #[default]
    Text,
    Voice,
    Category,
    Dm,
    Group,
    News,
    Store,
    Thread,
    Forum,
    Stage,
    Directory,
    Unknown,
}

impl ChannelKind {
    pub fn from_code(code: u8) -> Self {
        match code {
            0 => ChannelKind::Text,
            1 => ChannelKind::Dm,
            2 => ChannelKind::Voice,
            3 => ChannelKind::Group,
            4 => ChannelKind::Category,
            5 => ChannelKind::News,
            6 => ChannelKind::Store,
            10..=12 => ChannelKind::Thread,
            13 => ChannelKind::Stage,
            14 => ChannelKind::Directory,
            15 => ChannelKind::Forum,
            _ => ChannelKind::Unknown,
        }
    }

    pub fn is_text_like(self) -> bool {
        matches!(
            self,
            ChannelKind::Text | ChannelKind::News | ChannelKind::Dm | ChannelKind::Group
        )
    }

    pub fn is_voice_like(self) -> bool {
        matches!(self, ChannelKind::Voice | ChannelKind::Stage)
    }

    /// Short tag shown before the channel name.
    pub fn glyph(self) -> &'static str {
        match self {
            ChannelKind::Category => "",
            ChannelKind::Voice => "🔊",
            ChannelKind::Stage => "🎙",
            ChannelKind::Forum => "🧵",
            ChannelKind::News => "📣",
            ChannelKind::Thread => "💬",
            _ => "#",
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct Channel {
    pub id: Id,
    #[serde(rename = "type", default)]
    pub kind_code: u8,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub guild_id: Option<Id>,
    #[serde(default)]
    pub parent_id: Option<Id>,
    #[serde(default)]
    pub position: Option<i32>,
    #[serde(default)]
    pub topic: Option<String>,
    #[serde(default)]
    pub nsfw: bool,
    #[serde(default)]
    pub recipients: Vec<User>,
    #[serde(default)]
    pub last_message_id: Option<Id>,
}

impl Channel {
    pub fn kind(&self) -> ChannelKind {
        ChannelKind::from_code(self.kind_code)
    }

    pub fn label(&self) -> String {
        if let Some(n) = &self.name {
            return n.clone();
        }
        if self.recipients.is_empty() {
            "direct message".to_string()
        } else {
            self.recipients
                .iter()
                .map(|u| u.display_name().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct PartialUser {
    pub id: Id,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct GuildMember {
    #[serde(default)]
    pub user: Option<User>,
    #[serde(default)]
    pub nick: Option<String>,
    #[serde(default)]
    pub roles: Vec<Id>,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct PresenceUpdate {
    pub user: PartialUser,
    #[serde(default)]
    pub guild_id: Option<Id>,
    #[serde(default)]
    pub status: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct PartialMessage {
    pub id: Id,
    pub channel_id: Id,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub edited_timestamp: Option<String>,
    #[serde(default)]
    pub embeds: Option<Vec<Embed>>,
    #[serde(default)]
    pub attachments: Option<Vec<Attachment>>,
    #[serde(default)]
    pub pinned: Option<bool>,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct ReactionEvent {
    pub user_id: Id,
    pub channel_id: Id,
    pub message_id: Id,
    #[serde(default)]
    pub emoji: serde_json::Value,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct Guild {
    pub id: Id,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub owner_id: Option<Id>,
    #[serde(default)]
    pub channels: Vec<Channel>,
    #[serde(default)]
    pub members: Vec<GuildMember>,
    #[serde(default)]
    pub presences: Vec<PresenceUpdate>,
    #[serde(default)]
    pub voice_states: Vec<VoiceState>,
    #[serde(default)]
    pub member_count: Option<u32>,
    #[serde(default)]
    pub unavailable: bool,
}

impl Guild {
    pub fn icon_url(&self, size: u32) -> Option<String> {
        let hash = self.icon.as_deref()?;
        let ext = if hash.starts_with("a_") { "gif" } else { "png" };
        Some(format!(
            "https://cdn.discordapp.com/icons/{}/{}.{}?size={}",
            self.id, hash, ext, size
        ))
    }

    /// Initials used for the placeholder icon tile.
    pub fn initials(&self) -> String {
        self.name
            .split_whitespace()
            .filter_map(|w| w.chars().next())
            .take(2)
            .collect::<String>()
            .to_uppercase()
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct Attachment {
    pub id: Id,
    #[serde(default)]
    pub filename: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub proxy_url: Option<String>,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub content_type: Option<String>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
}

impl Attachment {
    pub fn is_image(&self) -> bool {
        match &self.content_type {
            Some(ct) => ct.starts_with("image/"),
            None => ["png", "jpg", "jpeg", "gif", "webp"]
                .iter()
                .any(|ext| self.filename.to_lowercase().ends_with(ext)),
        }
    }

    pub fn human_size(&self) -> String {
        let size = self.size as f64;
        if size > 1024.0 * 1024.0 {
            format!("{:.1} MiB", size / (1024.0 * 1024.0))
        } else if size > 1024.0 {
            format!("{:.1} KiB", size / 1024.0)
        } else {
            format!("{} B", self.size)
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct EmbedField {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub value: String,
    #[serde(default)]
    pub inline: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct Embed {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub color: Option<u32>,
    #[serde(default)]
    pub fields: Vec<EmbedField>,
    #[serde(default)]
    pub footer: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct Reaction {
    #[serde(default)]
    pub count: u32,
    #[serde(default)]
    pub me: bool,
    pub emoji: serde_json::Value,
}

impl Reaction {
    pub fn glyph(&self) -> String {
        let name = self
            .emoji
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("?");
        match self.emoji.get("id").and_then(|v| v.as_str()) {
            Some(_) => format!(":{name}:"),
            None => name.to_string(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct Message {
    pub id: Id,
    pub channel_id: Id,
    #[serde(default)]
    pub guild_id: Option<Id>,
    pub author: User,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub timestamp: String,
    #[serde(default)]
    pub edited_timestamp: Option<String>,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    #[serde(default)]
    pub embeds: Vec<Embed>,
    #[serde(default)]
    pub reactions: Vec<Reaction>,
    #[serde(default)]
    pub mentions: Vec<User>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub message_type: u8,
    #[serde(default)]
    pub referenced_message: Option<Box<Message>>,
}

/// One attached file prepared for upload.
#[derive(Debug, Clone)]
pub struct UploadFile {
    pub filename: String,
    pub bytes: Vec<u8>,
    pub content_type: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ReadyData {
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub resume_gateway_url: Option<String>,
    pub user: User,
    #[serde(default)]
    pub guilds: Vec<UnavailableGuild>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct UnavailableGuild {
    pub id: Id,
    #[serde(default)]
    pub unavailable: bool,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct GuildCreateData {
    #[serde(flatten)]
    pub guild: Guild,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct TypingStart {
    pub channel_id: Id,
    pub user_id: Id,
    #[serde(default)]
    pub timestamp: u64,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct VoiceState {
    #[serde(default)]
    pub guild_id: Option<Id>,
    pub channel_id: Option<Id>,
    pub user_id: Id,
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub self_mute: bool,
    #[serde(default)]
    pub self_deaf: bool,
    #[serde(default)]
    pub mute: bool,
    #[serde(default)]
    pub deaf: bool,
    #[serde(default)]
    pub self_stream: bool,
    #[serde(default)]
    pub self_video: bool,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct VoiceServerUpdate {
    #[serde(default)]
    pub guild_id: Option<Id>,
    pub token: String,
    #[serde(default)]
    pub endpoint: Option<String>,
}

/// A normalised, UI-facing gateway event.
#[derive(Debug, Clone)]
pub enum Event {
    Ready(ReadyData),
    GuildCreate(Guild),
    GuildDelete(Id),
    ChannelCreate(Channel),
    ChannelUpdate(Channel),
    ChannelDelete(Id),
    MessageCreate(Message),
    MessageUpdate(PartialMessage),
    MessageDelete {
        id: Id,
        channel_id: Id,
    },
    MessageReactionAdd(ReactionEvent),
    MessageReactionRemove(ReactionEvent),
    PresenceUpdate(PresenceUpdate),
    TypingStart(TypingStart),
    VoiceStateUpdate(VoiceState),
    VoiceServerUpdate(VoiceServerUpdate),
    /// Connection state for the status bar.
    Status(ConnectionStatus),
    /// Anything we do not model yet, kept for debugging.
    Raw {
        name: String,
        data: serde_json::Value,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionStatus {
    Connecting,
    Identifying,
    Resuming,
    Ready,
    Reconnecting { attempt: u32, reason: String },
    Closed(String),
}

impl ConnectionStatus {
    pub fn label(&self) -> String {
        match self {
            ConnectionStatus::Connecting => "connecting".into(),
            ConnectionStatus::Identifying => "identifying".into(),
            ConnectionStatus::Resuming => "resuming".into(),
            ConnectionStatus::Ready => "connected".into(),
            ConnectionStatus::Reconnecting { attempt, reason } => {
                format!("reconnecting (try {attempt}): {reason}")
            }
            ConnectionStatus::Closed(r) => format!("offline: {r}"),
        }
    }
}

pub mod intents {
    pub const GUILDS: u64 = 1 << 0;
    pub const GUILD_MEMBERS: u64 = 1 << 1;
    pub const GUILD_MESSAGES: u64 = 1 << 9;
    pub const GUILD_MESSAGE_REACTIONS: u64 = 1 << 10;
    pub const DIRECT_MESSAGES: u64 = 1 << 12;
    pub const DIRECT_MESSAGE_REACTIONS: u64 = 1 << 13;
    pub const MESSAGE_CONTENT: u64 = 1 << 15;
    pub const GUILD_VOICE_STATES: u64 = 1 << 7;

    /// Everything a chat + voice client needs.
    pub const CLIENT: u64 = GUILDS
        | GUILD_MESSAGES
        | GUILD_MESSAGE_REACTIONS
        | DIRECT_MESSAGES
        | DIRECT_MESSAGE_REACTIONS
        | MESSAGE_CONTENT
        | GUILD_VOICE_STATES;
}
