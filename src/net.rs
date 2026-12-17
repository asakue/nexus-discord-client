//! The networking worker: owns the tokio runtime, the REST client and the
//! gateway, and talks to the UI over async/std channels without busy-polling.

use nexus_core::auth::{AuthClient, LoginOutcome, QrEvent, QrSession};
use nexus_core::browser_login::BrowserSession;
use nexus_core::gateway::{self, GatewayCommand, GatewayConfig, GatewayHandle};
use nexus_core::models::{self, Event, VoiceServerUpdate, VoiceState};
use nexus_core::voice::{self, VoiceCredentials, VoiceSession};
use nexus_core::{Id, Rest};
use nexus_ui::bridge::LoginChallenge;
use nexus_ui::{UiCommand, UiEvent};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use tokio::sync::mpsc as tmpsc;
use tracing::{debug, info, warn};

/// Messages from the QR / browser login tasks to the worker.
enum QrMsg {
    Code(String),
    Scanned(String),
    Notice(String),
    Token(String),
    Closed(String),
}

/// Handle held by `main` so the worker thread outlives the app.
pub struct NetHandle {
    pub cmd_tx: tmpsc::UnboundedSender<UiCommand>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl NetHandle {
    /// Close the gateway and stop the worker thread.
    pub fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.cmd_tx.send(UiCommand::Logout);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for NetHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

pub fn spawn(evt_tx: Sender<UiEvent>) -> NetHandle {
    let (cmd_tx, cmd_rx) = tmpsc::unbounded_channel();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = stop.clone();
    let thread = std::thread::Builder::new()
        .name("nexus-net".into())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("tokio runtime");
            runtime.block_on(worker(evt_tx, cmd_rx, stop_flag));
        })
        .expect("spawn network thread");
    NetHandle {
        cmd_tx,
        stop,
        thread: Some(thread),
    }
}

struct Net {
    evt: Sender<UiEvent>,
    rest: Option<Rest>,
    gateway: Option<GatewayHandle>,
    me: Option<models::User>,
    /// Kept between a password login and the two-factor answer.
    auth: Option<AuthClient>,
    mfa_ticket: Option<String>,
    /// Live QR / browser auth task on the tokio runtime.
    qr_rx: Option<tmpsc::UnboundedReceiver<QrMsg>>,
    qr_task: Option<tokio::task::JoinHandle<()>>,
    /// Active voice handshake task.
    voice_rx: Option<tmpsc::UnboundedReceiver<Result<VoiceSession, String>>>,
    voice_task: Option<tokio::task::JoinHandle<()>>,
    /// Guild we asked to join, and the two halves of the voice handshake.
    pending_voice: Option<(Id, Id)>,
    voice_state: Option<VoiceState>,
    voice_server: Option<VoiceServerUpdate>,
    self_mute: bool,
    self_deaf: bool,
    guilds_loaded: bool,
}

impl Net {
    fn new(evt: Sender<UiEvent>) -> Self {
        Net {
            evt,
            rest: None,
            gateway: None,
            me: None,
            auth: None,
            mfa_ticket: None,
            qr_rx: None,
            qr_task: None,
            voice_rx: None,
            voice_task: None,
            pending_voice: None,
            voice_state: None,
            voice_server: None,
            self_mute: false,
            self_deaf: false,
            guilds_loaded: false,
        }
    }

    fn emit(&self, event: UiEvent) {
        if self.evt.send(event).is_err() {
            debug!("ui gone, events are dropped");
        }
    }

    fn notice(&self, text: impl Into<String>) {
        self.emit(UiEvent::Notice(text.into()));
    }

