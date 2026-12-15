//! Diagnostic: ask a running Chromium debug port what it has in the page.
//!
//!     cargo run -p nexus-core --example cdp_probe -- 9481

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::time::Duration;

fn get(url: &str) -> Option<String> {
    use std::io::{BufRead, BufReader, Read, Write as _};
    let rest = url.trim_start_matches("http://");
    let (host, path) = rest.split_once('/')?;
    let mut stream = std::net::TcpStream::connect(host).ok()?;
    stream.set_read_timeout(Some(Duration::from_millis(1500))).ok()?;
    let eol = format!("{}{}", (13u8) as char, (10u8) as char);
    let request =
        format!("GET /{path} HTTP/1.1{eol}Host: {host}{eol}Connection: close{eol}{eol}");
    stream.write_all(request.as_bytes()).ok()?;
    let mut reader = BufReader::new(stream);
    let mut len = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        if line.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                len = v.trim().parse::<usize>().ok();
            }
        }
    }
    let mut body = vec![0u8; len?];
    reader.read_exact(&mut body).ok()?;
    Some(String::from_utf8_lossy(&body).to_string())
}

fn main() {
    let port = std::env::args().nth(1).unwrap_or_else(|| "9481".into());
    let list = get(&format!("http://127.0.0.1:{port}/json/list")).expect("no /json/list");
    let targets: Value = serde_json::from_str(&list).unwrap();
    for t in targets.as_array().unwrap() {
        println!(
            "target: type={} url={}",
            t.get("type").and_then(|v| v.as_str()).unwrap_or("?"),
            t.get("url").and_then(|v| v.as_str()).unwrap_or("?")
        );
    }
    let ws_url = targets
        .as_array()
        .unwrap()
        .iter()
        .find(|t| {
            t.get("type").and_then(|v| v.as_str()) == Some("page")
                && t.get("url")
                    .and_then(|v| v.as_str())
                    .map(|u| u.contains("discord.com"))
                    .unwrap_or(false)
        })
        .and_then(|t| t.get("webSocketDebuggerUrl")?.as_str().map(str::to_string))
        .expect("no discord tab");
    println!("ws: {ws_url}");

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async move {
        let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url).await.expect("ws");
        let expressions = [
            "1+1",
            "typeof window.localStorage",
            r#"(async()=>{let m=[];try{webpackChunkdiscord_app.push([[Math.random().toString(36).slice(2)],{},e=>{for(const k in e.c)m.push(e.c[k])}])}catch(err){return JSON.stringify({t:null})}
for(const mod of m){const x=mod&&mod.exports;for(const cand of [x,x&&x.default]){try{const f=cand&&cand.getToken;if(typeof f==='function'){const t=await f.call(cand);if(typeof t==='string'&&t.length>20)return JSON.stringify({t})}}catch(err){}}}
return JSON.stringify({t:null})})()"#,
        ];
        for (i, expression) in expressions.iter().enumerate() {
            let id = (i + 1) as i64;
            let payload = json!({
                "id": id,
                "method": "Runtime.evaluate",
                "params": { "expression": expression, "returnByValue": true, "awaitPromise": true }
            });
            ws.send(tokio_tungstenite::tungstenite::Message::Text(
                payload.to_string().into(),
            ))
            .await
            .unwrap();
            let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            while let Ok(Some(Ok(frame))) = tokio::time::timeout_at(deadline, ws.next()).await {
                let text = match frame {
                    tokio_tungstenite::tungstenite::Message::Text(t) => t.as_str().to_string(),
                    tokio_tungstenite::tungstenite::Message::Binary(b) => {
                        String::from_utf8_lossy(&b).to_string()
                    }
                    _ => continue,
                };
                let value: Value = match serde_json::from_str(&text) {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                if value.get("id").and_then(|v| v.as_i64()) != Some(id) {
                    continue;
                }
                let result = value.get("result").cloned().unwrap_or(Value::Null);
                let short = result
                    .pointer("/result/value")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
                    .or_else(|| {
                        result
                            .get("exceptionDetails")
                            .map(|e| format!("EXCEPTION: {e}"))
                    })
                    .unwrap_or_else(|| result.to_string());
                if let Some(save) = std::env::args().nth(2) {
                    if let Ok(parsed) = serde_json::from_str::<Value>(&short) {
                        if let Some(token) = parsed.get("t").and_then(|v| v.as_str()) {
                            std::fs::write(&save, token).unwrap();
                            println!("token saved to {save} (len {})", token.len());
                            return;
                        }
                    }
                }
                println!("[{i}] {} -> {}", &expression[..expression.len().min(40)], short);
                println!("    raw: {}", serde_json::to_string(&value).unwrap().chars().take(320).collect::<String>());
                break;
            }
        }
    });
}
