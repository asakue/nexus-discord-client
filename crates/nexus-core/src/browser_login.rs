//! Browser-assisted sign-in.
//!
//! Discord rate-limits and captcha-gates the login endpoints for unfamiliar IPs,
//! and an hCaptcha can only be solved by a human in a browser. So instead of
//! fighting the captcha we open the real Discord login page in a local browser,
//! let the person sign in there (captcha and all), and read the session token
//! back out of the page.
//!
//! This is the same trust model as the official client: the token is issued to
//! the browser session, we just collect it.

use crate::error::{Error, Result};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use tracing::{debug, info};

/// A browser process we started for the login and will close afterwards.
pub struct BrowserSession {
    child: Option<Child>,
    port: u16,
    profile: PathBuf,
    ws_url: Option<String>,
    port_registered: bool,
}

fn browser_candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(path) = std::env::var("NEXUS_BROWSER") {
        out.push(PathBuf::from(path));
    }
    let pf = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".into());
    let pf86 =
        std::env::var("ProgramFiles(x86)").unwrap_or_else(|_| r"C:\Program Files (x86)".into());
    let local = std::env::var("LOCALAPPDATA").unwrap_or_default();

    // Edge first: it ships with Windows, so it is the one that is always there.
    let relatives = [
        (r"Microsoft/Edge/Application/msedge.exe", &pf86),
        (r"Microsoft/Edge/Application/msedge.exe", &pf),
        (r"Google/Chrome/Application/chrome.exe", &pf),
        (r"Google/Chrome/Application/chrome.exe", &pf86),
        (r"BraveSoftware/Brave-Browser/Application/brave.exe", &pf),
        (r"BraveSoftware/Brave-Browser/Application/brave.exe", &pf86),
    ];
    for (rel, base) in relatives {
        if !base.is_empty() {
            out.push(PathBuf::from(base).join(rel));
        }
    }
    if !local.is_empty() {
        out.push(PathBuf::from(&local).join(r"Google/Chrome/Application/chrome.exe"));
        out.push(PathBuf::from(&local).join("BraveSoftware/Brave-Browser/Application/brave.exe"));
    }
    #[cfg(not(target_os = "windows"))]
    {
        for exe in [
            "google-chrome",
            "chromium",
            "microsoft-edge",
            "brave-browser",
        ] {
            out.push(PathBuf::from(exe));
        }
    }
    out
}

impl BrowserSession {
    /// Launch a browser on Discord's login page with a throwaway profile and a
    /// debugging port, so we can read the page back.
    pub fn open() -> Result<Self> {
        let executable = browser_candidates()
            .into_iter()
            .find(|path| path.exists())
            .or_else(|| {
                // Fall back to the PATH.
                browser_candidates().into_iter().find(|path| {
                    path.components().count() == 1
                        && Command::new(path)
                            .arg("--version")
                            .stdout(Stdio::null())
                            .stderr(Stdio::null())
                            .status()
                            .map(|s| s.success())
                            .unwrap_or(false)
                })
            })
            .ok_or_else(|| {
                Error::Other(
                    "no Chromium-based browser found; set NEXUS_BROWSER to its path".into(),
                )
            })?;

        let port = 9333 + (std::process::id() % 200) as u16;
        let profile = std::env::temp_dir().join(format!("nexus-login-{}", std::process::id()));
        std::fs::create_dir_all(&profile)?;

        let child = Command::new(&executable)
            .arg(format!("--remote-debugging-port={port}"))
            .arg(format!("--user-data-dir={}", profile.display()))
            .arg("--no-first-run")
            .arg("--no-default-browser-check")
            .arg("--disable-features=Translate")
            .arg("--new-window")
            .arg("https://discord.com/login")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| Error::Other(format!("could not start {}: {e}", executable.display())))?;

