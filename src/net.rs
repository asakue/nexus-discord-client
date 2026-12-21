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
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, OnceLock};
use tokio::sync::mpsc as tmpsc;
use tracing::{debug, info, warn};

/// Shared handle populated once `eframe` creates the `egui::Context`, used to
/// wake the UI immediately whenever a `UiEvent` is sent.
pub type UiWaker = Arc<OnceLock<eframe::egui::Context>>;

type WakeFn = Arc<dyn Fn() + Send + Sync>;

fn make_wake(waker: UiWaker) -> WakeFn {
    Arc::new(move || {
        if let Some(ctx) = waker.get() {
            ctx.request_repaint();
        }
    })
}

/// Messages from the QR / browser login tasks to the worker.
enum QrMsg {
    Code(String),
    Scanned(String),
    Notice(String),
    Token(String),
    Closed(String),
}

/// Messages from the async login/MFA task to the worker.
enum LoginTaskMsg {
    TokenResult {
        gen: u64,
        result: Result<(Rest, models::User, String), String>,
    },
    AuthOutcome {
        gen: u64,
        auth: AuthClient,
        outcome: nexus_core::Result<LoginOutcome>,
        is_mfa: bool,
    },
}

/// Ensures values with blocking `Drop` implementations (such as `BrowserSession`,
/// which kills/waits on the child process and retries profile deletion) never
/// run `Drop` on the single-threaded `nexus-net` tokio runtime, even when the
/// owning task is aborted.
struct BlockingDrop<T: Send + 'static>(Option<T>);

impl<T: Send + 'static> BlockingDrop<T> {
    fn new(value: T) -> Self {
        Self(Some(value))
    }

    fn get_mut(&mut self) -> Option<&mut T> {
        self.0.as_mut()
    }
}

impl<T: Send + 'static> Drop for BlockingDrop<T> {
    fn drop(&mut self) {
        if let Some(val) = self.0.take() {
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn_blocking(move || drop(val));
            } else {
                std::thread::spawn(move || drop(val));
            }
        }
    }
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

pub fn spawn(evt_tx: Sender<UiEvent>, waker: UiWaker) -> NetHandle {
    let (cmd_tx, cmd_rx) = tmpsc::unbounded_channel();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = stop.clone();
    let wake = make_wake(waker);
    let thread = std::thread::Builder::new()
        .name("nexus-net".into())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("tokio runtime");
            runtime.block_on(worker(evt_tx, cmd_rx, stop_flag, wake));
        })
        .expect("spawn network thread");
    NetHandle {
        cmd_tx,
        stop,
        thread: Some(thread),
    }
}

fn emit_event(evt: &Sender<UiEvent>, wake: &WakeFn, event: UiEvent) {
    if evt.send(event).is_err() {
        debug!("ui gone, events are dropped");
    } else {
        wake();
    }
}

fn emit_if_gen(
    evt: &Sender<UiEvent>,
    wake: &WakeFn,
    active_gen: &AtomicU64,
    gen: u64,
    event: UiEvent,
) {
    if active_gen.load(Ordering::Acquire) == gen {
        emit_event(evt, wake, event);
    } else {
        debug!(gen, "discarding stale REST response from prior session");
    }
}

fn sort_guilds(guilds: &mut [models::Guild]) {
    guilds.sort_by_cached_key(|g| g.name.to_lowercase());
}

struct Net {
    evt: Sender<UiEvent>,
    wake: WakeFn,
    /// Monotonic session generation incremented on `login` and `logout` so
    /// stale spawned REST/auth tasks never emit events into a newer session.
    active_gen: Arc<AtomicU64>,
    rest_tasks: Vec<tokio::task::AbortHandle>,
    login_rx: Option<tmpsc::UnboundedReceiver<LoginTaskMsg>>,
    login_task: Option<tokio::task::JoinHandle<()>>,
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
    /// Guild (or `None` for DM calls) and voice channel we asked to join.
    pending_voice: Option<(Option<Id>, Id)>,
    voice_state: Option<VoiceState>,
    voice_server: Option<VoiceServerUpdate>,
    self_mute: bool,
    self_deaf: bool,
    guilds_loaded: bool,
    last_rate_hits: u64,
}

impl Net {
    fn new(evt: Sender<UiEvent>, wake: WakeFn) -> Self {
        Net {
            evt,
            wake,
            active_gen: Arc::new(AtomicU64::new(0)),
            rest_tasks: Vec::new(),
            login_rx: None,
            login_task: None,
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
            last_rate_hits: 0,
        }
    }

    fn current_gen(&self) -> u64 {
        self.active_gen.load(Ordering::Acquire)
    }