    async fn login(&mut self, token: String) {
        if let Some(old_gw) = self.gateway.take() {
            let _ = old_gw.commands.send(GatewayCommand::Shutdown);
            old_gw.shutdown().await;
        }
        self.stop_voice_handshake();

        let rest = match Rest::new(token) {
            Ok(rest) => rest,
            Err(e) => {
                self.emit(UiEvent::LoginFailed(format!(
                    "could not build the client: {e}"
                )));
                return;
            }
        };

        match rest.current_user().await {
            Ok(user) => {
                info!(user = %user.handle(), "authenticated");
                self.me = Some(user.clone());
                self.emit(UiEvent::LoggedIn {
                    user,
                    token: rest.token().to_string(),
                });
            }
            Err(nexus_core::Error::Unauthorized) => {
                self.emit(UiEvent::LoginFailed(
                    "Discord rejected the token (401). Copy a fresh one.".into(),
                ));
                return;
            }
            Err(e) => {
                self.emit(UiEvent::LoginFailed(format!("login failed: {e}")));
                return;
            }
        }

        let url = match rest.get_gateway().await {
            Ok(url) => url,
            Err(e) => {
                self.emit(UiEvent::LoginFailed(format!(
                    "gateway discovery failed: {e}"
                )));
                return;
            }
        };

        let token = rest.token().to_string();
        let mut config = GatewayConfig::new(token);
        config.url = Some(url);
        let handle = gateway::spawn(config);
        self.rest = Some(rest);
        self.gateway = Some(handle);
        self.guilds_loaded = false;
    }

    /// Password login. The password is used for exactly one request and is
    /// never written anywhere; only the resulting token is kept.
    async fn login_with_password(&mut self, login: String, password: String) {
        let mut auth = match AuthClient::new() {
            Ok(auth) => auth,
            Err(e) => {
                self.emit(UiEvent::LoginFailed(format!(
                    "could not build the client: {e}"
                )));
                return;
            }
        };
        match auth.login(&login, &password, None).await {
            Ok(outcome) => self.apply_login_outcome(auth, outcome).await,
            Err(e) => self.emit(UiEvent::LoginFailed(format!("login request failed: {e}"))),
        }
    }

    async fn apply_login_outcome(&mut self, auth: AuthClient, outcome: LoginOutcome) {
        match outcome {
            LoginOutcome::Token { token, .. } => {
                self.auth = None;
                self.mfa_ticket = None;
                self.login(token).await;
            }
            LoginOutcome::Mfa { ticket, methods } => {
                self.mfa_ticket = Some(ticket);
                self.auth = Some(auth);
                self.emit(UiEvent::LoginChallenge(LoginChallenge::Mfa { methods }));
            }
            LoginOutcome::Captcha(_) => {
                self.emit(UiEvent::LoginChallenge(LoginChallenge::Captcha {
                    service: "hCaptcha".into(),
                    message: "Discord wants a captcha solved before it will check the password."
                        .into(),
                }));
            }
            LoginOutcome::Verification { message } => {
                self.emit(UiEvent::LoginFailed(format!(
                    "Discord wants this account verified first: {message}"
                )));
            }
            LoginOutcome::Rejected { code, message } => {
                self.emit(UiEvent::LoginFailed(if code.is_empty() {
                    message
                } else {
                    format!("{message} ({code})")
                }));
            }
            LoginOutcome::RateLimited { retry_after_ms } => {
                self.emit(UiEvent::LoginFailed(format!(
                    "too many attempts, try again in {:.0}s",
                    retry_after_ms as f32 / 1000.0
                )));
            }
        }
    }

    async fn submit_mfa(&mut self, code: String) {
        let Some(ticket) = self.mfa_ticket.clone() else {
            self.emit(UiEvent::LoginFailed(
                "no two-factor challenge is pending; start the login again".into(),
            ));
            return;
        };
        let mut auth = match self.auth.take() {
            Some(auth) => auth,
            None => match AuthClient::new() {
                Ok(auth) => auth,
                Err(e) => {
                    self.emit(UiEvent::LoginFailed(e.to_string()));
                    return;
                }
            },
        };
        // Six digits is a TOTP code, anything else is treated as a backup code.
        let digits = code.chars().filter(|c| c.is_ascii_digit()).count();
        let outcome = if code.len() == 6 && digits == 6 {
            auth.mfa_totp(&ticket, &code).await
        } else {
            auth.mfa_backup(&ticket, &code).await
        };
        match outcome {
            Ok(outcome) => self.apply_login_outcome(auth, outcome).await,
            Err(e) => self.emit(UiEvent::LoginFailed(format!("two-factor failed: {e}"))),
        }
    }

