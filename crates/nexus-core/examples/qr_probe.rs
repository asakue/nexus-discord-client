//! Diagnostic: run the remote-auth (QR) handshake and print the code URL.
//!
//! This exercises the real protocol against Discord: RSA key exchange, nonce
//! proof and `pending_remote_init`. It stops before anyone scans the code, so it
//! needs no account.
//!
//!     cargo run -p nexus-core --example qr_probe

use nexus_core::auth::{QrEvent, QrSession};
use std::time::Duration;

fn main() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    runtime.block_on(async {
        println!("connecting to the remote-auth gateway...");
        let mut session = match QrSession::connect().await {
            Ok(session) => session,
            Err(e) => {
                println!("could not connect: {e}");
                return;
            }
        };
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            if tokio::time::Instant::now() > deadline {
                println!("gave up after 30s");
                break;
            }
            match session.poll().await {
                Ok(QrEvent::ShowCode { url, fingerprint }) => {
                    println!("handshake OK");
                    println!("qr url:      {url}");
                    println!("fingerprint: {fingerprint}");
                    println!("(not scanning anything, cancelling)");
                    session.cancel().await;
                    break;
                }
                Ok(QrEvent::Pending) => {}
                Ok(other) => println!("event: {other:?}"),
                Err(e) => {
                    println!("handshake failed: {e}");
                    break;
                }
            }
        }
    });
}
