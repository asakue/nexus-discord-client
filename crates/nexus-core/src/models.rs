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
            ChannelKind::Text
                | ChannelKind::News
                | ChannelKind::Dm
                | ChannelKind::Group
                | ChannelKind::Thread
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
    #[serde(default)]
    pub permission_overwrites: Vec<PermissionOverwrite>,
    #[serde(default)]
    pub thread_metadata: Option<ThreadMetadata>,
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

pub mod permissions {
    pub const ADMINISTRATOR: u64 = 1 << 3;
    pub const MANAGE_CHANNELS: u64 = 1 << 4;
    pub const VIEW_CHANNEL: u64 = 1 << 10;
    pub const SEND_MESSAGES: u64 = 1 << 11;
    pub const MANAGE_MESSAGES: u64 = 1 << 13;
    pub const EMBED_LINKS: u64 = 1 << 14;
    pub const ATTACH_FILES: u64 = 1 << 15;
    pub const READ_MESSAGE_HISTORY: u64 = 1 << 16;
    pub const CONNECT: u64 = 1 << 20;
    pub const SPEAK: u64 = 1 << 21;
    pub const CREATE_PUBLIC_THREADS: u64 = 1 << 35;
    pub const SEND_MESSAGES_IN_THREADS: u64 = 1 << 38;
    pub const ALL: u64 = u64::MAX;
}

