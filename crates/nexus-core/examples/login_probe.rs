//! Diagnostic: send one password login and print the parsed outcome.
//!
//! Uses obviously wrong credentials, so the expected answer is either a captcha
//! demand or `INVALID_LOGIN` — both prove the request shape is accepted.
//!
//!     cargo run -p nexus-core --example login_probe

use nexus_core::auth::{AuthClient, LoginOutcome};

fn main() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    runtime.block_on(async {
        let mut auth = AuthClient::new().expect("client");
        let login = "nexus-selftest-does-not-exist@example.invalid";
        let password = "not-a-real-password-9f3a";
        match auth.login(login, password, None).await {
            Ok(outcome) => {
                println!("request accepted by /auth/login");
                match &outcome {
                    LoginOutcome::Rejected { code, message } => {
                        println!("outcome: rejected ({code}): {message}")
                    }
                    LoginOutcome::Captcha(c) => {
                        println!(
                            "outcome: captcha demanded by {} (sitekey {})",
                            c.service, c.sitekey
                        )
                    }
                    LoginOutcome::Verification { message } => {
                        println!("outcome: verification required: {message}")
                    }
                    LoginOutcome::RateLimited { retry_after_ms } => {
                        println!("outcome: rate limited for {retry_after_ms} ms")
                    }
                    other => println!("outcome: {other:?}"),
                }
            }
            Err(e) => println!("request failed: {e}"),
        }
    });
}
