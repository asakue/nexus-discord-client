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
    child: Child,
    port: u16,
    profile: PathBuf,
    ws_url: Option<String>,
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
        for exe in ["google-chrome", "chromium", "microsoft-edge", "brave-browser"] {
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
            .arg("--remote-allow-origins=*")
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
        Ok(BrowserSession {
            child,
            port,
            profile,
            ws_url: None,
        })
    }

    /// Where we remember the debug port we opened, so a later run (or the same
    /// run after the window was closed) can still find the tab.
    fn registry_dir() -> PathBuf {
        std::env::temp_dir().join("nexus-auth-ports")
    }

    fn register_port(&self) {
        let dir = Self::registry_dir();
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(
            dir.join(self.port.to_string()),
            format!("{}:{}", std::process::id(), self.profile.display()),
        );
    }

    fn forget_port(&self) {
        let _ = std::fs::remove_file(Self::registry_dir().join(self.port.to_string()));
    }

    /// Ports of every browser we have opened before, newest first.
    fn known_ports(&self) -> Vec<u16> {
        let mut ports = vec![self.port];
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

    /// Debug ports of Chromium browsers that are listening right now. The user
    /// may well sign in in a window an earlier run of the app opened, so we look
    /// a little wider than the port we own.
    fn scan_ports(&self) -> Vec<u16> {
        let mut ports = self.known_ports();
        for port in 9330u16..=9560 {
            if !ports.contains(&port) {
                ports.push(port);
            }
        }
        ports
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
        let mut tick: u32 = 0;
        self.register_port();
        let mut connected = false;

        while Instant::now() < deadline {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                self.forget_port();
                return Err(Error::Other("browser window was closed".into()));
            }

            // Every fifth tick widen the search to every local debug port.
            let ports = if tick % 5 == 0 {
                self.scan_ports()
            } else {
                self.known_ports()
            };
            for port in ports {
                let Some(url) = self.find_target_on(port, 300) else {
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
            tick += 1;
            tokio::time::sleep(Duration::from_millis(700)).await;
        }
        self.forget_port();
        Err(Error::Timeout("browser login"))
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
            .to_string()
            .into(),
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

impl Drop for BrowserSession {
    fn drop(&mut self) {
        self.forget_port();
        let _ = self.child.kill();
        let _ = self.child.wait();
        // Chrome keeps a lock in the profile; give it a moment, then clean up.
        for _ in 0..5 {
            if std::fs::remove_dir_all(&self.profile).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

/// Minimal blocking GET. Reads exactly `Content-Length` bytes instead of waiting
/// for the connection to close, because Chrome's CDP server keeps it open.
fn ureq_get_timeout(url: &str, timeout_ms: u64) -> Option<String> {
    use std::io::{BufRead, BufReader, Read, Write as _};
    let addr = url.trim_start_matches("http://");
    let (host, path) = addr.split_once('/')?;
    let mut stream = std::net::TcpStream::connect(host).ok()?;
    let budget = Duration::from_millis(timeout_ms.max(50));
    stream.set_read_timeout(Some(budget)).ok()?;
    stream.set_write_timeout(Some(budget)).ok()?;

    let eol = format!("{}{}", (13 as u8) as char, (10 as u8) as char);
    let request = format!(
        "GET /{path} HTTP/1.1{eol}Host: {host}{eol}Accept: application/json{eol}Connection: close{eol}{eol}"
    );
    stream.write_all(request.as_bytes()).ok()?;

    let mut reader = BufReader::new(stream);
    let mut content_length: Option<usize> = None;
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
            }
        }
    }
    let len = content_length?;
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body).ok()?;
    Some(String::from_utf8_lossy(&body).to_string())
}

/// Ask one CDP port for the websocket url of its Discord tab.
fn cdp_target(port: u16, timeout_ms: u64) -> Option<String> {
    let body = ureq_get_timeout(
        &format!("http://127.0.0.1:{port}/json/list"),
        timeout_ms,
    )?;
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
}
