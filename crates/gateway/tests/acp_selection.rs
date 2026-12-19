//! Selection turns reuse ACP transcripts, honor the busy boundary and cancel by turn ID.
#![cfg(unix)]

use std::time::Duration;

use gateway::testing::start_mock_gateway;
use reqwest::StatusCode;
use serde_json::{Value, json};

const HARNESS: &str = r#"
    IFS= read -r initialize
    printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentInfo":{"name":"@agentclientprotocol/claude-agent-acp","version":"0.115.1"},"agentCapabilities":{"promptCapabilities":{"image":true}}}}'
    IFS= read -r setup
    case "$setup" in *'"tools":[]'*) ;; *) exit 20;; esac
    case "$setup" in *'"mcpServers":[]'*) ;; *) exit 21;; esac
    case "$setup" in *'"strictMcpConfig":true'*) ;; *) exit 22;; esac
    case "$setup" in *'"settingSources":[]'*) ;; *) exit 23;; esac
    printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"selection-test"}}'
    IFS= read -r prompt
    case "$prompt" in *'single string property named replacement'*'Please replace the text'*) ;; *) exit 24;; esac
    printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"selection-test","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"{\"replacement\":\"new\"}"}}}}'
    sleep 2
    printf '%s\n' '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}'
    IFS= read -r next
    case "$next" in *'"method":"session/prompt"'*) ;; *) exit 25;; esac
    printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"selection-test","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Started second turn"}}}}'
    IFS= read -r cancel
    case "$cancel" in *'"method":"session/cancel"'*) ;; *) exit 26;; esac
    printf '%s\n' '{"jsonrpc":"2.0","id":4,"result":{"stopReason":"end_turn"}}'
    sleep 5
"#;

