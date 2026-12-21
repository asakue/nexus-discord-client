//! The contract between the UI and the networking worker thread.

use nexus_core::models::{
    Channel, Event, Guild, GuildMember, Message, Relationship, UploadFile, User,
};
use nexus_core::voice::VoiceSession;
use nexus_core::Id;

/// UI -> network.
#[derive(Debug, Clone)]
pub enum UiCommand {
    /// Sign in with an existing session token.
    Login {
        token: String,
    },
    /// Sign in with email/username + password.
    LoginPassword {
        login: String,
        password: String,
    },
    /// Answer a two-factor challenge (6-digit TOTP or a backup code).
    LoginMfa {
        code: String,
    },
    /// Start the QR (remote auth) flow: the phone approves the session.
    LoginQr,
    LoginQrCancel,
    /// Open Discord's login page in a local browser and collect the token from it.
    LoginBrowser,
    Logout,
    FetchChannels {
        guild: Id,
    },
    FetchDms,
    OpenDm {
        user: Id,
    },
    FetchRelationships,
    SendFriendRequest {
        username: String,
    },
    AcceptFriend {
        user: Id,
    },
    RemoveFriend {
        user: Id,
    },
    FetchMessages {
        channel: Id,
        before: Option<Id>,
    },
    SendMessage {
        channel: Id,
        content: String,
        reply: Option<Id>,
        files: Vec<UploadFile>,
    },
    EditMessage {
        channel: Id,
        message: Id,
        content: String,
    },
    DeleteMessage {
        channel: Id,
        message: Id,
    },
    ToggleReaction {
        channel: Id,
        message: Id,
        emoji: String,
        remove: bool,
    },
    FetchPins {
        channel: Id,
    },
    PinMessage {
        channel: Id,
        message: Id,
        pin: bool,
    },
    CreateChannel {
        guild: Id,
        name: String,
        kind: u8,
        parent_id: Option<Id>,
    },
    CreateInvite {
        channel: Id,
    },
    AcceptInvite {
        code: String,
    },
    CreateGuild {
        name: String,
    },
    LeaveGuild {
        guild: Id,
    },
    CreateThread {
        channel: Id,
        message: Id,
        name: String,
    },
    SearchMessages {
        guild: Option<Id>,
        channel: Id,
        query: String,
    },
    SubscribeGuild {
        guild: Id,
        channel: Id,
    },
    AckMessage {
        channel: Id,
        message: Id,
    },
    EditProfile {
        global_name: String,
    },
    FetchGuildMembers {
        guild: Id,
    },
    Typing {
        channel: Id,
    },
    JoinVoice {
        guild: Option<Id>,
        channel: Id,
    },
    LeaveVoice {
        guild: Option<Id>,
    },
    SetStatus {
        status: String,
        activity: Option<String>,
    },
    SetSelfMute {
        guild: Option<Id>,
        mute: bool,
        deaf: bool,
    },
}

/// An intermediate step Discord asks for while signing in.
#[derive(Debug, Clone, PartialEq)]
pub enum LoginChallenge {
    /// Two-factor is required; the code input should be shown.
    Mfa { methods: Vec<String> },
    /// Discord wants a human to solve a captcha. We cannot do that for you.
    Captcha { service: String, message: String },
    /// QR code ready to scan (`url`), plus the fingerprint Discord assigned.
    Qr { url: String },
    /// The phone scanned the code.
    QrScanned { user: String },
}

/// Network -> UI.
#[derive(Debug)]
pub enum UiEvent {
    LoggedIn {
        user: User,
        token: String,
    },
    LoginFailed(String),
    LoginChallenge(LoginChallenge),
    Guilds(Vec<Guild>),
    GuildChannels {
        guild: Id,
        channels: Vec<Channel>,
    },
    Dms(Vec<Channel>),
    DmOpened(Channel),
    Relationships(Vec<Relationship>),
    InviteCreated(String),
    SearchResults {
        channel: Id,
        query: String,
        messages: Vec<Message>,
    },
    ProfileUpdated(User),
    RateLimitHits(u64),
    Messages {
        channel: Id,
        messages: Vec<Message>,
        /// Older messages fetched for infinite scroll.
        prepend: bool,
    },
    PinnedMessages {
        channel: Id,
        messages: Vec<Message>,
    },
    GuildMembers {
        guild: Id,
        members: Vec<GuildMember>,
    },
    MessageSent(Message),
    Gateway(Event),
    VoiceReady(Box<VoiceSession>),
    VoiceFailed(String),
    /// Informational line for the status bar.
    Notice(String),
}
