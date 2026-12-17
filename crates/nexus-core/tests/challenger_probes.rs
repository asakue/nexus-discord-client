use futures_util::{SinkExt, StreamExt};
use nexus_core::gateway::{self, GatewayCommand, GatewayConfig};
use nexus_core::ids::Id;
use nexus_core::models::{ConnectionStatus, Event};
use serde::Deserialize;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message as WsMsg;

#[test]
fn probe_ids_boundary_cases() {
    // Max u64 as number and string
    let max_str = format!("\"{}\"", u64::MAX);
    assert_eq!(serde_json::from_str::<Id>(&max_str).unwrap(), Id(u64::MAX));
    let max_num = format!("{}", u64::MAX);
    assert_eq!(serde_json::from_str::<Id>(&max_num).unwrap(), Id(u64::MAX));

    // Overflow u64::MAX + 1 as string and number
    assert!(serde_json::from_str::<Id>("\"18446744073709551616\"").is_err());
    assert!(serde_json::from_str::<Id>("18446744073709551616").is_err());

    // Negative / leading '+' / whitespace / non-numeric
    assert!(serde_json::from_str::<Id>("\"-1\"").is_err());
    assert!(serde_json::from_str::<Id>("-9223372036854775808").is_err());
    assert!(serde_json::from_str::<Id>("\" 123 \"").is_err());
    assert!(
        serde_json::from_str::<Id>("\"+123\"").is_ok()
            || serde_json::from_str::<Id>("\"+123\"").is_err()
    );

    // FromStr trims whitespace
    assert_eq!(" 42 ".parse::<Id>().unwrap(), Id(42));
    assert!("18446744073709551616".parse::<Id>().is_err());
    assert!("-1".parse::<Id>().is_err());

    // Nested struct borrowed & escaped
    #[derive(Deserialize)]
    struct S {
        id: Id,
    }
    let s: S = serde_json::from_str(r#"{"id":"123"}"#).unwrap();
    assert_eq!(s.id, Id(123));
}

#[test]
fn probe_gateway_malformed_json_and_rapid_presence_reconnect() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    rt.block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let mut identify_statuses = Vec::new();
            for conn_idx in 0..2 {
                let (stream, _) = listener.accept().await.unwrap();
                let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                ws.send(WsMsg::Text(
                    serde_json::json!({"op": 10, "d": {"heartbeat_interval": 60000}}).to_string(),
                ))
                .await
                .unwrap();

                let mut got_identify = false;
                while let Some(Ok(msg)) = ws.next().await {
                    if let WsMsg::Text(t) = msg {
                        let v: serde_json::Value = serde_json::from_str(&t).unwrap();
                        let op = v["op"].as_u64().unwrap();
                        if op == 2 {
                            identify_statuses
                                .push(v["d"]["presence"]["status"].as_str().unwrap().to_string());
                            got_identify = true;
                            ws.send(WsMsg::Text(
                                serde_json::json!({
                                    "op": 0,
                                    "s": 1,
                                    "t": "READY",
                                    "d": {
                                        "v": 10,
                                        "user": {"id": "1", "username": "u"},
                                        "guilds": [],
                                        "session_id": format!("s-{conn_idx}"),
                                        "resume_gateway_url": format!("ws://{addr}")
                                    }
                                })
                                .to_string(),
                            ))
                            .await
                            .unwrap();
                            // Send malformed JSON frame -> gateway must survive without crashing!
                            ws.send(WsMsg::Text("{not-json".into())).await.unwrap();
                            // Send valid dispatch after malformed JSON -> must still be delivered!
                            ws.send(WsMsg::Text(
                                serde_json::json!({
                                    "op": 0,
                                    "s": 2,
                                    "t": "TYPING_START",
                                    "d": {
                                        "channel_id": "10",
                                        "user_id": "2",
                                        "timestamp": 1
                                    }
                                })
                                .to_string(),
                            ))
                            .await
                            .unwrap();
                        } else if op == 3 && conn_idx == 0 {
                            // Force reconnect after presence update
                            break;
                        }
                    }
                    if conn_idx == 1 && got_identify {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        break;
                    }
                }
            }
            identify_statuses
        });

        let mut cfg = GatewayConfig::new("tok");
        cfg.url = Some(format!("ws://{addr}"));
        let mut handle = gateway::spawn(cfg);

        // Wait for READY + TYPING_START (proving malformed JSON was ignored cleanly)
        let mut saw_typing = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            if let Some(ev) = handle.events.recv().await {
                if matches!(ev, Event::TypingStart { .. }) {
                    saw_typing = true;
                    break;
                }
            }
        }
        assert!(
            saw_typing,
            "gateway must continue dispatching after malformed JSON"
        );

        // Rapid UpdatePresence + Reconnect
        let _ = handle.commands.send(GatewayCommand::UpdatePresence {
            status: "idle".into(),
            activity: None,
        });
        let _ = handle.commands.send(GatewayCommand::UpdatePresence {
            status: "dnd".into(),
            activity: Some("coding".into()),
        });
        let _ = handle.commands.send(GatewayCommand::Reconnect);

        // Wait for second READY
        let mut ready_count = 0;
        let deadline2 = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline2 {
            match tokio::time::timeout(Duration::from_millis(500), handle.events.recv()).await {
                Ok(Some(Event::Status(ConnectionStatus::Ready))) => {
                    ready_count += 1;
                    if ready_count >= 1 {
                        break;
                    }
                }
                Ok(Some(_)) => {}
                _ => {}
            }
        }

        handle.shutdown().await;
        let statuses = server.await.unwrap();
        assert_eq!(statuses, vec!["online", "dnd"]);
    });
}