    /// QR / remote auth: the phone approves the session and hands us its token.
    fn start_qr(&mut self) {
        self.stop_qr();
        let (tx, rx) = tmpsc::unbounded_channel();
        let task = tokio::spawn(async move {
            let mut session = match QrSession::connect().await {
                Ok(session) => session,
                Err(e) => {
                    let _ = tx.send(QrMsg::Closed(e.to_string()));
                    return;
                }
            };
            loop {
                match session.poll().await {
                    Ok(QrEvent::Pending) => {}
                    Ok(QrEvent::ShowCode { url, .. }) => {
                        if tx.send(QrMsg::Code(url)).is_err() {
                            session.cancel().await;
                            return;
                        }
                    }
                    Ok(QrEvent::Scanned { user }) => {
                        if tx.send(QrMsg::Scanned(user)).is_err() {
                            session.cancel().await;
                            return;
                        }
                    }
                    Ok(QrEvent::Token { token }) => {
                        let _ = tx.send(QrMsg::Token(token));
                        return;
                    }
                    Ok(QrEvent::Closed(reason)) => {
                        let _ = tx.send(QrMsg::Closed(reason));
                        return;
                    }
                    Err(e) => {
                        let _ = tx.send(QrMsg::Closed(e.to_string()));
                        return;
                    }
                }
            }
        });
        self.qr_rx = Some(rx);
        self.qr_task = Some(task);
    }

    /// Browser-assisted login: a real browser solves the captcha, we take the
    /// token out of the page once it lands in localStorage.
    fn start_browser(&mut self) {
        self.stop_qr();
        let (tx, rx) = tmpsc::unbounded_channel();
        let task = tokio::spawn(async move {
            let mut session = match tokio::task::spawn_blocking(BrowserSession::open).await {
                Ok(Ok(session)) => session,
                Ok(Err(e)) => {
                    let _ = tx.send(QrMsg::Closed(e.to_string()));
                    return;
                }
                Err(e) => {
                    let _ = tx.send(QrMsg::Closed(e.to_string()));
                    return;
                }
            };
            let _ = tx.send(QrMsg::Notice(
                "браузер открыт: войдите в Discord, токен заберётся сам".into(),
            ));
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(300);
            while std::time::Instant::now() < deadline {
                match session
                    .wait_for_token(std::time::Duration::from_secs(2))
                    .await
                {
                    Ok(token) => {
                        let _ = tx.send(QrMsg::Token(token));
                        return;
                    }
                    Err(nexus_core::Error::Timeout(_)) => continue,
                    Err(e) => {
                        let _ = tx.send(QrMsg::Closed(e.to_string()));
                        return;
                    }
                }
            }
            let _ = tx.send(QrMsg::Closed(
                "время ожидания входа через браузер истекло".into(),
            ));
        });
        self.qr_rx = Some(rx);
        self.qr_task = Some(task);
    }

    fn stop_qr(&mut self) {
        if let Some(task) = self.qr_task.take() {
            task.abort();
        }
        self.qr_rx = None;
    }

    fn stop_voice_handshake(&mut self) {
        if let Some(task) = self.voice_task.take() {
            task.abort();
        }
        self.voice_rx = None;
    }

    async fn on_qr(&mut self, message: QrMsg) {
        match message {
            QrMsg::Code(url) => {
                debug!(url, "remote auth code ready");
                self.emit(UiEvent::LoginChallenge(LoginChallenge::Qr { url }));
            }
            QrMsg::Scanned(user) => {
                self.emit(UiEvent::LoginChallenge(LoginChallenge::QrScanned { user }))
            }
            QrMsg::Notice(text) => self.emit(UiEvent::Notice(text)),
            QrMsg::Token(token) => {
                self.stop_qr();
                self.login(token).await;
            }
            QrMsg::Closed(reason) => {
                self.stop_qr();
                self.emit(UiEvent::LoginFailed(format!("Login stopped: {reason}")));
            }
        }
    }