    fn bump_session_gen(&mut self) -> u64 {
        let next = self
            .active_gen
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1);
        for handle in self.rest_tasks.drain(..) {
            handle.abort();
        }
        next
    }

    fn spawn_rest<F>(&mut self, fut: F)
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        self.rest_tasks.retain(|h| !h.is_finished());
        let handle = tokio::spawn(fut).abort_handle();
        self.rest_tasks.push(handle);
    }

    fn emit(&self, event: UiEvent) {
        emit_event(&self.evt, &self.wake, event);
    }

    fn stop_login_task(&mut self) {
        if let Some(task) = self.login_task.take() {
            task.abort();
        }
        self.login_rx = None;
    }

    /// Clear all prior session, voice, auth, MFA, and QR state and advance the
    /// session generation so in-flight responses from earlier sessions are dropped.
    fn reset_session(&mut self) {
        self.bump_session_gen();
        self.stop_qr();
        self.stop_voice_handshake();
        self.stop_login_task();
        if let Some(old_gw) = self.gateway.take() {
            let _ = old_gw.commands.send(GatewayCommand::Shutdown);
            tokio::spawn(async move {
                let _ = tokio::time::timeout(std::time::Duration::from_secs(2), old_gw.shutdown())
                    .await;
            });
        }
        self.rest = None;
        self.me = None;
        self.auth = None;
        self.mfa_ticket = None;
        self.pending_voice = None;
        self.voice_state = None;
        self.voice_server = None;
        self.guilds_loaded = false;
        self.last_rate_hits = 0;
    }

    fn login(&mut self, token: String) {
        self.reset_session();
        let gen = self.current_gen();

        let rest = match Rest::new(token) {
            Ok(rest) => rest,
            Err(e) => {
                self.emit(UiEvent::LoginFailed(format!(
                    "could not build the client: {e}"
                )));
                return;
            }
        };

        let (tx, rx) = tmpsc::unbounded_channel();
        let task = tokio::spawn(async move {
            let user = match rest.current_user().await {
                Ok(user) => user,
                Err(nexus_core::Error::Unauthorized) => {
                    let _ = tx.send(LoginTaskMsg::TokenResult {
                        gen,
                        result: Err("Discord rejected the token (401). Copy a fresh one.".into()),
                    });
                    return;
                }
                Err(e) => {
                    let _ = tx.send(LoginTaskMsg::TokenResult {
                        gen,
                        result: Err(format!("login failed: {e}")),
                    });
                    return;
                }
            };

            let url = match rest.get_gateway().await {
                Ok(url) => url,
                Err(e) => {
                    let _ = tx.send(LoginTaskMsg::TokenResult {
                        gen,
                        result: Err(format!("gateway discovery failed: {e}")),
                    });
                    return;
                }
            };

            let _ = tx.send(LoginTaskMsg::TokenResult {
                gen,
                result: Ok((rest, user, url)),
            });
        });
        self.login_rx = Some(rx);
        self.login_task = Some(task);
    }

    /// Password login. The password is used for exactly one request and is
    /// never written anywhere; only the resulting token is kept.
    fn login_with_password(&mut self, login: String, password: String) {
        self.reset_session();
        let gen = self.current_gen();
        let mut auth = match AuthClient::new() {
            Ok(auth) => auth,
            Err(e) => {
                self.emit(UiEvent::LoginFailed(format!(
                    "could not build the client: {e}"
                )));
                return;
            }
        };
        let (tx, rx) = tmpsc::unbounded_channel();
        let task = tokio::spawn(async move {
            let outcome = auth.login(&login, &password, None).await;
            let _ = tx.send(LoginTaskMsg::AuthOutcome {
                gen,
                auth,
                outcome,
                is_mfa: false,
            });
        });
        self.login_rx = Some(rx);
        self.login_task = Some(task);
    }

    fn apply_login_outcome(&mut self, auth: AuthClient, outcome: LoginOutcome) {
        match outcome {
            LoginOutcome::Token { token, .. } => {
                self.auth = None;
                self.mfa_ticket = None;
                self.login(token);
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

    fn submit_mfa(&mut self, code: String) {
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
        self.stop_login_task();
        let gen = self.current_gen();
        let (tx, rx) = tmpsc::unbounded_channel();
        let task = tokio::spawn(async move {
            // Six digits is a TOTP code, anything else is treated as a backup code.
            let digits = code.chars().filter(|c| c.is_ascii_digit()).count();
            let outcome = if code.len() == 6 && digits == 6 {
                auth.mfa_totp(&ticket, &code).await
            } else {
                auth.mfa_backup(&ticket, &code).await
            };
            let _ = tx.send(LoginTaskMsg::AuthOutcome {
                gen,
                auth,
                outcome,
                is_mfa: true,
            });
        });
        self.login_rx = Some(rx);
        self.login_task = Some(task);
    }

    fn on_login_msg(&mut self, msg: LoginTaskMsg) {
        match msg {
            LoginTaskMsg::TokenResult { gen, result } => {
                if gen != self.current_gen() {
                    debug!(gen, "discarding stale token login completion");
                    return;
                }
                match result {
                    Ok((rest, user, url)) => {
                        info!(user = %user.handle(), "authenticated");
                        self.me = Some(user.clone());
                        let token = rest.token().to_string();
                        self.emit(UiEvent::LoggedIn {
                            user,
                            token: token.clone(),
                        });
                        let mut config = GatewayConfig::new(token);
                        config.url = Some(url);
                        let handle = gateway::spawn(config);
                        self.rest = Some(rest);
                        self.gateway = Some(handle);
                        self.guilds_loaded = false;
                    }
                    Err(reason) => self.emit(UiEvent::LoginFailed(reason)),
                }
            }
            LoginTaskMsg::AuthOutcome {
                gen,
                auth,
                outcome,
                is_mfa,
            } => {
                if gen != self.current_gen() {
                    debug!(gen, "discarding stale auth outcome");
                    return;
                }
                match outcome {
                    Ok(outcome) => self.apply_login_outcome(auth, outcome),
                    Err(e) if is_mfa => {
                        self.emit(UiEvent::LoginFailed(format!("two-factor failed: {e}")))
                    }
                    Err(e) => self.emit(UiEvent::LoginFailed(format!("login request failed: {e}"))),
                }
            }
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
            let session = match tokio::task::spawn_blocking(BrowserSession::open).await {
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
            let mut session = BlockingDrop::new(session);
            let _ = tx.send(QrMsg::Notice(
                "браузер открыт: войдите в Discord, токен заберётся сам".into(),
            ));
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(300);
            while std::time::Instant::now() < deadline {
                let Some(inner) = session.get_mut() else {
                    break;
                };
                match inner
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

    fn on_qr(&mut self, message: QrMsg) {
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
                self.login(token);
            }
            QrMsg::Closed(reason) => {
                self.stop_qr();
                self.emit(UiEvent::LoginFailed(format!("Login stopped: {reason}")));
            }
        }
    }

    fn logout(&mut self) {
        self.reset_session();
    }

    async fn shutdown(&mut self) {
        let gw = self.gateway.take();
        self.reset_session();
        if let Some(gateway) = gw {
            let _ = gateway.commands.send(GatewayCommand::Shutdown);
            let _ =
                tokio::time::timeout(std::time::Duration::from_secs(2), gateway.shutdown()).await;
        }
    }

    fn handle(&mut self, command: UiCommand) {
        match command {
            UiCommand::Login { token } => self.login(token),
            UiCommand::LoginPassword { login, password } => {
                self.login_with_password(login, password)
            }
            UiCommand::LoginMfa { code } => self.submit_mfa(code),
            UiCommand::LoginQr => self.start_qr(),
            UiCommand::LoginQrCancel => self.stop_qr(),
            UiCommand::LoginBrowser => self.start_browser(),
            UiCommand::Logout => self.logout(),
            UiCommand::FetchChannels { guild } => {
                if let Some(rest) = self.rest.clone() {
                    let gen = self.current_gen();
                    let active_gen = self.active_gen.clone();
                    let evt = self.evt.clone();
                    let wake = self.wake.clone();
                    self.spawn_rest(async move {
                        match rest.guild_channels(guild).await {
                            Ok(channels) => {
                                info!(%guild, count = channels.len(), "channels loaded");
                                emit_if_gen(
                                    &evt,
                                    &wake,
                                    &active_gen,
                                    gen,
                                    UiEvent::GuildChannels { guild, channels },
                                );
                            }
                            Err(e) => warn!(%e, "could not fetch channels"),
                        }
                    });
                }
            }
            UiCommand::FetchDms => {
                if let Some(rest) = self.rest.clone() {
                    let gen = self.current_gen();
                    let active_gen = self.active_gen.clone();
                    let evt = self.evt.clone();
                    let wake = self.wake.clone();
                    self.spawn_rest(async move {
                        match rest.private_channels().await {
                            Ok(dms) => {
                                emit_if_gen(&evt, &wake, &active_gen, gen, UiEvent::Dms(dms))
                            }
                            Err(e) => warn!(%e, "could not fetch dms"),
                        }
                    });
                }
            }
            UiCommand::OpenDm { user } => {
                if let Some(rest) = self.rest.clone() {
                    let gen = self.current_gen();
                    let active_gen = self.active_gen.clone();
                    let evt = self.evt.clone();
                    let wake = self.wake.clone();
                    self.spawn_rest(async move {
                        match rest.open_dm(user).await {
                            Ok(ch) => {
                                emit_if_gen(&evt, &wake, &active_gen, gen, UiEvent::DmOpened(ch))
                            }
                            Err(e) => emit_if_gen(
                                &evt,
                                &wake,
                                &active_gen,
                                gen,
                                UiEvent::Notice(format!("не удалось открыть ЛС: {e}")),
                            ),
                        }
                    });
                }
            }
            UiCommand::FetchRelationships => {
                if let Some(rest) = self.rest.clone() {
                    let gen = self.current_gen();
                    let active_gen = self.active_gen.clone();
                    let evt = self.evt.clone();
                    let wake = self.wake.clone();
                    self.spawn_rest(async move {
                        match rest.relationships().await {
                            Ok(list) => emit_if_gen(
                                &evt,
                                &wake,
                                &active_gen,
                                gen,
                                UiEvent::Relationships(list),
                            ),
                            Err(e) => debug!(%e, "relationships unavailable"),
                        }
                    });
                }
            }
            UiCommand::SendFriendRequest { username } => {
                if let Some(rest) = self.rest.clone() {
                    let gen = self.current_gen();
                    let active_gen = self.active_gen.clone();
                    let evt = self.evt.clone();
                    let wake = self.wake.clone();
                    self.spawn_rest(async move {
                        match rest.send_friend_request(&username).await {
                            Ok(()) => emit_if_gen(
                                &evt,
                                &wake,
                                &active_gen,
                                gen,
                                UiEvent::Notice("Заявка в друзья отправлена".into()),
                            ),
                            Err(e) => emit_if_gen(
                                &evt,
                                &wake,
                                &active_gen,
                                gen,
                                UiEvent::Notice(format!("не удалось добавить друга: {e}")),
                            ),
                        }
                    });
                }
            }
            UiCommand::AcceptFriend { user } => {
                if let Some(rest) = self.rest.clone() {
                    let gen = self.current_gen();
                    let active_gen = self.active_gen.clone();
                    let evt = self.evt.clone();
                    let wake = self.wake.clone();
                    self.spawn_rest(async move {
                        match rest.accept_friend_request(user).await {
                            Ok(()) => {
                                if let Ok(list) = rest.relationships().await {
                                    emit_if_gen(
                                        &evt,
                                        &wake,
                                        &active_gen,
                                        gen,
                                        UiEvent::Relationships(list),
                                    );
                                }
                                emit_if_gen(
                                    &evt,
                                    &wake,
                                    &active_gen,
                                    gen,
                                    UiEvent::Notice("Заявка принята".into()),
                                );
                            }
                            Err(e) => emit_if_gen(
                                &evt,
                                &wake,
                                &active_gen,
                                gen,
                                UiEvent::Notice(format!("ошибка принятия заявки: {e}")),
                            ),
                        }
                    });
                }
            }
            UiCommand::RemoveFriend { user } => {
                if let Some(rest) = self.rest.clone() {
                    let gen = self.current_gen();
                    let active_gen = self.active_gen.clone();
                    let evt = self.evt.clone();
                    let wake = self.wake.clone();
                    self.spawn_rest(async move {
                        match rest.remove_relationship(user).await {
                            Ok(()) => {
                                if let Ok(list) = rest.relationships().await {
                                    emit_if_gen(
                                        &evt,
                                        &wake,
                                        &active_gen,
                                        gen,
                                        UiEvent::Relationships(list),
                                    );
                                }
                            }
                            Err(e) => emit_if_gen(
                                &evt,
                                &wake,
                                &active_gen,
                                gen,
                                UiEvent::Notice(format!("не удалось удалить контакт: {e}")),
                            ),
                        }
                    });
                }
            }
            UiCommand::FetchMessages { channel, before } => {
                if let Some(rest) = self.rest.clone() {
                    let gen = self.current_gen();
                    let active_gen = self.active_gen.clone();
                    let evt = self.evt.clone();
                    let wake = self.wake.clone();
                    self.spawn_rest(async move {
                        match rest.channel_messages(channel, before, 50).await {
                            Ok(mut messages) => {
                                debug!(%channel, count = messages.len(), "messages loaded");
                                messages.reverse();
                                emit_if_gen(
                                    &evt,
                                    &wake,
                                    &active_gen,
                                    gen,
                                    UiEvent::Messages {
                                        channel,
                                        messages,
                                        prepend: before.is_some(),
                                    },
                                );
                            }
                            Err(e) => warn!(%e, "could not fetch messages"),
                        }
                    });
                }
            }
            UiCommand::SendMessage {
                channel,
                content,
                reply,
                files,
            } => {
                if let Some(rest) = self.rest.clone() {
                    let gen = self.current_gen();
                    let active_gen = self.active_gen.clone();
                    let evt = self.evt.clone();
                    let wake = self.wake.clone();
                    self.spawn_rest(async move {
                        match rest.send_message(channel, &content, reply, &files).await {
                            Ok(message) => emit_if_gen(
                                &evt,
                                &wake,
                                &active_gen,
                                gen,
                                UiEvent::MessageSent(message),
                            ),
                            Err(e) => emit_if_gen(
                                &evt,
                                &wake,
                                &active_gen,
                                gen,
                                UiEvent::Notice(format!("message not sent: {e}")),
                            ),
                        }
                    });
                }
            }
            UiCommand::EditMessage {
                channel,
                message,
                content,
            } => {
                if let Some(rest) = self.rest.clone() {
                    let gen = self.current_gen();
                    let active_gen = self.active_gen.clone();
                    let evt = self.evt.clone();
                    let wake = self.wake.clone();
                    self.spawn_rest(async move {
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
                                emit_if_gen(
                                    &evt,
                                    &wake,
                                    &active_gen,
                                    gen,
                                    UiEvent::Gateway(Event::MessageUpdate(partial)),
                                );
                            }
                            Err(e) => emit_if_gen(
                                &evt,
                                &wake,
                                &active_gen,
                                gen,
                                UiEvent::Notice(format!("edit failed: {e}")),
                            ),
                        }
                    });
                }
            }
            UiCommand::DeleteMessage { channel, message } => {
                if let Some(rest) = self.rest.clone() {
                    let gen = self.current_gen();
                    let active_gen = self.active_gen.clone();
                    let evt = self.evt.clone();
                    let wake = self.wake.clone();
                    self.spawn_rest(async move {
                        match rest.delete_message(channel, message).await {
                            Ok(()) => {
                                emit_if_gen(
                                    &evt,
                                    &wake,
                                    &active_gen,
                                    gen,
                                    UiEvent::Gateway(Event::MessageDelete {
                                        id: message,
                                        channel_id: channel,
                                    }),
                                );
                            }
                            Err(e) => emit_if_gen(
                                &evt,
                                &wake,
                                &active_gen,
                                gen,
                                UiEvent::Notice(format!("delete failed: {e}")),
                            ),
                        }
                    });
                }
            }
            UiCommand::ToggleReaction {
                channel,
                message,
                emoji,
                remove,
            } => {
                if let Some(rest) = self.rest.clone() {
                    let gen = self.current_gen();
                    let active_gen = self.active_gen.clone();
                    let evt = self.evt.clone();
                    let wake = self.wake.clone();
                    self.spawn_rest(async move {
                        let res = if remove {
                            rest.remove_reaction(channel, message, &emoji).await
                        } else {
                            rest.add_reaction(channel, message, &emoji).await
                        };
                        if let Err(e) = res {
                            emit_if_gen(
                                &evt,
                                &wake,
                                &active_gen,
                                gen,
                                UiEvent::Notice(format!("reaction failed: {e}")),
                            );
                        }
                    });
                }
            }
            UiCommand::FetchPins { channel } => {
                if let Some(rest) = self.rest.clone() {
                    let gen = self.current_gen();
                    let active_gen = self.active_gen.clone();
                    let evt = self.evt.clone();
                    let wake = self.wake.clone();
                    self.spawn_rest(async move {
                        match rest.pinned_messages(channel).await {
                            Ok(messages) => {
                                emit_if_gen(
                                    &evt,
                                    &wake,
                                    &active_gen,
                                    gen,
                                    UiEvent::PinnedMessages { channel, messages },
                                );
                            }
                            Err(e) => emit_if_gen(
                                &evt,
                                &wake,
                                &active_gen,
                                gen,
                                UiEvent::Notice(format!("could not load pins: {e}")),
                            ),
                        }
                    });
                }
            }
            UiCommand::PinMessage {
                channel,
                message,
                pin,
            } => {
                if let Some(rest) = self.rest.clone() {
                    let gen = self.current_gen();
                    let active_gen = self.active_gen.clone();
                    let evt = self.evt.clone();
                    let wake = self.wake.clone();
                    self.spawn_rest(async move {
                        let res = if pin {
                            rest.pin_message(channel, message).await
                        } else {
                            rest.unpin_message(channel, message).await
                        };
                        match res {
                            Ok(()) => {
                                emit_if_gen(
                                    &evt,
                                    &wake,
                                    &active_gen,
                                    gen,
                                    UiEvent::Notice(if pin {
                                        "Сообщение закреплено".into()
                                    } else {
                                        "Сообщение откреплено".into()
                                    }),
                                );
                                if let Ok(messages) = rest.pinned_messages(channel).await {
                                    emit_if_gen(
                                        &evt,
                                        &wake,
                                        &active_gen,
                                        gen,
                                        UiEvent::PinnedMessages { channel, messages },
                                    );
                                }
                            }
                            Err(e) => emit_if_gen(
                                &evt,
                                &wake,
                                &active_gen,
                                gen,
                                UiEvent::Notice(format!("pin failed: {e}")),
                            ),
                        }
                    });
                }
            }
            UiCommand::CreateChannel {
                guild,
                name,
                kind,
                parent_id,
            } => {
                if let Some(rest) = self.rest.clone() {
                    let gen = self.current_gen();
                    let active_gen = self.active_gen.clone();
                    let evt = self.evt.clone();
                    let wake = self.wake.clone();
                    self.spawn_rest(async move {
                        match rest.create_channel(guild, &name, kind, parent_id).await {
                            Ok(ch) => emit_if_gen(
                                &evt,
                                &wake,
                                &active_gen,
                                gen,
                                UiEvent::Gateway(Event::ChannelCreate(ch)),
                            ),
                            Err(e) => emit_if_gen(
                                &evt,
                                &wake,
                                &active_gen,
                                gen,
                                UiEvent::Notice(format!("не удалось создать канал: {e}")),
                            ),
                        }
                    });
                }
            }
            UiCommand::CreateInvite { channel } => {
                if let Some(rest) = self.rest.clone() {
                    let gen = self.current_gen();
                    let active_gen = self.active_gen.clone();
                    let evt = self.evt.clone();
                    let wake = self.wake.clone();
                    self.spawn_rest(async move {
                        match rest.create_invite(channel).await {
                            Ok(invite) => {
                                let url = format!("https://discord.gg/{}", invite.code);
                                emit_if_gen(
                                    &evt,
                                    &wake,
                                    &active_gen,
                                    gen,
                                    UiEvent::InviteCreated(url),
                                );
                            }
                            Err(e) => emit_if_gen(
                                &evt,
                                &wake,
                                &active_gen,
                                gen,
                                UiEvent::Notice(format!("не удалось создать приглашение: {e}")),
                            ),
                        }
                    });
                }
            }
            UiCommand::AcceptInvite { code } => {
                if let Some(rest) = self.rest.clone() {
                    let gen = self.current_gen();
                    let active_gen = self.active_gen.clone();
                    let evt = self.evt.clone();
                    let wake = self.wake.clone();
                    self.spawn_rest(async move {
                        match rest.accept_invite(&code).await {
                            Ok(invite) => {
                                if let Some(guild) = invite.guild {
                                    emit_if_gen(
                                        &evt,
                                        &wake,
                                        &active_gen,
                                        gen,
                                        UiEvent::Gateway(Event::GuildCreate(guild)),
                                    );
                                }
                                emit_if_gen(
                                    &evt,
                                    &wake,
                                    &active_gen,
                                    gen,
                                    UiEvent::Notice("Вы присоединились к серверу".into()),
                                );
                            }
                            Err(e) => emit_if_gen(
                                &evt,
                                &wake,
                                &active_gen,
                                gen,
                                UiEvent::Notice(format!("не удалось войти по приглашению: {e}")),
                            ),
                        }
                    });
                }
            }
            UiCommand::CreateGuild { name } => {
                if let Some(rest) = self.rest.clone() {
                    let gen = self.current_gen();
                    let active_gen = self.active_gen.clone();
                    let evt = self.evt.clone();
                    let wake = self.wake.clone();
                    self.spawn_rest(async move {
                        match rest.create_guild(&name).await {
                            Ok(guild) => {
                                emit_if_gen(
                                    &evt,
                                    &wake,
                                    &active_gen,
                                    gen,
                                    UiEvent::Gateway(Event::GuildCreate(guild)),
                                );
                                emit_if_gen(
                                    &evt,
                                    &wake,
                                    &active_gen,
                                    gen,
                                    UiEvent::Notice("Сервер создан".into()),
                                );
                            }
                            Err(e) => emit_if_gen(
                                &evt,
                                &wake,
                                &active_gen,
                                gen,
                                UiEvent::Notice(format!("не удалось создать сервер: {e}")),
                            ),
                        }
                    });
                }
            }
            UiCommand::LeaveGuild { guild } => {
                if let Some(rest) = self.rest.clone() {
                    let gen = self.current_gen();
                    let active_gen = self.active_gen.clone();
                    let evt = self.evt.clone();
                    let wake = self.wake.clone();
                    self.spawn_rest(async move {
                        match rest.leave_guild(guild).await {
                            Ok(()) => {
                                emit_if_gen(
                                    &evt,
                                    &wake,
                                    &active_gen,
                                    gen,
                                    UiEvent::Gateway(Event::GuildDelete(guild)),
                                );
                                emit_if_gen(
                                    &evt,
                                    &wake,
                                    &active_gen,
                                    gen,
                                    UiEvent::Notice("Вы покинули сервер".into()),
                                );
                            }
                            Err(e) => emit_if_gen(
                                &evt,
                                &wake,
                                &active_gen,
                                gen,
                                UiEvent::Notice(format!("не удалось покинуть сервер: {e}")),
                            ),
                        }
                    });
                }
            }
            UiCommand::CreateThread {
                channel,
                message,
                name,
            } => {
                if let Some(rest) = self.rest.clone() {
                    let gen = self.current_gen();
                    let active_gen = self.active_gen.clone();
                    let evt = self.evt.clone();
                    let wake = self.wake.clone();
                    self.spawn_rest(async move {
                        match rest
                            .create_thread_from_message(channel, message, &name)
                            .await
                        {
                            Ok(thread) => {
                                emit_if_gen(
                                    &evt,
                                    &wake,
                                    &active_gen,
                                    gen,
                                    UiEvent::Gateway(Event::ThreadCreate(thread)),
                                );
                                emit_if_gen(
                                    &evt,
                                    &wake,
                                    &active_gen,
                                    gen,
                                    UiEvent::Notice("Ветка создана".into()),
                                );
                            }
                            Err(e) => emit_if_gen(
                                &evt,
                                &wake,
                                &active_gen,
                                gen,
                                UiEvent::Notice(format!("не удалось создать ветку: {e}")),
                            ),
                        }
                    });
                }
            }
            UiCommand::SearchMessages {
                guild,
                channel,
                query,
            } => {
                if let Some(rest) = self.rest.clone() {
                    let gen = self.current_gen();
                    let active_gen = self.active_gen.clone();
                    let evt = self.evt.clone();
                    let wake = self.wake.clone();
                    self.spawn_rest(async move {
                        let res = match guild {
                            Some(g) => rest.search_guild_messages(g, Some(channel), &query).await,
                            None => rest.search_channel_messages(channel, &query).await,
                        };
                        match res {
                            Ok(messages) => emit_if_gen(
                                &evt,
                                &wake,
                                &active_gen,
                                gen,
                                UiEvent::SearchResults {
                                    channel,
                                    query,
                                    messages,
                                },
                            ),
                            Err(e) => debug!(%e, "server search unavailable"),
                        }
                    });
                }
            }
            UiCommand::SubscribeGuild { guild, channel } => {
                if let Some(gateway) = &self.gateway {
                    let _ = gateway.commands.send(GatewayCommand::SubscribeGuild {
                        guild_id: guild,
                        channel_id: channel,
                    });
                }
            }
            UiCommand::AckMessage { channel, message } => {
                if let Some(rest) = self.rest.clone() {
                    self.spawn_rest(async move {
                        let _ = rest.ack_message(channel, message).await;
                    });
                }
            }
            UiCommand::EditProfile { global_name } => {
                if let Some(rest) = self.rest.clone() {
                    let gen = self.current_gen();
                    let active_gen = self.active_gen.clone();
                    let evt = self.evt.clone();
                    let wake = self.wake.clone();
                    self.spawn_rest(async move {
                        match rest.edit_profile(&global_name).await {
                            Ok(user) => {
                                emit_if_gen(
                                    &evt,
                                    &wake,
                                    &active_gen,
                                    gen,
                                    UiEvent::ProfileUpdated(user),
                                );
                                emit_if_gen(
                                    &evt,
                                    &wake,
                                    &active_gen,
                                    gen,
                                    UiEvent::Notice("Профиль обновлён".into()),
                                );
                            }
                            Err(e) => emit_if_gen(
                                &evt,
                                &wake,
                                &active_gen,
                                gen,
                                UiEvent::Notice(format!("не удалось обновить профиль: {e}")),
                            ),
                        }
                    });
                }
            }
            UiCommand::FetchGuildMembers { guild } => {
                if let Some(rest) = self.rest.clone() {
                    let gen = self.current_gen();
                    let active_gen = self.active_gen.clone();
                    let evt = self.evt.clone();
                    let wake = self.wake.clone();
                    self.spawn_rest(async move {
                        match rest.guild_members(guild, 200).await {
                            Ok(members) => emit_if_gen(
                                &evt,
                                &wake,
                                &active_gen,
                                gen,
                                UiEvent::GuildMembers { guild, members },
                            ),
                            Err(e) => debug!(%guild, %e, "guild members unavailable"),
                        }
                    });
                }
            }
            UiCommand::Typing { channel } => {
                if let Some(rest) = self.rest.clone() {
                    self.spawn_rest(async move {
                        let _ = rest.trigger_typing(channel).await;
                    });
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
                if guild.is_none() {
                    if let Some(rest) = self.rest.clone() {
                        self.spawn_rest(async move {
                            let _ = rest.ring_dm_call(channel).await;
                        });
                    }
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
        if let Some(rest) = &self.rest {
            let hits = rest.rate_limit_hits();
            if hits != self.last_rate_hits {
                self.last_rate_hits = hits;
                self.emit(UiEvent::RateLimitHits(hits));
            }
        }
    }

    /// Translate a gateway event, fetching anything the UI will need.
    fn gateway_event(&mut self, event: Event) {
        match &event {
            Event::Ready(ready) => {
                if !ready.private_channels.is_empty() {
                    self.emit(UiEvent::Dms(ready.private_channels.clone()));
                }
                if !ready.relationships.is_empty() {
                    self.emit(UiEvent::Relationships(ready.relationships.clone()));
                }
                let has_full_guilds = ready.guilds.iter().any(|g| !g.name.is_empty());
                if has_full_guilds && !self.guilds_loaded {
                    let mut guilds: Vec<models::Guild> = ready
                        .guilds
                        .iter()
                        .filter(|g| !g.unavailable && !g.name.is_empty())
                        .cloned()
                        .collect();
                    if !guilds.is_empty() {
                        sort_guilds(&mut guilds);
                        self.guilds_loaded = true;
                        self.emit(UiEvent::Guilds(guilds));
                    }
                }
                if !self.guilds_loaded {
                    self.guilds_loaded = true;
                    if let Some(rest) = self.rest.clone() {
                        let gen = self.current_gen();
                        let active_gen = self.active_gen.clone();
                        let evt = self.evt.clone();
                        let wake = self.wake.clone();
                        self.spawn_rest(async move {
                            let (guilds_res, dms_res, rel_res) = tokio::join!(
                                rest.guilds(),
                                rest.private_channels(),
                                rest.relationships()
                            );
                            if active_gen.load(Ordering::Acquire) != gen {
                                debug!(gen, "discarding stale Ready bootstrap");
                                return;
                            }
                            match guilds_res {
                                Ok(mut guilds) => {
                                    sort_guilds(&mut guilds);
                                    info!(count = guilds.len(), "guilds loaded");
                                    emit_if_gen(
                                        &evt,
                                        &wake,
                                        &active_gen,
                                        gen,
                                        UiEvent::Guilds(guilds),
                                    );
                                }
                                Err(e) => warn!(%e, "could not fetch guilds"),
                            }
                            if let Ok(dms) = dms_res {
                                emit_if_gen(&evt, &wake, &active_gen, gen, UiEvent::Dms(dms));
                            }
                            if let Ok(rels) = rel_res {
                                emit_if_gen(
                                    &evt,
                                    &wake,
                                    &active_gen,
                                    gen,
                                    UiEvent::Relationships(rels),
                                );
                            }
                        });
                    }
                }
            }
            Event::VoiceStateUpdate(state) => {
                if self.me.as_ref().map(|u| u.id) == Some(state.user_id) {
                    if state.channel_id.is_none() {
                        self.stop_voice_handshake();
                        self.pending_voice = None;
                        self.voice_state = None;
                        self.voice_server = None;
                    } else if self
                        .pending_voice
                        .map(|(g, ch)| match g {
                            Some(gid) => state.guild_id == Some(gid),
                            None => state.guild_id.is_none() && state.channel_id == Some(ch),
                        })
                        .unwrap_or(false)
                    {
                        self.voice_state = Some(state.clone());
                        self.try_voice();
                    } else {
                        self.voice_state = Some(state.clone());
                    }
                }
            }
            Event::VoiceServerUpdate(update)
                if self
                    .pending_voice
                    .map(|(g, ch)| match g {
                        Some(gid) => update.guild_id == Some(gid),
                        None => update.guild_id.is_none() && update.channel_id == Some(ch),
                    })
                    .unwrap_or(false) =>
            {
                self.voice_server = Some(update.clone());
                self.try_voice();
            }
            _ => {}
        }
        self.emit(UiEvent::Gateway(event));
    }

    /// Both halves of the voice handshake are in: perform it asynchronously.
    fn try_voice(&mut self) {
        let (Some((guild_id, channel_id)), Some(state), Some(server)) = (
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
            channel_id,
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
    wake: WakeFn,
) {
    let mut net = Net::new(evt, wake);

    loop {
        if stop.load(Ordering::Relaxed) {
            net.shutdown().await;
            return;
        }

        tokio::select! {
            biased;

            cmd = cmd_rx.recv() => {
                match cmd {
                    Some(command) => {
                        net.handle(command);
                        while let Ok(more) = cmd_rx.try_recv() {
                            net.handle(more);
                        }
                    }
                    None => {
                        net.shutdown().await;
                        return;
                    }
                }
            }

            ev = recv_gateway(&mut net.gateway) => {
                match ev {
                    Some(event) => net.gateway_event(event),
                    None => {
                        net.gateway = None;
                        net.emit(UiEvent::Notice("gateway stopped".into()));
                    }
                }
            }

            login_res = recv_opt(&mut net.login_rx) => {
                net.login_rx = None;
                net.login_task = None;
                if let Some(msg) = login_res {
                    net.on_login_msg(msg);
                }
            }

            qr = recv_opt(&mut net.qr_rx) => {
                match qr {
                    Some(msg) => net.on_qr(msg),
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    fn test_net() -> (Net, mpsc::Receiver<UiEvent>, Arc<AtomicUsize>) {
        let (evt_tx, evt_rx) = mpsc::channel();
        let wakes = Arc::new(AtomicUsize::new(0));
        let wakes_cb = wakes.clone();
        let wake: WakeFn = Arc::new(move || {
            wakes_cb.fetch_add(1, Ordering::SeqCst);
        });
        (Net::new(evt_tx, wake), evt_rx, wakes)
    }

    #[test]
    fn emit_fires_waker_callback_when_receiver_live() {
        let (net, evt_rx, wakes) = test_net();
        net.emit(UiEvent::Notice("ping".into()));

        match evt_rx.try_recv() {
            Ok(UiEvent::Notice(msg)) => assert_eq!(msg, "ping"),
            other => panic!("unexpected event: {other:?}"),
        }
        assert_eq!(wakes.load(Ordering::SeqCst), 1);

        // Once the UI receiver is dropped, wake is not called for dropped events.
        drop(evt_rx);
        net.emit(UiEvent::Notice("dropped".into()));
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn rest_tasks_are_nonblocking_and_discarded_after_logout() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("current_thread runtime");

        rt.block_on(async {
            let (mut net, evt_rx, wakes) = test_net();
            let gen0 = net.current_gen();

            // Simulate a hung REST call that never resolves until notified.
            let gate = Arc::new(tokio::sync::Notify::new());
            let gate_task = gate.clone();
            let slow_cancelled = Arc::new(AtomicBool::new(false));
            struct DropFlag(Arc<AtomicBool>);
            impl Drop for DropFlag {
                fn drop(&mut self) {
                    self.0.store(true, Ordering::SeqCst);
                }
            }
            let flag = DropFlag(slow_cancelled.clone());
            let active_gen = net.active_gen.clone();
            let evt = net.evt.clone();
            let wake = net.wake.clone();
            net.spawn_rest(async move {
                let _guard = flag;
                gate_task.notified().await;
                emit_if_gen(
                    &evt,
                    &wake,
                    &active_gen,
                    gen0,
                    UiEvent::Notice("stale-slow".into()),
                );
            });

            // A concurrent fast REST task must complete immediately without waiting.
            let active_gen_fast = net.active_gen.clone();
            let evt_fast = net.evt.clone();
            let wake_fast = net.wake.clone();
            net.spawn_rest(async move {
                emit_if_gen(
                    &evt_fast,
                    &wake_fast,
                    &active_gen_fast,
                    gen0,
                    UiEvent::Notice("fast-ok".into()),
                );
            });

            tokio::task::yield_now().await;
            match evt_rx.try_recv() {
                Ok(UiEvent::Notice(msg)) => assert_eq!(msg, "fast-ok"),
                other => panic!("expected fast REST response immediately, got {other:?}"),
            }
            assert_eq!(wakes.load(Ordering::SeqCst), 1);

            // Logout advances session_gen and aborts in-flight REST tasks.
            net.logout();
            assert!(net.current_gen() > gen0);
            tokio::task::yield_now().await;
            assert!(slow_cancelled.load(Ordering::SeqCst));

            // Even if a task from gen0 finished right before abort and tries to emit,
            // emit_if_gen discards the stale response without waking the UI.
            gate.notify_waiters();
            emit_if_gen(
                &net.evt,
                &net.wake,
                &net.active_gen,
                gen0,
                UiEvent::Notice("stale-late".into()),
            );
            assert!(evt_rx.try_recv().is_err());
            assert_eq!(wakes.load(Ordering::SeqCst), 1);
        });
    }

    #[test]
    fn voice_state_update_disconnect_clears_voice_server() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("current_thread runtime");

        rt.block_on(async {
            let (mut net, evt_rx, _) = test_net();
            net.me = Some(models::User {
                id: Id(42),
                username: "me".into(),
                ..Default::default()
            });
            net.pending_voice = Some((Some(Id(10)), Id(20)));
            net.voice_state = Some(VoiceState {
                guild_id: Some(Id(10)),
                channel_id: Some(Id(20)),
                user_id: Id(42),
                session_id: "sess-1".into(),
                ..Default::default()
            });
            net.voice_server = Some(VoiceServerUpdate {
                token: "voice-token".into(),
                guild_id: Some(Id(10)),
                channel_id: None,
                endpoint: Some("voice.discord.gg:443".into()),
            });

            // Another user disconnecting must not clear our voice server state.
            net.gateway_event(Event::VoiceStateUpdate(VoiceState {
                guild_id: Some(Id(10)),
                channel_id: None,
                user_id: Id(99),
                session_id: "other".into(),
                ..Default::default()
            }));
            assert!(net.voice_server.is_some());
            assert!(net.voice_state.is_some());
            assert!(net.pending_voice.is_some());

            // Our own VoiceStateUpdate with channel_id: None clears voice_server & state.
            net.gateway_event(Event::VoiceStateUpdate(VoiceState {
                guild_id: Some(Id(10)),
                channel_id: None,
                user_id: Id(42),
                session_id: "sess-1".into(),
                ..Default::default()
            }));
            assert!(net.voice_server.is_none());
            assert!(net.voice_state.is_none());
            assert!(net.pending_voice.is_none());
            assert!(evt_rx.try_recv().is_ok());
        });
    }

    #[test]
    fn login_resets_prior_voice_auth_mfa_and_qr_state() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("current_thread runtime");

        rt.block_on(async {
            let (mut net, evt_rx, _) = test_net();
            let gen0 = net.current_gen();

            net.me = Some(models::User {
                id: Id(1),
                username: "old".into(),
                ..Default::default()
            });
            net.guilds_loaded = true;
            net.pending_voice = Some((Some(Id(10)), Id(20)));
            net.voice_state = Some(VoiceState {
                guild_id: Some(Id(10)),
                channel_id: Some(Id(20)),
                user_id: Id(1),
                session_id: "old-sess".into(),
                ..Default::default()
            });
            net.voice_server = Some(VoiceServerUpdate {
                token: "old-voice-tok".into(),
                guild_id: Some(Id(10)),
                channel_id: None,
                endpoint: Some("old.voice.gg".into()),
            });
            net.auth = Some(AuthClient::new().expect("auth client"));
            net.mfa_ticket = Some("old-mfa-ticket".into());
            let (qr_tx, qr_rx) = tmpsc::unbounded_channel::<QrMsg>();
            net.qr_rx = Some(qr_rx);
            net.qr_task = Some(tokio::spawn(async move {
                let _tx = qr_tx;
                std::future::pending::<()>().await;
            }));

            // Logging in without a prior Logout must wipe all leftover state
            // immediately and advance session_gen (even if the new token is invalid).
            net.login(String::new());

            assert!(net.current_gen() > gen0);
            assert!(net.me.is_none());
            assert!(net.rest.is_none());
            assert!(!net.guilds_loaded);
            assert!(net.pending_voice.is_none());
            assert!(net.voice_state.is_none());
            assert!(net.voice_server.is_none());
            assert!(net.auth.is_none());
            assert!(net.mfa_ticket.is_none());
            assert!(net.qr_rx.is_none());
            assert!(net.qr_task.is_none());

            // Empty token emits LoginFailed synchronously after resetting state.
            assert!(matches!(evt_rx.try_recv(), Ok(UiEvent::LoginFailed(_))));
        });
    }

    #[test]
    fn browser_session_abort_cleanup_is_non_blocking() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("current_thread runtime");

        let runtime_thread = std::thread::current().id();
        let (drop_tx, drop_rx) = mpsc::channel();

        struct SlowDrop {
            delay: Duration,
            tx: mpsc::Sender<std::thread::ThreadId>,
        }
        impl Drop for SlowDrop {
            fn drop(&mut self) {
                std::thread::sleep(self.delay);
                let _ = self.tx.send(std::thread::current().id());
            }
        }

        rt.block_on(async move {
            let task = tokio::spawn(async move {
                let _guard = BlockingDrop::new(SlowDrop {
                    delay: Duration::from_millis(300),
                    tx: drop_tx,
                });
                std::future::pending::<()>().await;
            });

            // Let the spawned task enter pending() so _guard is live on its stack.
            tokio::task::yield_now().await;

            let started = Instant::now();
            task.abort();
            tokio::task::yield_now().await;
            let elapsed = started.elapsed();

            assert!(
                elapsed < Duration::from_millis(100),
                "aborting task with slow BlockingDrop blocked runtime for {elapsed:?}"
            );

            let dropped_thread = drop_rx
                .recv_timeout(Duration::from_secs(2))
                .expect("BlockingDrop must complete on blocking pool");
            assert_ne!(
                dropped_thread, runtime_thread,
                "BlockingDrop ran on the single-threaded tokio runtime"
            );
        });
    }

    #[test]
    fn sort_guilds_orders_case_insensitively() {
        let mut guilds = vec![
            models::Guild {
                id: Id(1),
                name: "zebra".into(),
                ..Default::default()
            },
            models::Guild {
                id: Id(2),
                name: "Alpha".into(),
                ..Default::default()
            },
            models::Guild {
                id: Id(3),
                name: "beta".into(),
                ..Default::default()
            },
        ];
        sort_guilds(&mut guilds);
        let names: Vec<&str> = guilds.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, vec!["Alpha", "beta", "zebra"]);
    }
}