        info!(browser = %executable.display(), port, "browser login started");
        let mut session = BrowserSession {
            child: Some(child),
            port,
            profile,
            ws_url: None,
            port_registered: false,
        };
        session.register_port();
        Ok(session)
    }

    /// Where we remember the debug port we opened, so a later run (or the same
    /// run after the window was closed) can still find the tab.
    fn registry_dir() -> PathBuf {
        std::env::temp_dir().join("nexus-auth-ports")
    }

    fn port_file_path(port: u16) -> PathBuf {
        Self::registry_dir().join(port.to_string())
    }

    fn register_port(&mut self) {
        if self.port_registered {
            return;
        }
        let dir = Self::registry_dir();
        if std::fs::create_dir_all(&dir).is_ok()
            && std::fs::write(
                Self::port_file_path(self.port),
                format!("{}:{}", std::process::id(), self.profile.display()),
            )
            .is_ok()
        {
            self.port_registered = true;
        }
    }

    fn forget_port(&mut self) {
        if self.port_registered {
            let _ = std::fs::remove_file(Self::port_file_path(self.port));
            self.port_registered = false;
        }
    }

    /// Ports of every browser we have opened before, newest first.
    fn known_ports_for(primary_port: u16) -> Vec<u16> {
        let mut ports = vec![primary_port];
        if let Ok(entries) = std::fs::read_dir(Self::registry_dir()) {
            for entry in entries.flatten() {
                if let Ok(port) = entry.file_name().to_string_lossy().parse::<u16>() {
                    if !ports.contains(&port) {
                        ports.push(port);
                    }
                }
            }
        }
        ports
    }

    fn known_ports(&self) -> Vec<u16> {
        Self::known_ports_for(self.port)
    }

    /// Ask a browser for the debugging endpoint of its Discord tab.
    fn find_target_on(&self, port: u16, timeout_ms: u64) -> Option<String> {
        cdp_target(port, timeout_ms)
    }

    fn find_target(&mut self) -> Option<String> {
        let ports = self.known_ports();
        for port in ports {
            if let Some(url) = self.find_target_on(port, 400) {
                self.ws_url = Some(url.clone());
                if port != self.port {
                    info!(port, "using a browser window opened earlier");
                }
                return Some(url);
            }
        }
        None
    }

    /// True once the Discord tab is reachable over CDP.
    pub fn page_ready(&mut self) -> bool {
        if self.ws_url.is_some() {
            return true;
        }
        let found = self.find_target();
        self.ws_url = found.clone();
        found.is_some()
    }

    /// Poll until a page hands us a token (i.e. the person finished signing in).
    pub async fn wait_for_token(&mut self, timeout: Duration) -> Result<String> {
        let deadline = Instant::now() + timeout;
        self.register_port();
        let mut connected = false;

        while Instant::now() < deadline {
            if let Some(child) = self.child.as_mut() {
                if matches!(child.try_wait(), Ok(Some(_))) {
                    self.forget_port();
                    return Err(Error::GatewayClosed("browser window was closed".into()));
                }
            }

            let primary_port = self.port;
            let ports = tokio::task::spawn_blocking(move || Self::known_ports_for(primary_port))
                .await
                .unwrap_or_else(|_| vec![primary_port]);
            for port in ports {
                let target = tokio::task::spawn_blocking(move || cdp_target(port, 300))
                    .await
                    .ok()
                    .flatten();
                let Some(url) = target else {
                    continue;
                };
                if !connected {
                    connected = true;
                    info!(port, "reading the Discord tab over CDP");
                }
                match self.query_token(&url).await {
                    Ok(Some(token)) if token.len() > 20 => {
                        self.forget_port();
                        info!("browser handed over a session token");
                        return Ok(token);
                    }
                    Ok(_) => {}
                    Err(e) => debug!(%e, "token query failed, will retry"),
                }
            }
            tokio::time::sleep(Duration::from_millis(700)).await;
        }
        Err(Error::Timeout("browser login"))
    }

    /// Close the browser session asynchronously without blocking the caller's thread.
    pub async fn close(mut self) {
        let (child, profile, port_file) = self.take_cleanup_parts();
        let _ = tokio::task::spawn_blocking(move || {
            cleanup_session_blocking(child, profile, port_file);
        })
        .await;
    }

    fn take_cleanup_parts(&mut self) -> (Option<Child>, PathBuf, Option<PathBuf>) {
        let mut child = self.child.take();
        if let Some(c) = child.as_mut() {
            let _ = c.kill();
        }
        let profile = std::mem::take(&mut self.profile);
        let port_file = if self.port_registered {
            self.port_registered = false;
            Some(Self::port_file_path(self.port))
        } else {
            None
        };
        (child, profile, port_file)
    }

    async fn query_token(&self, ws_url: &str) -> Result<Option<String>> {
        // Discord's web client keeps the session in localStorage under `token`.
        // Newer builds may not, so fall back to asking its own store module.
        // What the page exposes, in order of cheapness:
        // 1. localStorage — present in most builds, absent in the storage
        //    -partitioned context Discord sometimes uses.
        // 2. Discord's own store module: `getToken()` is a *Promise* in current
        //    builds and the chunk id must be unique, otherwise webpack ignores
        //    the push and the module list comes back empty.
        let candidates = [
            r#"(()=>{try{const l=window.localStorage;const t=l&&(l.getItem('token')||l.getItem('access_token')||l.getItem('auth_token'));return JSON.stringify({t:(typeof t==='string'&&t.length>20)?t:null})}catch(e){return JSON.stringify({t:null})}})()"#,
            r#"(async()=>{let m=[];try{webpackChunkdiscord_app.push([[Math.random().toString(36).slice(2)],{},e=>{for(const k in e.c)m.push(e.c[k])}])}catch(err){return JSON.stringify({t:null})}
for(const mod of m){const x=mod&&mod.exports;for(const cand of [x,x&&x.default]){try{const f=cand&&cand.getToken;if(typeof f==='function'){const t=await f.call(cand);if(typeof t==='string'&&t.length>20)return JSON.stringify({t})}}catch(err){}}}
return JSON.stringify({t:null})})()"#,
        ];

        for expression in candidates {
            if let Some(token) = self.evaluate(ws_url, expression).await? {
                return Ok(Some(token));
            }
        }
        Ok(None)
    }

    /// Run one expression in the page and pull `t` (the token) out of the answer.
    async fn evaluate(&self, ws_url: &str, expression: &str) -> Result<Option<String>> {
        use futures_util::{SinkExt, StreamExt};
        let (mut ws, _) = tokio_tungstenite::connect_async(ws_url)
            .await
            .map_err(|e| Error::Ws(e.to_string()))?;

        ws.send(tokio_tungstenite::tungstenite::Message::Text(
            json!({
                "id": 1,
                "method": "Runtime.evaluate",
                "params": {
                    "expression": expression,
                    "returnByValue": true,
                    "awaitPromise": true,
                }
            })
            .to_string(),
        ))
        .await
        .map_err(|e| Error::Ws(e.to_string()))?;

        let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
        while let Ok(Some(frame)) = tokio::time::timeout_at(deadline, ws.next()).await {
            let frame = frame.map_err(|e| Error::Ws(e.to_string()))?;
            let text = match frame {
                tokio_tungstenite::tungstenite::Message::Text(t) => t.as_str().to_string(),
                tokio_tungstenite::tungstenite::Message::Binary(b) => {
                    String::from_utf8_lossy(&b).to_string()
                }
                _ => continue,
            };
            let payload: Value = serde_json::from_str(&text)?;
            if payload.get("id").and_then(|v| v.as_i64()) != Some(1) {
                continue;
            }
            let raw = payload
                .pointer("/result/result/value")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let parsed: Value = serde_json::from_str(raw).unwrap_or(Value::Null);
            return Ok(match parsed.get("t").and_then(|v| v.as_str()) {
                Some(token) if !token.is_empty() => Some(token.to_string()),
                _ => None,
            });
        }
        Ok(None)
    }
}