    async fn logout(&mut self) {
        self.stop_qr();
        self.stop_voice_handshake();
        if let Some(gateway) = self.gateway.take() {
            let _ = gateway.commands.send(GatewayCommand::Shutdown);
            gateway.shutdown().await;
        }
        self.rest = None;
        self.me = None;
        self.auth = None;
        self.mfa_ticket = None;
        self.voice_state = None;
        self.voice_server = None;
        self.pending_voice = None;
    }

    async fn handle(&mut self, command: UiCommand) {
        match command {
            UiCommand::Login { token } => self.login(token).await,
            UiCommand::LoginPassword { login, password } => {
                self.login_with_password(login, password).await
            }
            UiCommand::LoginMfa { code } => self.submit_mfa(code).await,
            UiCommand::LoginQr => self.start_qr(),
            UiCommand::LoginQrCancel => self.stop_qr(),
            UiCommand::LoginBrowser => self.start_browser(),
            UiCommand::Logout => self.logout().await,
            UiCommand::FetchChannels { guild } => {
                if let Some(rest) = &self.rest {
                    match rest.guild_channels(guild).await {
                        Ok(channels) => {
                            info!(%guild, count = channels.len(), "channels loaded");
                            self.emit(UiEvent::GuildChannels { guild, channels })
                        }
                        Err(e) => warn!(%e, "could not fetch channels"),
                    }
                }
            }
            UiCommand::FetchDms => {
                if let Some(rest) = &self.rest {
                    match rest.private_channels().await {
                        Ok(dms) => self.emit(UiEvent::Dms(dms)),
                        Err(e) => warn!(%e, "could not fetch dms"),
                    }
                }
            }
            UiCommand::FetchMessages { channel, before } => {
                if let Some(rest) = &self.rest {
                    match rest.channel_messages(channel, before, 50).await {
                        Ok(mut messages) => {
                            debug!(%channel, count = messages.len(), "messages loaded");
                            messages.reverse();
                            self.emit(UiEvent::Messages {
                                channel,
                                messages,
                                prepend: before.is_some(),
                            })
                        }
                        Err(e) => warn!(%e, "could not fetch messages"),
                    }
                }
            }
            UiCommand::SendMessage {
                channel,
                content,
                reply,
                files,
            } => {
                if let Some(rest) = &self.rest {
                    match rest.send_message(channel, &content, reply, &files).await {
                        Ok(message) => self.emit(UiEvent::MessageSent(message)),
                        Err(e) => self.notice(format!("message not sent: {e}")),
                    }
                }
            }
            UiCommand::EditMessage {
                channel,
                message,
                content,
            } => {
                if let Some(rest) = &self.rest {
                    match rest.edit_message(channel, message, &content).await {
                        Ok(updated) => {
                            let partial = models::PartialMessage {
                                id: updated.id,
                                channel_id: updated.channel_id,
                                content: Some(updated.content),
                                edited_timestamp: updated.edited_timestamp,
                                embeds: Some(updated.embeds),
                                attachments: Some(updated.attachments),
                                pinned: Some(updated.pinned),
                            };
                            self.emit(UiEvent::Gateway(Event::MessageUpdate(partial)));
                        }
                        Err(e) => self.notice(format!("edit failed: {e}")),
                    }
                }
            }
            UiCommand::DeleteMessage { channel, message } => {
                if let Some(rest) = &self.rest {
                    match rest.delete_message(channel, message).await {
                        Ok(()) => {
                            self.emit(UiEvent::Gateway(Event::MessageDelete {
                                id: message,
                                channel_id: channel,
                            }));
                        }
                        Err(e) => self.notice(format!("delete failed: {e}")),
                    }
                }
            }
            UiCommand::ToggleReaction {
                channel,
                message,
                emoji,
                remove,
            } => {
                if let Some(rest) = &self.rest {
                    let res = if remove {
                        rest.remove_reaction(channel, message, &emoji).await
                    } else {
                        rest.add_reaction(channel, message, &emoji).await
                    };
                    if let Err(e) = res {
                        self.notice(format!("reaction failed: {e}"));
                    }
                }
            }
            UiCommand::FetchPins { channel } => {
                if let Some(rest) = &self.rest {
                    match rest.pinned_messages(channel).await {
                        Ok(messages) => {
                            self.emit(UiEvent::PinnedMessages { channel, messages });
                        }
                        Err(e) => self.notice(format!("could not load pins: {e}")),
                    }
                }
            }
            UiCommand::FetchGuildMembers { guild } => {
                if let Some(rest) = &self.rest {
                    match rest.guild_members(guild, 200).await {
                        Ok(members) => self.emit(UiEvent::GuildMembers { guild, members }),
                        Err(e) => debug!(%guild, %e, "guild members unavailable"),
                    }
                }
            }
            UiCommand::Typing { channel } => {
                if let Some(rest) = &self.rest {
                    let _ = rest.trigger_typing(channel).await;
                }
            }
            UiCommand::JoinVoice { guild, channel } => {
                self.stop_voice_handshake();
                self.pending_voice = Some((guild, channel));
                self.voice_state = None;
                self.voice_server = None;
                if let Some(gateway) = &self.gateway {
                    let _ = gateway.commands.send(GatewayCommand::UpdateVoiceState {
                        guild_id: guild,
                        channel_id: Some(channel),
                        self_mute: self.self_mute,
                        self_deaf: self.self_deaf,
                    });
                }
            }
            UiCommand::LeaveVoice { guild } => {
                self.stop_voice_handshake();
                self.pending_voice = None;
                self.voice_state = None;
                self.voice_server = None;
                if let Some(gateway) = &self.gateway {
                    let _ = gateway.commands.send(GatewayCommand::UpdateVoiceState {
                        guild_id: guild,
                        channel_id: None,
                        self_mute: self.self_mute,
                        self_deaf: self.self_deaf,
                    });
                }
            }
            UiCommand::SetStatus { status, activity } => {
                if let Some(gateway) = &self.gateway {
                    let _ = gateway
                        .commands
                        .send(GatewayCommand::UpdatePresence { status, activity });
                }
            }
            UiCommand::SetSelfMute { guild, mute, deaf } => {
                self.self_mute = mute;
                self.self_deaf = deaf;
                if let Some(gateway) = &self.gateway {
                    let channel = self
                        .pending_voice
                        .map(|(_, c)| c)
                        .or_else(|| self.voice_state.as_ref().and_then(|s| s.channel_id));
                    let _ = gateway.commands.send(GatewayCommand::UpdateVoiceState {
                        guild_id: guild,
                        channel_id: channel,
                        self_mute: mute,
                        self_deaf: deaf,
                    });
                }
            }
        }
    }

