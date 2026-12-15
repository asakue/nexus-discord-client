//! Diagnostic: open the browser login helper and report what it sees.
//!
//! Needs a Chromium-based browser. With nobody signing in it will simply time
//! out, which still proves the launch + CDP plumbing works.
//!
//!     cargo run -p nexus-core --example browser_probe

use nexus_core::browser_login::BrowserSession;
use std::time::Duration;

fn main() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    runtime.block_on(async {
        let mut session = match BrowserSession::open() {
            Ok(session) => session,
            Err(e) => {
                println!("could not open a browser: {e}");
                return;
            }
        };
        println!("browser opened on https://discord.com/login");
        let mut ready = false;
        for _ in 0..60 {
            if session.page_ready() {
                ready = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        println!("discord tab reachable over CDP: {ready}");
        match session.wait_for_token(Duration::from_secs(40)).await {
            Ok(token) => println!("got a token: {}...", &token[..token.len().min(12)]),
            Err(e) => println!("no token (as expected without signing in): {e}"),
        }
    });
}