#[tokio::test]
async fn selection_prompt_stores_history_and_never_queues_or_cancels_another_turn() {
    let gateway = start_mock_gateway("unused").await;
    let base = format!("http://{}/api/v1/acp", gateway.addr);
    let auth = format!("Bearer {}", gateway.token);
    let http = reqwest::Client::new();
    let harness: Value = http
        .post(format!("{base}/harnesses"))
        .header("Authorization", &auth)
        .json(
            &json!({ "name": "Selection ACP fixture", "preset": "claude-code", "command": "sh",
            "args": ["-c", HARNESS], "attach_mcp": true }),
        )
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let harness_id = harness["id"].as_str().unwrap();
    let session: Value = http
        .post(format!("{base}/sessions/selection"))
        .header("Authorization", &auth)
        .json(&json!({"harness_id": harness_id, "title": "Selection history"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(session["selection_only"], true);
    assert_eq!(session["attach_mcp"], false);
    let id = session["id"].as_str().unwrap();
    let url = format!("{base}/sessions/{id}");
    let downgrade = http
        .patch(&url)
        .header("Authorization", &auth)
        .json(&json!({"attach_mcp":true}))
        .send()
        .await
        .unwrap();
    assert_eq!(downgrade.status(), StatusCode::BAD_REQUEST);

    let turn = "5f480961-5647-4870-a08c-54b4e086590d";
    let other = "1bfa8a71-ff88-4da6-88e4-6edf236fe360";
    let body = |request_id| {
        json!({
            "text": "Please replace the text",
            "selection": { "request_id": request_id, "intent": "rewrite" }
        })
    };
    let submit = |request_id| {
        http.post(format!("{url}/prompt"))
            .header("Authorization", &auth)
            .json(&body(request_id))
    };
    let response: Value = submit(turn)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(response["turn_id"], turn);
    assert_eq!(response["queued"], false);
    let duplicate: Value = submit(turn)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(duplicate, response);
    assert_eq!(
        submit(other).send().await.unwrap().status(),
        StatusCode::CONFLICT
    );
    let stop = |turn_id| {
        http.post(format!("{url}/turns/{turn_id}/cancel"))
            .header("Authorization", &auth)
    };
    assert_eq!(
        stop(other).send().await.unwrap().status(),
        StatusCode::CONFLICT
    );
    let detail = tokio::time::timeout(Duration::from_secs(12), async {
        loop {
            let detail: Value = http
                .get(&url)
                .header("Authorization", &auth)
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json()
                .await
                .unwrap();
            if detail["status"] == "idle" {
                break detail;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        stop(turn).send().await.unwrap().status(),
        StatusCode::CONFLICT
    );
    let events = detail["events"].as_array().unwrap();
    let prompts: Vec<_> = events
        .iter()
        .filter(|event| event["kind"] == "user_prompt")
        .collect();
    assert_eq!(prompts.len(), 1);
    assert_eq!(prompts[0]["payload"]["text"], "Please replace the text");
    assert_eq!(prompts[0]["payload"]["selection"]["intent"], "rewrite");
    assert!(events.iter().any(|event| event["turn_id"] == turn
        && event["kind"] == "assistant_message"
        && event["payload"]["text"] == "{\"replacement\":\"new\"}"));
    assert!(events.iter().any(|event| event["turn_id"] == turn
        && event["kind"] == "turn_end"
        && event["payload"]["stop_reason"] == "end_turn"));
    assert!(detail["queued_prompts"].as_array().unwrap().is_empty());

    submit(other)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(
        stop(turn).send().await.unwrap().status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        stop(other).send().await.unwrap().status(),
        StatusCode::NO_CONTENT
    );
    tokio::time::timeout(Duration::from_secs(12), async {
        loop {
            let detail: Value = http
                .get(&url)
                .header("Authorization", &auth)
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json()
                .await
                .unwrap();
            if detail["events"].as_array().unwrap().iter().any(|event| {
                event["turn_id"] == other
                    && event["kind"] == "turn_end"
                    && event["payload"]["stop_reason"] == "cancelled"
            }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .unwrap();

    let general: Value = http
        .post(format!("{base}/sessions"))
        .header("Authorization", &auth)
        .json(&json!({"harness_id":harness_id,"attach_mcp":false,"auto_start":false}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let general_id = general["id"].as_str().unwrap();
    let rejected = http
        .post(format!("{base}/sessions/{general_id}/prompt"))
        .header("Authorization", &auth)
        .json(&body(other))
        .send()
        .await
        .unwrap();
    assert_eq!(rejected.status(), StatusCode::BAD_REQUEST);
    gateway.stop().await;
}

#[tokio::test]
#[ignore = "requires Claude Agent ACP 0.115.1 or later on PATH"]
async fn claude_selection_profile_keeps_tools_off_on_start_and_resume() {
    use axum::{Json, Router, extract::State, http::header, response::IntoResponse, routing::any};
    use std::sync::{Arc, Mutex};

    async fn mock_claude(
        State(calls): State<Arc<Mutex<Vec<Value>>>>,
        Json(body): Json<Value>,
    ) -> axum::response::Response {
        calls.lock().unwrap().push(body.clone());
        let answer = "{\"replacement\":\"new content\"}";
        let usage = json!({"input_tokens": 32, "output_tokens": 12});
        let header_message = json!({
            "id":"msg_selection_fixture", "type":"message", "role":"assistant",
            "model":body["model"], "content":[], "stop_reason":null, "stop_sequence":null, "usage":usage,
        });
        if body["stream"] != true {
            let mut message = header_message;
            message["content"] = json!([{"type":"text","text":answer}]);
            message["stop_reason"] = json!("end_turn");
            return Json(message).into_response();
        }
        let frames = [
            json!({"type":"message_start","message":header_message}),
            json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
            json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":answer}}),
            json!({"type":"content_block_stop","index":0}),
            json!({"type":"message_delta","delta":{"stop_reason":"end_turn","stop_sequence":null},"usage":usage}),
            json!({"type":"message_stop"}),
        ];
        let body = frames
            .iter()
            .map(|frame| {
                format!(
                    "event: {}\ndata: {frame}\n\n",
                    frame["type"].as_str().unwrap()
                )
            })
            .collect::<String>();
        ([(header::CONTENT_TYPE, "text/event-stream")], body).into_response()
    }

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let model_url = format!("http://{}", listener.local_addr().unwrap());
    let calls = Arc::new(Mutex::new(Vec::new()));
    let mock = Router::new()
        .route("/v1/messages", any(mock_claude))
        .with_state(Arc::clone(&calls));
    let server = tokio::spawn(async move {
        axum::serve(listener, mock).await.unwrap();
    });
    let settings = tempfile::tempdir().unwrap();
    let gateway = start_mock_gateway("unused").await;
    let base = format!("http://{}/api/v1/acp", gateway.addr);
    let auth = format!("Bearer {}", gateway.token);
    let http = reqwest::Client::new();
    let harness: Value = http
        .post(format!("{base}/harnesses"))
        .header("Authorization", &auth)
        .json(&json!({
            "name":"Claude fixture", "preset":"claude-code", "command":"claude-agent-acp",
            "env_remove":["ANTHROPIC_AUTH_TOKEN"],
            "env":{
                "ANTHROPIC_BASE_URL":model_url, "ANTHROPIC_API_KEY":"synthetic-test-token",
                "CLAUDE_CONFIG_DIR":settings.path(), "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC":"1"
            }
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let session: Value = http
        .post(format!("{base}/sessions/selection"))
        .header("Authorization", &auth)
        .json(&json!({"harness_id":harness["id"]}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let sid = session["id"].as_str().unwrap();
    let url = format!("{base}/sessions/{sid}");
    for id in [
        "204012c1-e1c1-4d66-ba0b-3d63b2be17d9",
        "231c0835-392e-4e1e-bbeb-dbdf97b11dc1",
    ] {
        let receipt = http.post(format!("{url}/prompt")).header("Authorization", &auth)
            .json(&json!({"text":"Rewrite SelectionFixture123 without tools.","selection":{"request_id":id,"intent":"rewrite"}}))
            .send().await.unwrap();
        assert_eq!(
            receipt.status(),
            StatusCode::ACCEPTED,
            "{}",
            receipt.text().await.unwrap()
        );
        tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let detail: Value = http
                    .get(&url)
                    .header("Authorization", &auth)
                    .send()
                    .await
                    .unwrap()
                    .error_for_status()
                    .unwrap()
                    .json()
                    .await
                    .unwrap();
                let result = detail["events"].as_array().unwrap();
                assert!(
                    !result
                        .iter()
                        .any(|event| event["turn_id"] == id && event["kind"] == "error"),
                    "{result:?}"
                );
                if detail["status"] == "idle"
                    && result.iter().any(|event| {
                        event["turn_id"] == id
                            && event["kind"] == "turn_end"
                            && event["payload"]["stop_reason"] == "end_turn"
                    })
                {
                    assert!(result.iter().any(|event| event["turn_id"] == id
                        && event["kind"] == "assistant_message"
                        && event["payload"]["text"] == "{\"replacement\":\"new content\"}"));
                    break;
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .unwrap();
        http.post(format!("{url}/stop"))
            .header("Authorization", &auth)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
    }
    {
        let calls = calls.lock().unwrap();
        let turns: Vec<_> = calls
            .iter()
            .filter(|body| body["messages"].to_string().contains("SelectionFixture123"))
            .collect();
        assert!(turns.len() >= 2);
        for call in turns {
            assert!(call["tools"].is_null() || call["tools"].as_array().is_some_and(Vec::is_empty));
        }
    }
    gateway.stop().await;
    server.abort();
}