    /// Translate a gateway event, fetching anything the UI will need.
    async fn gateway_event(&mut self, event: Event) {
        match &event {
            Event::Ready(_) => {
                if !self.guilds_loaded {
                    self.guilds_loaded = true;
                    if let Some(rest) = &self.rest {
                        match rest.guilds().await {
                            Ok(mut guilds) => {
                                guilds.sort_by(|a, b| {
                                    a.name.to_lowercase().cmp(&b.name.to_lowercase())
                                });
                                info!(count = guilds.len(), "guilds loaded");
                                self.emit(UiEvent::Guilds(guilds));
                            }
                            Err(e) => warn!(%e, "could not fetch guilds"),
                        }
                        if let Ok(dms) = rest.private_channels().await {
                            self.emit(UiEvent::Dms(dms));
                        }
                    }
                }
            }
            Event::VoiceStateUpdate(state) => {
                if self.me.as_ref().map(|u| u.id) == Some(state.user_id) {
                    if state.channel_id.is_none() {
                        self.pending_voice = None;
                        self.voice_state = None;
                    } else if self
                        .pending_voice
                        .map(|(g, _)| state.guild_id == Some(g))
                        .unwrap_or(false)
                    {
                        self.voice_state = Some(state.clone());
                        self.try_voice().await;
                    } else {
                        self.voice_state = Some(state.clone());
                    }
                }
            }
            Event::VoiceServerUpdate(update)
                if self
                    .pending_voice
                    .map(|(g, _)| update.guild_id == Some(g))
                    .unwrap_or(false) =>
            {
                self.voice_server = Some(update.clone());
                self.try_voice().await;
            }
            _ => {}
        }
        self.emit(UiEvent::Gateway(event));
    }