fn cleanup_session_blocking(child: Option<Child>, profile: PathBuf, port_file: Option<PathBuf>) {
    if let Some(path) = port_file {
        let _ = std::fs::remove_file(path);
    }
    if let Some(mut child) = child {
        let _ = child.wait();
    }
    if !profile.as_os_str().is_empty() {
        // Chrome keeps a lock in the profile; give it a moment, then clean up.
        for _ in 0..5 {
            if std::fs::remove_dir_all(&profile).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

impl Drop for BrowserSession {
    fn drop(&mut self) {
        let (child, profile, port_file) = self.take_cleanup_parts();
        if child.is_none() && profile.as_os_str().is_empty() && port_file.is_none() {
            return;
        }
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn_blocking(move || cleanup_session_blocking(child, profile, port_file));
        } else {
            let _ = std::thread::Builder::new()
                .name("nexus-browser-cleanup".into())
                .spawn(move || cleanup_session_blocking(child, profile, port_file));
        }
    }
}

fn read_chunked_body<R: std::io::BufRead>(reader: &mut R, max_bytes: usize) -> Option<Vec<u8>> {
    let mut body = Vec::new();
    loop {
        let mut size_line = String::new();
        let read = reader.read_line(&mut size_line).ok()?;
        if read == 0 {
            return None;
        }
        let hex_part = size_line.split(';').next().unwrap_or("").trim();
        let chunk_len = usize::from_str_radix(hex_part, 16).ok()?;
        if chunk_len == 0 {
            // Drain optional trailing CRLF / trailer lines cleanly.
            let mut trailer = String::new();
            let _ = reader.read_line(&mut trailer);
            return Some(body);
        }
        if body.len().saturating_add(chunk_len) > max_bytes {
            return None;
        }
        let start = body.len();
        body.resize(start + chunk_len, 0);
        reader.read_exact(&mut body[start..]).ok()?;

        // Consume chunk-terminating CRLF (or LF).
        let mut crlf = [0u8; 1];
        reader.read_exact(&mut crlf).ok()?;
        if crlf[0] == b'\r' {
            let mut lf = [0u8; 1];
            reader.read_exact(&mut lf).ok()?;
            if lf[0] != b'\n' {
                return None;
            }
        } else if crlf[0] != b'\n' {
            return None;
        }
    }
}

/// Minimal blocking GET. Reads `Content-Length`, chunked, or EOF-delimited bodies
/// with a strict size cap, without hanging on keep-alive CDP connections.
fn ureq_get_timeout(url: &str, timeout_ms: u64) -> Option<String> {
    use std::io::{BufRead, BufReader, Read, Write as _};
    use std::net::ToSocketAddrs;
    const MAX_CDP_BODY: usize = 2 * 1024 * 1024;
    let addr = url.trim_start_matches("http://");
    let (host, path) = addr.split_once('/')?;
    let budget = Duration::from_millis(timeout_ms.max(50));
    let sock_addr = host.to_socket_addrs().ok()?.next()?;
    let stream = std::net::TcpStream::connect_timeout(&sock_addr, budget).ok()?;
    stream.set_read_timeout(Some(budget)).ok()?;
    stream.set_write_timeout(Some(budget)).ok()?;

    let mut stream = stream;
    let eol = "\r\n";
    let request = format!(
        "GET /{path} HTTP/1.1{eol}Host: {host}{eol}Accept: application/json{eol}Connection: close{eol}{eol}"
    );
    stream.write_all(request.as_bytes()).ok()?;

    let mut reader = BufReader::new(stream);
    let mut content_length: Option<usize> = None;
    let mut is_chunked = false;
    loop {
        let mut line = String::new();
        let read = reader.read_line(&mut line).ok()?;
        if read == 0 {
            return None;
        }
        if line.trim().is_empty() {
            break;
        }
        if let Some((key, value)) = line.split_once(':') {
            if key.eq_ignore_ascii_case("content-length") {
                content_length = value.trim().parse::<usize>().ok();
            } else if key.eq_ignore_ascii_case("transfer-encoding")
                && value.to_ascii_lowercase().contains("chunked")
            {
                is_chunked = true;
            }
        }
    }

    let body = if is_chunked {
        read_chunked_body(&mut reader, MAX_CDP_BODY)?
    } else if let Some(len) = content_length {
        if len > MAX_CDP_BODY {
            return None;
        }
        let mut buf = vec![0u8; len];
        reader.read_exact(&mut buf).ok()?;
        buf
    } else {
        let mut buf = Vec::new();
        reader
            .take((MAX_CDP_BODY + 1) as u64)
            .read_to_end(&mut buf)
            .ok()?;
        if buf.len() > MAX_CDP_BODY {
            return None;
        }
        buf
    };
    Some(String::from_utf8_lossy(&body).to_string())
}

/// Ask one CDP port for the websocket url of its Discord tab.
fn cdp_target(port: u16, timeout_ms: u64) -> Option<String> {
    let body = ureq_get_timeout(&format!("http://127.0.0.1:{port}/json/list"), timeout_ms)?;
    let targets: Value = serde_json::from_str(&body).ok()?;
    targets
        .as_array()?
        .iter()
        .find(|t| {
            t.get("type").and_then(|v| v.as_str()) == Some("page")
                && t.get("url")
                    .and_then(|v| v.as_str())
                    .map(|u| u.contains("discord.com"))
                    .unwrap_or(false)
        })
        .and_then(|t| t.get("webSocketDebuggerUrl")?.as_str().map(str::to_string))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_a_browser_or_fails_cleanly() {
        // On CI there may be none; either way the path list must be built.
        let candidates = browser_candidates();
        assert!(candidates.len() >= 4);
    }

    #[test]
    fn http_get_helper_parses_a_json_body() {
        // Against a port that is almost certainly closed this must not panic.
        assert!(ureq_get_timeout("http://127.0.0.1:1/json/list", 200).is_none());
    }

    #[test]
    fn http_get_helper_handles_content_length_chunked_and_eof_responses() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        fn serve_once(response: Vec<u8>) -> u16 {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            std::thread::spawn(move || {
                if let Ok((mut stream, _)) = listener.accept() {
                    let mut req = [0u8; 512];
                    let _ = stream.read(&mut req);
                    let _ = stream.write_all(&response);
                    let _ = stream.flush();
                }
            });
            port
        }

        // 1. Content-Length
        let json_body = r#"[{"type":"page","url":"https://discord.com/app","webSocketDebuggerUrl":"ws://127.0.0.1/1"}]"#;
        let p1 = serve_once(
            format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                json_body.len(),
                json_body
            )
            .into_bytes(),
        );
        assert_eq!(
            ureq_get_timeout(&format!("http://127.0.0.1:{p1}/json/list"), 500).as_deref(),
            Some(json_body)
        );

        // 2. Transfer-Encoding: chunked
        let part1 = &json_body[..20];
        let part2 = &json_body[20..];
        let chunked = format!(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{}\r\n{:x}\r\n{}\r\n0\r\n\r\n",
            part1.len(),
            part1,
            part2.len(),
            part2
        );
        let p2 = serve_once(chunked.into_bytes());
        assert_eq!(
            ureq_get_timeout(&format!("http://127.0.0.1:{p2}/json/list"), 500).as_deref(),
            Some(json_body)
        );

        // 3. Connection: close with EOF (no Content-Length)
        let eof_resp = format!("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{json_body}");
        let p3 = serve_once(eof_resp.into_bytes());
        assert_eq!(
            ureq_get_timeout(&format!("http://127.0.0.1:{p3}/json/list"), 500).as_deref(),
            Some(json_body)
        );

        // 4. Oversized Content-Length rejected cleanly
        let p4 = serve_once(b"HTTP/1.1 200 OK\r\nContent-Length: 99999999\r\n\r\n".to_vec());
        assert!(ureq_get_timeout(&format!("http://127.0.0.1:{p4}/json/list"), 500).is_none());
    }

    #[test]
    fn register_port_writes_only_once_per_session() {
        let port = 59_100 + (std::process::id() % 400) as u16;
        let profile = std::env::temp_dir().join(format!("nexus-test-reg-{}", std::process::id()));
        let mut session = BrowserSession {
            child: None,
            port,
            profile,
            ws_url: None,
            port_registered: false,
        };
        session.register_port();
        assert!(session.port_registered);
        let port_file = BrowserSession::port_file_path(port);
        assert!(port_file.exists());

        // Overwrite with sentinel; second register_port() must be a no-op and leave sentinel intact.
        std::fs::write(&port_file, b"sentinel").unwrap();
        session.register_port();
        assert_eq!(std::fs::read(&port_file).unwrap(), b"sentinel");

        session.forget_port();
        assert!(!session.port_registered);
        assert!(!port_file.exists());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn browser_session_drop_does_not_block_tokio_runtime() {
        let profile = std::env::temp_dir().join(format!(
            "nexus-test-drop-{}-{}",
            std::process::id(),
            rand::random::<u32>()
        ));
        std::fs::create_dir_all(&profile).unwrap();
        // Hold an open file handle inside profile on Windows so initial remove_dir_all fails and retries!
        let lock_file_path = profile.join("LOCK");
        let lock_file = std::fs::File::create(&lock_file_path).unwrap();

        let session = BrowserSession {
            child: None,
            port: 59_999,
            profile: profile.clone(),
            ws_url: None,
            port_registered: false,
        };

        let started = Instant::now();
        drop(session);
        let drop_elapsed = started.elapsed();

        assert!(
            drop_elapsed < Duration::from_millis(100),
            "Drop blocked tokio runtime for {drop_elapsed:?}"
        );

        drop(lock_file);
        // Clean up test directory once lock is released.
        for _ in 0..10 {
            if std::fs::remove_dir_all(&profile).is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let _ = std::fs::remove_dir_all(&profile);
    }
}
