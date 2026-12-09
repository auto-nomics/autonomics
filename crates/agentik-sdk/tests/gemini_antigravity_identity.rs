//! End-to-end check that an Antigravity-login Gemini model talks to the Code
//! Assist upstream with the Antigravity client identity (User-Agent + envelope).

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::mpsc;
use std::time::Duration;

use agentik_sdk::provider::gemini::oauth::{ANTIGRAVITY_PROJECT, antigravity_user_agent};
use agentik_sdk::wire::GeminiWire;
use agentik_sdk::{Anthropic, AuthMethod, ClientConfig, MessageCreateBuilder};

/// Serve one HTTP/1.1 request, answer a Code Assist `generateContent` body and
/// report the raw request text to the caller.
fn spawn_mock_upstream() -> (String, mpsc::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock upstream");
    let addr = listener.local_addr().expect("mock upstream address");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for _ in 0..4 {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
            let mut raw = Vec::new();
            let mut buf = [0u8; 8192];
            let mut body_len = 0usize;
            let mut header_end = None;
            loop {
                let Ok(n) = stream.read(&mut buf) else {
                    break;
                };
                if n == 0 {
                    break;
                }
                raw.extend_from_slice(&buf[..n]);
                if header_end.is_none()
                    && let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n")
                {
                    header_end = Some(pos + 4);
                    let head = String::from_utf8_lossy(&raw[..pos]).to_ascii_lowercase();
                    for line in head.lines() {
                        if let Some(v) = line.strip_prefix("content-length:") {
                            body_len = v.trim().parse().unwrap_or(0);
                        }
                    }
                }
                if header_end.is_some_and(|h| raw.len() >= h + body_len) {
                    break;
                }
            }
            let _ = tx.send(String::from_utf8_lossy(&raw).to_string());
            let body = r#"{"response":{"responseId":"r1","modelVersion":"gemini-4-neon","candidates":[{"content":{"role":"model","parts":[{"text":"OK"}]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":1,"candidatesTokenCount":1,"totalTokenCount":2}}}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
        }
    });
    (format!("http://{addr}"), rx)
}

#[tokio::test]
async fn antigravity_login_sends_antigravity_user_agent_and_envelope() {
    let (base_url, captured) = spawn_mock_upstream();
    let client = Anthropic::with_config_and_wire(
        ClientConfig::new("ya29.test", base_url).with_auth_method(AuthMethod::GeminiOAuth),
        std::sync::Arc::new(GeminiWire::antigravity(ANTIGRAVITY_PROJECT)),
    )
    .expect("client with Antigravity wire builds");

    let params = MessageCreateBuilder::new("gemini-4-neon-high", 256)
        .user("Hello")
        .build();
    let _message = client
        .messages()
        .create(params)
        .await
        .expect("mock response decodes");

    let raw = captured
        .recv_timeout(Duration::from_secs(10))
        .expect("upstream received a request");
    assert!(
        raw.starts_with("POST /v1internal:generateContent HTTP/1.1"),
        "unexpected request line in {raw}"
    );
    assert!(
        raw.contains(&format!("user-agent: {}\r\n", antigravity_user_agent())),
        "missing Antigravity User-Agent in {raw}"
    );
    assert!(
        raw.contains("authorization: Bearer ya29.test"),
        "no bearer token"
    );
    assert!(
        !raw.contains("x-goog-api-key"),
        "OAuth must not send an API key"
    );

    let body_start = raw.find("\r\n\r\n").expect("header terminator") + 4;
    let body: serde_json::Value = serde_json::from_str(&raw[body_start..]).expect("json body");
    assert_eq!(body["project"], ANTIGRAVITY_PROJECT);
    assert_eq!(body["model"], "gemini-4-neon-high");
    assert_eq!(body["userAgent"], "antigravity");
    assert_eq!(body["requestType"], "agent");
    assert!(
        body["requestId"]
            .as_str()
            .is_some_and(|id| id.starts_with("agent/") && id.ends_with("/1"))
    );
    assert_eq!(body["request"]["contents"][0]["parts"][0]["text"], "Hello");
}