    /// Both halves of the voice handshake are in: perform it asynchronously.
    async fn try_voice(&mut self) {
        let (Some((guild_id, _channel)), Some(state), Some(server)) = (
            self.pending_voice,
            self.voice_state.clone(),
            self.voice_server.clone(),
        ) else {
            return;
        };
        let Some(me) = self.me.clone() else { return };
        let Some(endpoint) = server.endpoint.clone() else {
            self.emit(UiEvent::VoiceFailed("no voice endpoint was offered".into()));
            self.pending_voice = None;
            return;
        };
        if state.session_id.is_empty() {
            return;
        }

        let creds = VoiceCredentials {
            guild_id,
            user_id: me.id,
            session_id: state.session_id.clone(),
            token: server.token.clone(),
            endpoint,
            self_mute: self.self_mute,
            self_deaf: self.self_deaf,
        };
        self.pending_voice = None;
        self.stop_voice_handshake();

        let (tx, rx) = tmpsc::unbounded_channel();
        let task = tokio::spawn(async move {
            let res = voice::connect(creds).await.map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
        self.voice_rx = Some(rx);
        self.voice_task = Some(task);
    }
}

async fn recv_opt<T>(rx: &mut Option<tmpsc::UnboundedReceiver<T>>) -> Option<T> {
    match rx.as_mut() {
        Some(r) => r.recv().await,
        None => std::future::pending().await,
    }
}

async fn recv_gateway(gw: &mut Option<GatewayHandle>) -> Option<Event> {
    match gw.as_mut() {
        Some(g) => g.events.recv().await,
        None => std::future::pending().await,
    }
}

async fn worker(
    evt: Sender<UiEvent>,
    mut cmd_rx: tmpsc::UnboundedReceiver<UiCommand>,
    stop: Arc<AtomicBool>,
) {
    let mut net = Net::new(evt);

    loop {
        if stop.load(Ordering::Relaxed) {
            net.logout().await;
            return;
        }

        tokio::select! {
            biased;

            cmd = cmd_rx.recv() => {
                match cmd {
                    Some(command) => {
                        net.handle(command).await;
                        while let Ok(more) = cmd_rx.try_recv() {
                            net.handle(more).await;
                        }
                    }
                    None => {
                        net.logout().await;
                        return;
                    }
                }
            }

            ev = recv_gateway(&mut net.gateway) => {
                match ev {
                    Some(event) => net.gateway_event(event).await,
                    None => {
                        net.gateway = None;
                        net.notice("gateway stopped");
                    }
                }
            }

            qr = recv_opt(&mut net.qr_rx) => {
                match qr {
                    Some(msg) => net.on_qr(msg).await,
                    None => {
                        net.qr_rx = None;
                        net.qr_task = None;
                    }
                }
            }

            voice_res = recv_opt(&mut net.voice_rx) => {
                net.voice_rx = None;
                net.voice_task = None;
                if let Some(res) = voice_res {
                    match res {
                        Ok(session) => net.emit(UiEvent::VoiceReady(Box::new(session))),
                        Err(e) => net.emit(UiEvent::VoiceFailed(e)),
                    }
                }
            }
        }
    }
}