fn deserialize_bitfield<'de, D>(deserializer: D) -> std::result::Result<u64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Bits {
        Num(u64),
        Str(String),
    }
    match Option::<Bits>::deserialize(deserializer)? {
        Some(Bits::Num(n)) => Ok(n),
        Some(Bits::Str(s)) => s.parse::<u64>().map_err(serde::de::Error::custom),
        None => Ok(0),
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct Role {
    pub id: Id,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub color: u32,
    #[serde(default)]
    pub hoist: bool,
    #[serde(default)]
    pub position: i32,
    #[serde(default, deserialize_with = "deserialize_bitfield")]
    pub permissions: u64,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct PermissionOverwrite {
    pub id: Id,
    /// 0 = role, 1 = member.
    #[serde(rename = "type", default)]
    pub kind: u8,
    #[serde(default, deserialize_with = "deserialize_bitfield")]
    pub allow: u64,
    #[serde(default, deserialize_with = "deserialize_bitfield")]
    pub deny: u64,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct ThreadMetadata {
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub auto_archive_duration: Option<u32>,
}

/// Relationship types returned by Discord `/users/@me/relationships`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelationshipKind {
    Friend,
    Blocked,
    IncomingPending,
    OutgoingPending,
    Other(u8),
}

impl RelationshipKind {
    pub fn from_code(code: u8) -> Self {
        match code {
            1 => RelationshipKind::Friend,
            2 => RelationshipKind::Blocked,
            3 => RelationshipKind::IncomingPending,
            4 => RelationshipKind::OutgoingPending,
            other => RelationshipKind::Other(other),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct Relationship {
    pub id: Id,
    #[serde(rename = "type", default)]
    pub kind_code: u8,
    #[serde(default)]
    pub nickname: Option<String>,
    #[serde(default)]
    pub user: Option<User>,
}

impl Relationship {
    pub fn kind(&self) -> RelationshipKind {
        RelationshipKind::from_code(self.kind_code)
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct Invite {
    pub code: String,
    #[serde(default)]
    pub guild: Option<Guild>,
    #[serde(default)]
    pub channel: Option<Channel>,
}

#[derive(Debug, Clone, Default)]
pub struct GuildMembersChunk {
    pub guild_id: Id,
    pub members: Vec<GuildMember>,
    pub presences: Vec<PresenceUpdate>,
}

/// Compute effective Discord permissions for `user_id` inside `channel` following
/// the standard overwrite hierarchy: owner/admin -> @everyone + roles ->
/// @everyone overwrite -> combined role overwrites -> member overwrite.
pub fn compute_channel_permissions(
    guild: &Guild,
    channel: &Channel,
    user_id: Id,
    member_roles: &[Id],
) -> u64 {
    if guild.owner_id == Some(user_id) {
        return permissions::ALL;
    }

    let mut base = guild
        .roles
        .iter()
        .find(|r| r.id == guild.id)
        .map(|r| r.permissions)
        .unwrap_or(0);

    for role_id in member_roles {
        if let Some(role) = guild.roles.iter().find(|r| r.id == *role_id) {
            base |= role.permissions;
        }
    }

    if base & permissions::ADMINISTRATOR != 0 {
        return permissions::ALL;
    }

    let mut perms = base;
    if let Some(ow) = channel
        .permission_overwrites
        .iter()
        .find(|ow| ow.id == guild.id)
    {
        perms &= !ow.deny;
        perms |= ow.allow;
    }

    let mut role_allow = 0u64;
    let mut role_deny = 0u64;
    for ow in &channel.permission_overwrites {
        if ow.kind == 0 && ow.id != guild.id && member_roles.contains(&ow.id) {
            role_allow |= ow.allow;
            role_deny |= ow.deny;
        }
    }
    perms &= !role_deny;
    perms |= role_allow;

    if let Some(ow) = channel
        .permission_overwrites
        .iter()
        .find(|ow| ow.kind == 1 && ow.id == user_id)
    {
        perms &= !ow.deny;
        perms |= ow.allow;
    }

    perms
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
    pub threads: Vec<Channel>,
    #[serde(default)]
    pub roles: Vec<Role>,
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
    pub guilds: Vec<Guild>,
    #[serde(default)]
    pub private_channels: Vec<Channel>,
    #[serde(default)]
    pub relationships: Vec<Relationship>,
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
    #[serde(default)]
    pub channel_id: Option<Id>,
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
    GuildMembersChunk(GuildMembersChunk),
    GuildRoleCreate {
        guild_id: Id,
        role: Role,
    },
    GuildRoleUpdate {
        guild_id: Id,
        role: Role,
    },
    GuildRoleDelete {
        guild_id: Id,
        role_id: Id,
    },
    ChannelCreate(Channel),
    ChannelUpdate(Channel),
    ChannelDelete(Id),
    ThreadCreate(Channel),
    ThreadUpdate(Channel),
    ThreadDelete {
        id: Id,
        guild_id: Option<Id>,
        parent_id: Option<Id>,
    },
    RelationshipAdd(Relationship),
    RelationshipRemove {
        id: Id,
    },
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_channel_permissions_respects_discord_hierarchy() {
        let guild_id = Id(100);
        let owner_id = Id(1);
        let user_id = Id(2);
        let mod_role = Id(10);
        let muted_role = Id(11);
        let admin_role = Id(12);

        let guild = Guild {
            id: guild_id,
            owner_id: Some(owner_id),
            roles: vec![
                Role {
                    id: guild_id,
                    name: "@everyone".into(),
                    permissions: permissions::VIEW_CHANNEL | permissions::SEND_MESSAGES,
                    ..Default::default()
                },
                Role {
                    id: mod_role,
                    name: "Mod".into(),
                    permissions: permissions::MANAGE_MESSAGES,
                    ..Default::default()
                },
                Role {
                    id: muted_role,
                    name: "Muted".into(),
                    permissions: 0,
                    ..Default::default()
                },
                Role {
                    id: admin_role,
                    name: "Admin".into(),
                    permissions: permissions::ADMINISTRATOR,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };

        let channel = Channel {
            id: Id(200),
            guild_id: Some(guild_id),
            permission_overwrites: vec![
                // @everyone denied SEND_MESSAGES
                PermissionOverwrite {
                    id: guild_id,
                    kind: 0,
                    allow: 0,
                    deny: permissions::SEND_MESSAGES,
                },
                // Muted role explicitly denies SEND_MESSAGES
                PermissionOverwrite {
                    id: muted_role,
                    kind: 0,
                    allow: 0,
                    deny: permissions::SEND_MESSAGES,
                },
                // Mod role allows SEND_MESSAGES (role allow overrides role deny)
                PermissionOverwrite {
                    id: mod_role,
                    kind: 0,
                    allow: permissions::SEND_MESSAGES,
                    deny: 0,
                },
                // Member overwrite denies SEND_MESSAGES (highest priority)
                PermissionOverwrite {
                    id: user_id,
                    kind: 1,
                    allow: 0,
                    deny: permissions::SEND_MESSAGES,
                },
            ],
            ..Default::default()
        };

        // Owner always has ALL permissions.
        assert_eq!(
            compute_channel_permissions(&guild, &channel, owner_id, &[]),
            permissions::ALL
        );
        // Admin role always has ALL permissions.
        assert_eq!(
            compute_channel_permissions(&guild, &channel, user_id, &[admin_role]),
            permissions::ALL
        );
        // Regular member denied by @everyone overwrite.
        let regular = compute_channel_permissions(&guild, &channel, Id(99), &[]);
        assert_ne!(regular & permissions::VIEW_CHANNEL, 0);
        assert_eq!(regular & permissions::SEND_MESSAGES, 0);
        // Mod + Muted role (different user without member deny) gets role allow overriding role deny.
        let mod_user =
            compute_channel_permissions(&guild, &channel, Id(50), &[muted_role, mod_role]);
        assert_ne!(mod_user & permissions::SEND_MESSAGES, 0);
        assert_ne!(mod_user & permissions::MANAGE_MESSAGES, 0);
        // Explicit member overwrite overrides Mod role allow.
        let denied_user =
            compute_channel_permissions(&guild, &channel, user_id, &[muted_role, mod_role]);
        assert_eq!(denied_user & permissions::SEND_MESSAGES, 0);
    }

    #[test]
    fn ready_data_deserializes_both_bot_stubs_and_full_user_payloads() {
        let bot_json = r#"{
            "session_id": "s1",
            "user": {"id": "1", "username": "bot", "bot": true},
            "guilds": [{"id": "10", "unavailable": true}]
        }"#;
        let bot_ready: ReadyData = serde_json::from_str(bot_json).unwrap();
        assert_eq!(bot_ready.guilds.len(), 1);
        assert!(bot_ready.guilds[0].unavailable);

        let user_json = r#"{
            "session_id": "s2",
            "user": {"id": "2", "username": "alice"},
            "guilds": [{"id": "20", "name": "Dev", "roles": [{"id": "20", "permissions": "3072"}]}],
            "private_channels": [{"id": "30", "type": 1, "recipients": []}],
            "relationships": [{"id": "40", "type": 1}]
        }"#;
        let user_ready: ReadyData = serde_json::from_str(user_json).unwrap();
        assert_eq!(user_ready.guilds[0].name, "Dev");
        assert_eq!(user_ready.guilds[0].roles[0].permissions, 3072);
        assert_eq!(user_ready.private_channels.len(), 1);
        assert_eq!(user_ready.relationships.len(), 1);
        assert_eq!(user_ready.relationships[0].kind(), RelationshipKind::Friend);
    }
}
