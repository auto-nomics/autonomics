//! Integration tests for the independent ACP harness & session REST + SSE API.

#![cfg(unix)]

use std::time::Duration;

use eventsource_stream::Eventsource;
use futures::StreamExt;
use gateway::testing::{TEST_TIMEOUT, start_mock_gateway};
use serde_json::{Value, json};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn acp_independent_rest_and_sse_lifecycle() {
    let daemon = start_mock_gateway("unused").await;
    let base = format!("http://{}/api/v1", daemon.addr);
    let http = reqwest::Client::new();
    let auth = format!("Bearer {}", daemon.token);

    // 1. Model-config must reject legacy ACP provider registrations.
    let reject = http
        .put(format!("{base}/model-config/provider"))
        .header("Authorization", &auth)
        .json(&json!({
            "name": "acp-claude-code",
            "provider_type": "acp",
            "base_url": "",
            "api_key": ""
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(reject.status(), reqwest::StatusCode::BAD_REQUEST);

    // 2. All 36 Orca ACP presets are exposed under /api/v1/acp/presets.
    let presets: Vec<Value> = http
        .get(format!("{base}/acp/presets"))
        .header("Authorization", &auth)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        presets.len() >= 35,
        "expected full Orca catalog, got {}",
        presets.len()
    );
    for id in [
        "claude-code",
        "codex",
        "gemini",
        "opencode",
        "grok",
        "cursor",
        "copilot",
        "antigravity",
        "dsh",
        "kimi",
        "qwen-code",
        "kiro",
        "droid",
        "devin",
        "cline",
        "goose",
        "hermes",
        "omp",
        "pi",
        "kilo",
        "codebuddy",
        "qoder-cn",
    ] {
        assert!(presets.iter().any(|p| p["id"] == id), "missing preset {id}");
    }

    // 2b. Host discovery scans all built-in presets cleanly.
    let discovered: Value = http
        .post(format!("{base}/acp/harnesses/discover"))
        .header("Authorization", &auth)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(discovered["scanned"].as_u64().unwrap() >= 35);

    let script = r#"
        echo "acp boot ok" >&2
        IFS= read -r init_line
        printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentInfo":{"name":"gw-mock-acp","title":"GW Mock","version":"2.0"},"agentCapabilities":{"loadSession":false,"mcpCapabilities":{"http":true},"sessionCapabilities":{"close":{}}},"authMethods":[]}}'
        IFS= read -r new_line
        case "$new_line" in *'"method":"session/new"'*'"type":"http"'*'/mcp"'*) ;; *) exit 3;; esac
        printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"gw-ext-1","configOptions":[{"id":"model","name":"Model","category":"model","currentValue":"std","options":[{"value":"std","name":"Standard"},{"value":"pro","name":"Pro"}]}]}}'
        IFS= read -r prompt_line
        printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"gw-ext-1","update":{"sessionUpdate":"tool_call","toolCallId":"tc-1","title":"Edit README","kind":"edit","status":"in_progress","content":[{"type":"diff","path":"README.md","oldText":"old","newText":"new"}]}}}'
        printf '%s\n' '{"jsonrpc":"2.0","id":"perm-gw","method":"session/request_permission","params":{"sessionId":"gw-ext-1","toolCall":{"toolCallId":"tc-1","title":"Edit README","kind":"execute"},"options":[{"optionId":"yes-once","name":"Allow once","kind":"allow_once"}]}}'
        IFS= read -r perm_reply
        case "$perm_reply" in *'"optionId":"yes-once"'*) ;; *) exit 4;; esac
        printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"gw-ext-1","update":{"sessionUpdate":"tool_call_update","toolCallId":"tc-1","status":"completed"}}}'
        printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"gw-ext-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Done via ACP."}}}}'
        printf '%s\n' '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}'
        IFS= read -r cfg_line
        printf '%s\n' '{"jsonrpc":"2.0","id":4,"result":{"configOptions":[{"id":"model","name":"Model","category":"model","currentValue":"pro","options":[{"value":"std","name":"Standard"},{"value":"pro","name":"Pro"}]}]}}'
        IFS= read -r close_line
        printf '%s\n' '{"jsonrpc":"2.0","id":5,"result":{}}'
    "#;

    // 3. Draft probe succeeds and captures agentInfo, capabilities, and stderr.
    let probe: Value = http
        .post(format!("{base}/acp/probe"))
        .header("Authorization", &auth)
        .json(&json!({
            "name": "Draft Mock",
            "command": "sh",
            "args": ["-c", script],
            "env": {},
            "env_remove": [],
            "permission_mode": "ask",
            "attach_mcp": true,
            "enabled": true
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(probe["ok"], true);
    assert_eq!(probe["agent_info"]["title"], "GW Mock");
    assert_eq!(probe["capabilities"]["mcp_http"], true);

    // 4. Create harness + session.
    let harness: Value = http
        .post(format!("{base}/acp/harnesses"))
        .header("Authorization", &auth)
        .json(&json!({
            "name": "Mock GW Harness",
            "preset": "custom",
            "command": "sh",
            "args": ["-c", script],
            "env": {},
            "env_remove": [],
            "permission_mode": "ask",
            "attach_mcp": true,
            "enabled": true
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let harness_id = harness["id"].as_str().unwrap().to_string();

    let workdir = tempfile::tempdir().unwrap();
    let session: Value = http
        .post(format!("{base}/acp/sessions"))
        .header("Authorization", &auth)
        .json(&json!({
            "harness_id": harness_id,
            "title": "Integration ACP Run",
            "cwd": workdir.path().display().to_string(),
            "permission_mode": "ask",
            "attach_mcp": true
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let session_id = session["id"].as_str().unwrap().to_string();

    // 5. Connect to gateway SSE stream and verify `event: acp` frames arrive.
    let sse_resp = http
        .get(format!("{base}/events"))
        .header("Authorization", &auth)
        .header("Accept", "text/event-stream")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let mut sse = sse_resp.bytes_stream().eventsource();

    // 6. Send prompt -> await permission_requested over SSE -> approve -> await turn_finished.
    let accepted = http
        .post(format!("{base}/acp/sessions/{session_id}/prompt"))
        .header("Authorization", &auth)
        .json(&json!({ "text": "update readme" }))
        .send()
        .await
        .unwrap();
    assert_eq!(accepted.status(), reqwest::StatusCode::ACCEPTED);

    let req_id = tokio::time::timeout(TEST_TIMEOUT, async {
        while let Some(Ok(ev)) = sse.next().await {
            if ev.event == "acp" {
                let data: Value = serde_json::from_str(&ev.data).unwrap();
                if data["kind"] == "permission_requested" && data["session_id"] == session_id {
                    return data["permission"]["request_id"]
                        .as_str()
                        .unwrap()
                        .to_string();
                }
            }
        }
        panic!("SSE ended before permission_requested");
    })
    .await
    .unwrap();

    http.post(format!(
        "{base}/acp/sessions/{session_id}/permissions/{req_id}"
    ))
    .header("Authorization", &auth)
    .json(&json!({ "outcome": "selected", "option_id": "yes-once" }))
    .send()
    .await
    .unwrap()
    .error_for_status()
    .unwrap();

    let stop_reason = tokio::time::timeout(TEST_TIMEOUT, async {
        while let Some(Ok(ev)) = sse.next().await {
            if ev.event == "acp" {
                let data: Value = serde_json::from_str(&ev.data).unwrap();
                if data["kind"] == "turn_finished" && data["session_id"] == session_id {
                    assert!(data["error"].is_null(), "turn error: {data}");
                    return data["stop_reason"].as_str().unwrap().to_string();
                }
            }
        }
        panic!("SSE ended before turn_finished");
    })
    .await
    .unwrap();
    assert_eq!(stop_reason, "end_turn");

    // 7. Live config option switch via PUT /acp/sessions/{id}/config.
    let updated_opts: Value = http
        .put(format!("{base}/acp/sessions/{session_id}/config"))
        .header("Authorization", &auth)
        .json(&json!({ "config_id": "model", "value": "pro" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(updated_opts[0]["current_value"], "pro");

    // 8. Hydrated session detail confirms MCP attached, persisted diff & answer.
    let detail: Value = http
        .get(format!("{base}/acp/sessions/{session_id}"))
        .header("Authorization", &auth)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(detail["mcp_attached"], true);
    assert_eq!(detail["live"], true);
    assert!(
        detail["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "assistant_message" && e["payload"]["text"] == "Done via ACP.")
    );

    // 9. Graceful stop & delete.
    let stopped: Value = http
        .post(format!("{base}/acp/sessions/{session_id}/stop"))
        .header("Authorization", &auth)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(stopped["status"], "stopped");
    assert_eq!(stopped["live"], false);

    let del_sess = http
        .delete(format!("{base}/acp/sessions/{session_id}"))
        .header("Authorization", &auth)
        .send()
        .await
        .unwrap();
    assert_eq!(del_sess.status(), reqwest::StatusCode::NO_CONTENT);

    let del_harness = http
        .delete(format!("{base}/acp/harnesses/{harness_id}"))
        .header("Authorization", &auth)
        .send()
        .await
        .unwrap();
    assert_eq!(del_harness.status(), reqwest::StatusCode::NO_CONTENT);

    tokio::time::timeout(Duration::from_secs(10), daemon.stop())
        .await
        .unwrap();
}
