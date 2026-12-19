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
        .json(&json!({ "text": "update readme", "attachments": [{
            "name": "capture.png", "mime_type": "image/png", "data": "aGVsbG8="
        }] }))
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

    let event = detail["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|event| event["kind"] == "user_prompt")
        .unwrap();
    assert_eq!(event["payload"]["attachments"][0], "capture.png");
    let seq = event["seq"].as_i64().unwrap();
    let image = http
        .get(format!(
            "{base}/acp/sessions/{session_id}/events/{seq}/images/0"
        ))
        .header("Authorization", &auth)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(image.headers()[reqwest::header::CONTENT_TYPE], "image/png");
    assert_eq!(&image.bytes().await.unwrap()[..], b"hello");

    // 8b. Wiki `acp` cell referencing this session hydrates immediately on save,
    // is searchable via BM25, and syncs live when the ACP session title changes.
    let wiki_entry: Value = http
        .post(format!("{base}/wiki/entries"))
        .header("Authorization", &auth)
        .json(&json!({ "title": "ACP Canvas Note", "content": "" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let entry_id = wiki_entry["id"].as_str().unwrap();
    let entry_doc: Value = http
        .get(format!("{base}/wiki/entries/{entry_id}/cells"))
        .header("Authorization", &auth)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let entry_mtime = entry_doc["mtime"].as_i64().unwrap();

    let saved_cells: Value = http
        .put(format!("{base}/wiki/entries/{entry_id}/cells"))
        .header("Authorization", &auth)
        .json(&json!({
            "mtime": entry_mtime,
            "cells": [
                { "kind": "acp", "body": { "session_id": session_id } }
            ]
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let acp_cell = &saved_cells["cells"][0];
    assert_eq!(acp_cell["kind"], "acp");
    assert_eq!(acp_cell["body"]["session_id"], session_id);
    assert_eq!(acp_cell["body"]["harness_id"], harness_id);
    assert!(
        acp_cell["body"]["transcript"]
            .as_str()
            .unwrap_or_default()
            .contains("Done via ACP."),
        "expected hydrated ACP transcript, got {acp_cell}"
    );

    let search_hits: Value = http
        .get(format!("{base}/wiki/search?q=Done"))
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
        search_hits["results"]
            .as_array()
            .unwrap()
            .iter()
            .any(|hit| hit["entry_id"] == entry_id),
        "expected ACP cell transcript to be indexed in wiki search: {search_hits}"
    );

    // Renaming the ACP session propagates asynchronously into the wiki `acp` cell.
    let renamed: Value = http
        .patch(format!("{base}/acp/sessions/{session_id}"))
        .header("Authorization", &auth)
        .json(&json!({ "title": "Renamed ACP Session" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(renamed["title"], "Renamed ACP Session");

    let synced = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let doc: Value = http
                .get(format!("{base}/wiki/entries/{entry_id}/cells"))
                .header("Authorization", &auth)
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json()
                .await
                .unwrap();
            if doc["cells"][0]["body"]["title"] == "Renamed ACP Session" {
                break doc;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("timed out waiting for wiki acp cell sync");
    assert_eq!(synced["cells"][0]["body"]["title"], "Renamed ACP Session");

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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn builtin_researcher_dispatches_external_acp_harness_via_shared_infra() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use agentik_sdk::model::Model;
    use agentik_sdk::provider::client::MockApiClient;
    use agentik_sdk::streaming::MessageStream;
    use agentik_types::messages::{ContentBlock, Message, Role, StopReason};
    use agentik_types::streaming::{
        ContentBlockDelta, MessageDelta, MessageDeltaUsage, MessageStreamEvent,
    };
    use gateway::testing::{mock_model_info, start_mock_gateway_with_model};

    fn stream_tool_use(id: &str, name: &str, input: Value) -> MessageStream {
        let start = Message {
            id: format!("msg_{id}"),
            type_: "message".into(),
            role: Role::Assistant,
            origin: agentik_types::MessageOrigin::default(),
            content: vec![],
            model: None,
            stop_reason: None,
            stop_sequence: None,
            usage: None,
            request_id: None,
        };
        let block = ContentBlock::ToolUse {
            id: id.into(),
            name: name.into(),
            input: input.clone(),
        };
        let final_message = Message {
            content: vec![block.clone()],
            stop_reason: Some(StopReason::ToolUse),
            ..start.clone()
        };
        let events = vec![
            MessageStreamEvent::MessageStart { message: start },
            MessageStreamEvent::ContentBlockStart {
                index: 0,
                content_block: block,
            },
            MessageStreamEvent::ContentBlockStop { index: 0 },
            MessageStreamEvent::MessageDelta {
                delta: MessageDelta {
                    stop_reason: Some(StopReason::ToolUse),
                    stop_sequence: None,
                },
                usage: MessageDeltaUsage {
                    output_tokens: 10,
                    input_tokens: Some(20),
                    cache_creation_input_tokens: None,
                    cache_read_input_tokens: None,
                    server_tool_use: None,
                },
            },
            MessageStreamEvent::MessageStop,
        ];
        MessageStream::from_events(events, final_message)
    }

    fn stream_text(id: &str, text: &str) -> MessageStream {
        let start = Message {
            id: format!("msg_{id}"),
            type_: "message".into(),
            role: Role::Assistant,
            origin: agentik_types::MessageOrigin::default(),
            content: vec![],
            model: None,
            stop_reason: None,
            stop_sequence: None,
            usage: None,
            request_id: None,
        };
        let final_message = Message {
            content: vec![ContentBlock::Text {
                text: text.to_string(),
            }],
            stop_reason: Some(StopReason::EndTurn),
            ..start.clone()
        };
        let events = vec![
            MessageStreamEvent::MessageStart { message: start },
            MessageStreamEvent::ContentBlockStart {
                index: 0,
                content_block: ContentBlock::Text {
                    text: String::new(),
                },
            },
            MessageStreamEvent::ContentBlockDelta {
                index: 0,
                delta: ContentBlockDelta::TextDelta {
                    text: text.to_string(),
                },
            },
            MessageStreamEvent::ContentBlockStop { index: 0 },
            MessageStreamEvent::MessageDelta {
                delta: MessageDelta {
                    stop_reason: Some(StopReason::EndTurn),
                    stop_sequence: None,
                },
                usage: MessageDeltaUsage {
                    output_tokens: 10,
                    input_tokens: Some(20),
                    cache_creation_input_tokens: None,
                    cache_read_input_tokens: None,
                    server_tool_use: None,
                },
            },
            MessageStreamEvent::MessageStop,
        ];
        MessageStream::from_events(events, final_message)
    }

    let step = Arc::new(AtomicUsize::new(0));
    let step_clone = Arc::clone(&step);
    let mut mock = MockApiClient::new();
    mock.expect_request_stream_with_system()
        .returning(move |messages, tools, _config, system| {
            let n = step_clone.fetch_add(1, Ordering::SeqCst);
            let tool_names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
            let sys_text = system.unwrap_or_default();

            match n {
                0 => {
                    for expected in [
                        "acp_list_harnesses",
                        "acp_list_sessions",
                        "acp_dispatch",
                        "acp_get_session",
                        "acp_control_session",
                    ] {
                        assert!(
                            tool_names.contains(&expected),
                            "Researcher missing ACP tool `{expected}`: {tool_names:?}"
                        );
                    }
                    assert!(
                        sys_text.contains("External Execution Harnesses (ACP Orchestration)"),
                        "Researcher prompt missing ACP orchestration section"
                    );
                    Ok(stream_tool_use(
                        "tu_dispatch",
                        "acp_dispatch",
                        json!({
                            "harness": "Bio Codex Mock",
                            "title": "GWAS replication",
                            "workspace_name": "gwas-replication",
                            "task": "Run GWAS replication check"
                        }),
                    ))
                }
                1 => Ok(stream_tool_use(
                    "tu_wait",
                    "wait_task",
                    json!({ "task": 1 }),
                )),
                2 => {
                    let saw_external_output = messages.iter().any(|m| {
                        m.content.iter().any(|b| match b {
                            ContentBlock::Text { text } => {
                                text.contains("External ACP analysis complete: p=1.2e-8")
                            }
                            ContentBlock::ToolResult {
                                content: Some(text),
                                ..
                            } => text.contains("External ACP analysis complete: p=1.2e-8"),
                            _ => false,
                        })
                    });
                    assert!(
                        saw_external_output,
                        "Expected wait_task tool result to carry external ACP output: {messages:?}"
                    );
                    Ok(stream_text(
                        "final",
                        "Synthesized external ACP result: p=1.2e-8.",
                    ))
                }
                other => panic!("unexpected mock LLM call #{other}"),
            }
        });

    let model = Model::with_client(mock_model_info(), mock);
    let daemon = start_mock_gateway_with_model(model).await;

    // 1. SharedInfra exposes the exact same AcpManager instance as GatewayState.
    let infra_acp = daemon
        .infra
        .acp_manager()
        .expect("AcpManager must be installed on SharedInfra");
    assert!(Arc::ptr_eq(&daemon.acp, &infra_acp));

    // 2. Register a mock external ACP harness via Gateway REST API.
    let base = format!("http://{}/api/v1", daemon.addr);
    let http = reqwest::Client::new();
    let auth = format!("Bearer {}", daemon.token);
    let script = r#"
        IFS= read -r init_line
        printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentInfo":{"name":"bio-codex-mock","title":"Bio Codex Mock","version":"1.0"},"agentCapabilities":{"sessionCapabilities":{"close":{}}},"authMethods":[]}}'
        IFS= read -r new_line
        printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"ext-e2e-1"}}'
        IFS= read -r prompt_line
        printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"ext-e2e-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"External ACP analysis complete: p=1.2e-8"}}}}'
        printf '%s\n' '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}'
        IFS= read -r close_line
        printf '%s\n' '{"jsonrpc":"2.0","id":4,"result":{}}'
    "#;
    http.post(format!("{base}/acp/harnesses"))
        .header("Authorization", &auth)
        .json(&json!({
            "name": "Bio Codex Mock",
            "preset": "codex",
            "command": "sh",
            "args": ["-c", script],
            "env": {},
            "env_remove": [],
            "permission_mode": "auto_allow_workspace",
            "description": "Runs GWAS replication scripts",
            "tags": ["gwas", "python"],
            "attach_mcp": false,
            "enabled": true
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    // 3. Connect SSE before driving the Researcher so we observe TurnCompleted.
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

    // Spawn agent from unified template and deliver a prompt that triggers acp_dispatch -> wait_task.
    let client = daemon.client();
    let researcher_path = client
        .spawn_agent("researcher", "/root", None, None)
        .await
        .unwrap();
    client
        .deliver_message(&researcher_path, "Please replicate the GWAS finding.")
        .await
        .unwrap();

    let mut researcher_reply = String::new();
    tokio::time::timeout(TEST_TIMEOUT, async {
        while let Some(Ok(ev)) = sse.next().await {
            if ev.event == "agent" {
                let data: Value = serde_json::from_str(&ev.data).unwrap();
                if data["agent"] == researcher_path {
                    if let Some(delta) = data["event"]["TextDelta"].as_str() {
                        researcher_reply.push_str(delta);
                    }
                    if data["event"] == "Done" {
                        break;
                    }
                }
            }
        }
    })
    .await
    .expect("timed out waiting for Researcher Done");
    assert!(
        researcher_reply.contains("Synthesized external ACP result: p=1.2e-8."),
        "unexpected researcher reply: {researcher_reply:?}"
    );

    // 4. The ACP session spawned by the built-in Researcher is visible via REST
    //    with provenance metadata (`created_by_agent`).
    let sessions: Vec<Value> = http
        .get(format!("{base}/acp/sessions"))
        .header("Authorization", &auth)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0]["created_by_agent"], researcher_path);
    assert_eq!(sessions[0]["title"], "GWAS replication");
    assert!(
        sessions[0]["cwd"]
            .as_str()
            .unwrap()
            .ends_with("/workspaces/gwas-replication")
    );

    assert_eq!(step.load(Ordering::SeqCst), 3);

    tokio::time::timeout(Duration::from_secs(10), daemon.stop())
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn research_info_mcp_endpoint_serves_wiki_bib_and_blocks_writes() {
    let daemon = start_mock_gateway("unused").await;
    let base = format!("http://{}/api/v1", daemon.addr);
    let mcp_url = format!("http://{}/mcp", daemon.addr);
    let http = reqwest::Client::new();
    let auth = format!("Bearer {}", daemon.token);

    // 1. Unauthenticated access to /mcp is rejected.
    let unauth = http
        .post(&mcp_url)
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), reqwest::StatusCode::UNAUTHORIZED);

    // 2. initialize negotiates protocolVersion and issues Mcp-Session-Id.
    let init_resp = http
        .post(&mcp_url)
        .header("Authorization", &auth)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": { "name": "test-harness", "version": "1.0" }
            }
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let mcp_sid = init_resp
        .headers()
        .get("mcp-session-id")
        .expect("expected Mcp-Session-Id header")
        .to_str()
        .unwrap()
        .to_string();
    let init_body: Value = init_resp.json().await.unwrap();
    assert_eq!(init_body["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(
        init_body["result"]["serverInfo"]["name"],
        "autonomics-research-mcp"
    );

    // 3. notifications/initialized returns 202 Accepted.
    let notif = http
        .post(&mcp_url)
        .header("Authorization", &auth)
        .header("Mcp-Session-Id", &mcp_sid)
        .json(&json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(notif.status(), reqwest::StatusCode::ACCEPTED);

    // 4. tools/list exposes curated read-only Wiki/Bib + wiki_attach_artifact,
    //    and strictly excludes destructive / orchestration tools.
    let tools_body: Value = http
        .post(&mcp_url)
        .header("Authorization", &auth)
        .header("Mcp-Session-Id", &mcp_sid)
        .json(&json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let tool_names: Vec<&str> = tools_body["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    for expected in [
        "wiki_search",
        "wiki_get",
        "wiki_list",
        "wiki_attach_artifact",
        "bib_search_library",
        "bib_get_article",
        "bib_resolve_citekeys",
    ] {
        assert!(
            tool_names.contains(&expected),
            "MCP missing expected info-layer tool `{expected}`: {tool_names:?}"
        );
    }
    // External database search is read-only: listed by default, with only
    // its import counterparts held back for the write tier.
    let literature_search_tool = tools_body["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "literature_search")
        .expect("literature_search listed in read-only mode");
    assert_eq!(
        literature_search_tool["annotations"]["readOnlyHint"], true,
        "literature_search must not look like a write tool"
    );
    assert_eq!(
        literature_search_tool["annotations"]["openWorldHint"], true,
        "literature_search reaches external databases"
    );
    for forbidden in [
        "literature_import",
        "literature_import_manual",
        "wiki_create",
        "wiki_delete",
        "wiki_edit",
        "bib_delete",
        "acp_dispatch",
        "spawn_agent",
    ] {
        assert!(
            !tool_names.contains(&forbidden),
            "MCP must not expose `{forbidden}`: {tool_names:?}"
        );
    }

    // 5. Seed a Wiki entry and a VFS file, then verify tools/call and resources/*.
    let created_entry: Value = http
        .post(format!("{base}/wiki/entries"))
        .header("Authorization", &auth)
        .json(&json!({
            "title": "MCP Research Index",
            "content": "Primary cohort notes for Mendelian randomization."
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let entry_id = created_entry["id"].as_str().unwrap().to_string();

    let search_call: Value = http
        .post(&mcp_url)
        .header("Authorization", &auth)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "wiki_search",
                "arguments": { "query": "Mendelian" }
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
    assert_eq!(search_call["result"]["isError"], false);
    assert!(
        search_call["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("MCP Research Index")
    );

    let artifact_call: Value = http
        .post(&mcp_url)
        .header("Authorization", &auth)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "wiki_attach_artifact",
                "arguments": {
                    "entry_id": entry_id,
                    "kind": "file",
                    "label": "forest_plot.svg",
                    "uri": "local://workspaces/mr/forest_plot.svg",
                    "run_id": "acp:sess-1:turn-1"
                }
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
    assert_eq!(
        artifact_call["result"]["isError"], false,
        "artifact call failed: {artifact_call}"
    );
    assert!(
        artifact_call["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("artifact_id")
    );

    // VFS resources/* endpoints are retired; MCP serves Wiki & Bib tools only.
    let res_list: Value = http
        .post(&mcp_url)
        .header("Authorization", &auth)
        .json(&json!({ "jsonrpc": "2.0", "id": 5, "method": "resources/list" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(res_list["error"]["code"], -32601);

    // 6. Streamable HTTP GET (no unsolicited SSE) returns 405; DELETE returns 204.
    let get_resp = http
        .get(&mcp_url)
        .header("Authorization", &auth)
        .send()
        .await
        .unwrap();
    assert_eq!(get_resp.status(), reqwest::StatusCode::METHOD_NOT_ALLOWED);
    let del_resp = http
        .delete(&mcp_url)
        .header("Authorization", &auth)
        .send()
        .await
        .unwrap();
    assert_eq!(del_resp.status(), reqwest::StatusCode::NO_CONTENT);

    tokio::time::timeout(Duration::from_secs(10), daemon.stop())
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mcp_write_tiers_annotations_and_per_session_relay_policy() {
    let daemon = start_mock_gateway("unused").await;
    let base = format!("http://{}/api/v1", daemon.addr);
    let mcp_url = format!("http://{}/mcp", daemon.addr);
    let relay_url = format!(
        "http://{}/mcp-relay/builtin/autonomics-research/mcp",
        daemon.addr
    );
    let http = reqwest::Client::new();
    let auth = format!("Bearer {}", daemon.token);

    let mcp_call = |url: String, bearer: String, body: Value| {
        let http = http.clone();
        async move {
            http.post(&url)
                .header("Authorization", bearer)
                .json(&body)
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json::<Value>()
                .await
                .unwrap()
        }
    };

    // 1. Default read_only mode: tools/list includes MCP ToolAnnotations and
    //    direct tools/call rejects write tools even when invoked by name.
    let list_ro = mcp_call(
        mcp_url.clone(),
        auth.clone(),
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
    )
    .await;
    let ro_tools = list_ro["result"]["tools"].as_array().unwrap();
    let wiki_search_tool = ro_tools
        .iter()
        .find(|t| t["name"] == "wiki_search")
        .expect("wiki_search present");
    assert_eq!(wiki_search_tool["annotations"]["readOnlyHint"], true);
    assert_eq!(wiki_search_tool["annotations"]["destructiveHint"], false);
    let attach_artifact_tool = ro_tools
        .iter()
        .find(|t| t["name"] == "wiki_attach_artifact")
        .expect("wiki_attach_artifact present");
    assert_eq!(attach_artifact_tool["annotations"]["readOnlyHint"], false);

    let denied_create = mcp_call(
        mcp_url.clone(),
        auth.clone(),
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "wiki_create",
                "arguments": { "title": "Blocked in RO", "content": "nope" }
            }
        }),
    )
    .await;
    assert_eq!(denied_create["result"]["isError"], true);
    assert!(
        denied_create["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("curate")
    );

    // 2. Live switch runtime.mcp -> curate (no restart).
    let put_curate = http
        .put(format!("{base}/config/runtime.mcp"))
        .header("Authorization", &auth)
        .json(&json!({ "access_mode": "curate" }))
        .send()
        .await
        .unwrap();
    assert_eq!(put_curate.status(), reqwest::StatusCode::OK);

    let list_curate = mcp_call(
        mcp_url.clone(),
        auth.clone(),
        json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list" }),
    )
    .await;
    let curate_tools = list_curate["result"]["tools"].as_array().unwrap();
    let curate_names: Vec<&str> = curate_tools
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    for expected in [
        "wiki_create",
        "wiki_edit",
        "wiki_patch",
        "wiki_delete",
        "wiki_restore",
        "bib_create_collection",
        "bib_manage_collection",
        "bib_delete",
        "bib_export",
        "literature_search",
        "literature_import",
        "literature_import_manual",
    ] {
        assert!(
            curate_names.contains(&expected),
            "curate mode missing `{expected}`: {curate_names:?}"
        );
    }
    for forbidden in ["wiki_purge", "wiki_detach", "bib_empty_trash"] {
        assert!(
            !curate_names.contains(&forbidden),
            "curate mode must hide `{forbidden}`"
        );
    }
    let wiki_delete_meta = curate_tools
        .iter()
        .find(|t| t["name"] == "wiki_delete")
        .unwrap();
    assert_eq!(wiki_delete_meta["annotations"]["readOnlyHint"], false);
    assert_eq!(wiki_delete_meta["annotations"]["destructiveHint"], true);

    // 2a. Wiki create + soft-delete succeed; wiki_purge is blocked in curate mode.
    let created = mcp_call(
        mcp_url.clone(),
        auth.clone(),
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "wiki_create",
                "arguments": {
                    "title": "Curated MCP Note",
                    "content": "Initial curated observation."
                }
            }
        }),
    )
    .await;
    assert_eq!(created["result"]["isError"], false, "{created}");
    let created_json: Value =
        serde_json::from_str(created["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    let created_id = created_json["id"].as_str().unwrap().to_string();

    let blocked_purge = mcp_call(
        mcp_url.clone(),
        auth.clone(),
        json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "wiki_purge",
                "arguments": { "id": created_id }
            }
        }),
    )
    .await;
    assert_eq!(blocked_purge["result"]["isError"], true);
    assert!(
        blocked_purge["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("full")
    );

    // 2b. Bib collection create + trash succeed; erase is blocked in curate mode.
    let col_created = mcp_call(
        mcp_url.clone(),
        auth.clone(),
        json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": {
                "name": "bib_create_collection",
                "arguments": { "name": "MCP Curated Papers" }
            }
        }),
    )
    .await;
    assert_eq!(col_created["result"]["isError"], false, "{col_created}");
    let col_json: Value = serde_json::from_str(
        col_created["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let col_id = col_json["collection_id"].as_str().unwrap().to_string();

    let trashed = mcp_call(
        mcp_url.clone(),
        auth.clone(),
        json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": {
                "name": "bib_manage_collection",
                "arguments": { "collection_id": col_id, "action": "trash" }
            }
        }),
    )
    .await;
    assert_eq!(trashed["result"]["isError"], false, "{trashed}");

    let blocked_erase = mcp_call(
        mcp_url.clone(),
        auth.clone(),
        json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "tools/call",
            "params": {
                "name": "bib_manage_collection",
                "arguments": { "collection_id": col_id, "action": "erase" }
            }
        }),
    )
    .await;
    assert_eq!(blocked_erase["result"]["isError"], true);
    assert!(
        blocked_erase["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("full")
    );

    // 2c. bib_export works inline over MCP and blocks VFS output_path writes.
    let inline_export = mcp_call(
        mcp_url.clone(),
        auth.clone(),
        json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "tools/call",
            "params": {
                "name": "bib_export",
                "arguments": { "format": "bibtex" }
            }
        }),
    )
    .await;
    assert_eq!(inline_export["result"]["isError"], false, "{inline_export}");
    let blocked_vfs_export = mcp_call(
        mcp_url.clone(),
        auth.clone(),
        json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": {
                "name": "bib_export",
                "arguments": { "output_path": "/escape.bib" }
            }
        }),
    )
    .await;
    assert_eq!(blocked_vfs_export["result"]["isError"], true);

    // 3. Domain toggle: disable Wiki writes while keeping Bib writes enabled.
    http.put(format!("{base}/config/runtime.mcp"))
        .header("Authorization", &auth)
        .json(&json!({ "enable_wiki_write": false }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let wiki_disabled_call = mcp_call(
        mcp_url.clone(),
        auth.clone(),
        json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "tools/call",
            "params": {
                "name": "wiki_create",
                "arguments": { "title": "Should Fail", "content": "x" }
            }
        }),
    )
    .await;
    assert_eq!(wiki_disabled_call["result"]["isError"], true);

    // 4. Full mode unlocks permanent cleanup (wiki_purge & collection erase).
    http.put(format!("{base}/config/runtime.mcp"))
        .header("Authorization", &auth)
        .json(&json!({ "access_mode": "full", "enable_wiki_write": true }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let erased = mcp_call(
        mcp_url.clone(),
        auth.clone(),
        json!({
            "jsonrpc": "2.0",
            "id": 12,
            "method": "tools/call",
            "params": {
                "name": "bib_manage_collection",
                "arguments": { "collection_id": col_id, "action": "erase" }
            }
        }),
    )
    .await;
    assert_eq!(erased["result"]["isError"], false, "{erased}");

    let purged = mcp_call(
        mcp_url.clone(),
        auth.clone(),
        json!({
            "jsonrpc": "2.0",
            "id": 13,
            "method": "tools/call",
            "params": {
                "name": "wiki_purge",
                "arguments": { "id": created_id }
            }
        }),
    )
    .await;
    assert_eq!(purged["result"]["isError"], false, "{purged}");

    // 5. Per-session ACP relay isolation: reset direct /mcp back to read_only,
    //    then verify one ACP session with `curate` can write while another
    //    `read_only` session on the same gateway cannot.
    http.put(format!("{base}/config/runtime.mcp"))
        .header("Authorization", &auth)
        .json(&json!({ "access_mode": "read_only" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    let harness: Value = http
        .post(format!("{base}/acp/harnesses"))
        .header("Authorization", &auth)
        .json(&json!({
            "name": "MCP Policy Harness",
            "command": "sh",
            "args": ["-c", "cat"],
            "attach_mcp": true,
            "mcp_access": "read_only"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let harness_id = harness["id"].as_str().unwrap();

    let sess_ro: Value = http
        .post(format!("{base}/acp/sessions"))
        .header("Authorization", &auth)
        .json(&json!({
            "harness_id": harness_id,
            "title": "RO Session",
            "attach_mcp": true,
            "mcp_access": "read_only",
            "auto_start": false
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let sess_ro_id = sess_ro["id"].as_str().unwrap().to_string();

    let sess_curate: Value = http
        .post(format!("{base}/acp/sessions"))
        .header("Authorization", &auth)
        .json(&json!({
            "harness_id": harness_id,
            "title": "Curate Session",
            "attach_mcp": true,
            "mcp_access": "curate",
            "auto_start": false
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let sess_curate_id = sess_curate["id"].as_str().unwrap().to_string();

    let target = std::collections::BTreeSet::from([acp::mcp::relay::RelayTarget::Builtin(
        acp::mcp::relay::BUILTIN_RESEARCH.to_string(),
    )]);
    let tok_ro = daemon
        .acp
        .relay()
        .grants
        .grant(&sess_ro_id, target.clone())
        .await
        .unwrap();
    let tok_curate = daemon
        .acp
        .relay()
        .grants
        .grant(&sess_curate_id, target)
        .await
        .unwrap();

    // RO session cannot call wiki_create via relay.
    let ro_create = mcp_call(
        relay_url.clone(),
        format!("Bearer {tok_ro}"),
        json!({
            "jsonrpc": "2.0",
            "id": 20,
            "method": "tools/call",
            "params": {
                "name": "wiki_create",
                "arguments": { "title": "RO Relay Attempt", "content": "nope" }
            }
        }),
    )
    .await;
    assert_eq!(ro_create["result"]["isError"], true);

    // Curate session CAN call wiki_create via relay even while direct /mcp is read_only.
    let curate_create = mcp_call(
        relay_url.clone(),
        format!("Bearer {tok_curate}"),
        json!({
            "jsonrpc": "2.0",
            "id": 21,
            "method": "tools/call",
            "params": {
                "name": "wiki_create",
                "arguments": { "title": "Curate Relay Note", "content": "allowed" }
            }
        }),
    )
    .await;
    assert_eq!(curate_create["result"]["isError"], false, "{curate_create}");

    // Upgrading RO session via PATCH immediately grants curate access on the relay.
    http.patch(format!("{base}/acp/sessions/{sess_ro_id}"))
        .header("Authorization", &auth)
        .json(&json!({ "mcp_access": "curate" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let upgraded_create = mcp_call(
        relay_url.clone(),
        format!("Bearer {tok_ro}"),
        json!({
            "jsonrpc": "2.0",
            "id": 22,
            "method": "tools/call",
            "params": {
                "name": "wiki_create",
                "arguments": { "title": "Upgraded Relay Note", "content": "now allowed" }
            }
        }),
    )
    .await;
    assert_eq!(
        upgraded_create["result"]["isError"], false,
        "{upgraded_create}"
    );

    tokio::time::timeout(Duration::from_secs(10), daemon.stop())
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn acp_dispatch_packs_context_refs_and_auto_attaches_wiki_canvas_cell() {
    let daemon = start_mock_gateway("unused").await;
    let base = format!("http://{}/api/v1", daemon.addr);
    let http = reqwest::Client::new();
    let auth = format!("Bearer {}", daemon.token);

    // 1. Seed a Wiki entry with an anchor cell, a VFS file, and a local Bib article.
    let entry: Value = http
        .post(format!("{base}/wiki/entries"))
        .header("Authorization", &auth)
        .json(&json!({
            "title": "Competing Hypotheses Canvas",
            "content": "Hypothesis A: effect driven by disease state rather than batch."
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let entry_id = entry["id"].as_str().unwrap().to_string();
    let initial_doc: Value = http
        .get(format!("{base}/wiki/entries/{entry_id}/cells"))
        .header("Authorization", &auth)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let initial_mtime = initial_doc["mtime"].as_i64().unwrap();
    let saved_doc: Value = http
        .put(format!("{base}/wiki/entries/{entry_id}/cells"))
        .header("Authorization", &auth)
        .json(&json!({
            "mtime": initial_mtime,
            "cells": [
                {
                    "kind": "md",
                    "body": "Hypothesis A: effect driven by disease state rather than batch."
                }
            ]
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let anchor_cell_id = saved_doc["cells"][0]["id"].as_str().unwrap().to_string();
    assert!(!anchor_cell_id.is_empty());

    daemon
        .infra
        .workspace
        .write_bytes("cohort_a.tsv", b"donor\tbatch\nD1\tB1\n".to_vec())
        .await
        .unwrap();

    let mut article =
        bib_types::Article::new("art-cohort-1", "Independent Cohort Validation Study");
    article.year = Some(2025);
    article.journal = Some("Nature Genetics".into());
    daemon.infra.bib.bib.upsert_article(&article).await.unwrap();
    let citekey = daemon
        .infra
        .bib
        .bib
        .get_article("art-cohort-1")
        .await
        .unwrap()
        .unwrap()
        .citekey
        .expect("saved article should receive a citekey");

    // 2. Register a mock external ACP harness that validates the packed Research
    //    Context header (Wiki summary, Bib citekey, VFS path, MCP hint) on turn 1
    //    and handles a follow-up turn 2.
    let script = r#"
        IFS= read -r init_line
        printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentInfo":{"name":"ctx-mock","title":"Context Mock","version":"1.0"},"agentCapabilities":{"mcpCapabilities":{"http":true},"sessionCapabilities":{"close":{}}},"authMethods":[]}}'
        IFS= read -r new_line
        printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"ext-ctx-1"}}'
        IFS= read -r prompt_1
        case "$prompt_1" in
            *'Autonomics Research Context'*'Competing Hypotheses Canvas'*'Independent Cohort Validation Study'*'cohort_a.tsv'*'wiki_attach_artifact'*)
                ;;
            *)
                exit 7
                ;;
        esac
        printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"ext-ctx-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Verified cohort independence."}}}}'
        printf '%s\n' '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}'
        IFS= read -r prompt_2
        printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"ext-ctx-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Follow-up sensitivity check passed."}}}}'
        printf '%s\n' '{"jsonrpc":"2.0","id":4,"result":{"stopReason":"end_turn"}}'
        IFS= read -r close_line
        printf '%s\n' '{"jsonrpc":"2.0","id":5,"result":{}}'
    "#;

    http.post(format!("{base}/acp/harnesses"))
        .header("Authorization", &auth)
        .json(&json!({
            "name": "Context Mock Harness",
            "preset": "codex",
            "command": "sh",
            "args": ["-c", script],
            "env": {},
            "env_remove": [],
            "permission_mode": "auto_allow_workspace",
            "attach_mcp": true,
            "enabled": true
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    // 3. Execute acp_dispatch wired to the live SharedInfra sources.
    let caller = agentik_types::AgentPath::try_from("/root/researcher").unwrap();
    let tools = runtime::acp_tools::acp_tools_with_context(
        daemon.infra.acp_manager(),
        &caller,
        runtime::acp_tools::AcpContextSources {
            wiki: Some(daemon.infra.wiki.clone()),
            bib: Some(daemon.infra.bib.clone()),
            workspace: Some(daemon.infra.workspace.clone()),
            browser_downloads: Some(daemon.infra.browser_downloads.clone()),
        },
    );
    let dispatch = tools
        .iter()
        .find(|t| t.definition.name == "acp_dispatch")
        .unwrap();

    let turn1_res = dispatch
        .implementation
        .execute(json!({
            "harness": "Context Mock Harness",
            "title": "Batch vs Disease check",
            "wiki_entry_id": entry_id,
            "near_cell_id": anchor_cell_id,
            "edge_label": "verifies",
            "context_refs": {
                "wiki_entries": ["Competing Hypotheses Canvas"],
                "bib_citekeys": [citekey],
                "file_paths": ["cohort_a.tsv"]
            },
            "task": "Verify whether batch confounds disease status."
        }))
        .await
        .unwrap();
    assert!(
        !turn1_res.is_error.unwrap_or(false),
        "turn 1 failed: {}",
        turn1_res.text_content()
    );
    let turn1: Value = serde_json::from_str(&turn1_res.text_content()).unwrap();
    let session_id = turn1["session_id"].as_str().unwrap().to_string();
    assert_eq!(turn1["assistant_text"], "Verified cohort independence.");
    assert_eq!(turn1["mcp_attached"], true);
    assert_eq!(turn1["context_packed"]["mcp_hint_included"], true);
    assert_eq!(
        turn1["context_packed"]["bib_citekeys_packed"],
        json!([citekey])
    );
    assert_eq!(
        turn1["context_packed"]["file_paths_packed"],
        json!(["cohort_a.tsv"])
    );
    assert_eq!(turn1["wiki_attach"]["already_attached"], false);
    let acp_cell_id = turn1["wiki_attach"]["cell_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(turn1["wiki_attach"]["edge_id"].as_str().is_some());

    // 4. Verify the Wiki 2D canvas now holds the live `acp` cell, the labeled edge
    //    from anchor_cell_id, and the auto-synced transcript!
    let synced_doc = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let doc: Value = http
                .get(format!("{base}/wiki/entries/{entry_id}/cells"))
                .header("Authorization", &auth)
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json()
                .await
                .unwrap();
            let maybe_cell = doc["cells"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["id"] == acp_cell_id);
            if let Some(cell) = maybe_cell
                && cell["body"]["transcript"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("Verified cohort independence.")
            {
                break doc;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("timed out waiting for auto-attached wiki acp cell transcript sync");

    let edges = synced_doc["edges"].as_array().unwrap();
    assert!(
        edges.iter().any(|e| {
            e["from_cell_id"] == anchor_cell_id
                && e["to_cell_id"] == acp_cell_id
                && e["label"] == "verifies"
        }),
        "expected labeled edge from anchor cell to acp cell: {edges:?}"
    );

    // 5. Follow-up dispatch on the same session_id is idempotent (no duplicate acp cell).
    let turn2_res = dispatch
        .implementation
        .execute(json!({
            "session_id": session_id,
            "wiki_entry_id": entry_id,
            "task": "Run sensitivity check."
        }))
        .await
        .unwrap();
    let turn2: Value = serde_json::from_str(&turn2_res.text_content()).unwrap();
    assert_eq!(turn2["wiki_attach"]["already_attached"], true);
    assert_eq!(turn2["wiki_attach"]["cell_id"], acp_cell_id);

    let after_doc: Value = http
        .get(format!("{base}/wiki/entries/{entry_id}/cells"))
        .header("Authorization", &auth)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let acp_cell_count = after_doc["cells"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["kind"] == "acp")
        .count();
    assert_eq!(acp_cell_count, 1);

    tokio::time::timeout(Duration::from_secs(10), daemon.stop())
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn acp_startup_error_persists_error_event_and_details() {
    let daemon = start_mock_gateway("unused").await;
    let base = format!("http://{}/api/v1", daemon.addr);
    let http = reqwest::Client::new();
    let auth = format!("Bearer {}", daemon.token);

    let failing_script = r#"
        IFS= read -r init_line
        printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentInfo":{"name":"failing-acp","version":"0.1"},"agentCapabilities":{"mcpCapabilities":{"http":true}},"authMethods":[]}}'
        IFS= read -r new_line
        printf '%s\n' '{"jsonrpc":"2.0","id":2,"error":{"code":-32603,"message":"Internal error","data":{"details":"mcp-client(autonomics): initial connection or tool synchronization failed"}}}'
    "#;

    let harness: Value = http
        .post(format!("{base}/acp/harnesses"))
        .header("Authorization", &auth)
        .json(&json!({
            "name": "Failing Startup Harness",
            "command": "sh",
            "args": ["-c", failing_script],
            "attach_mcp": false,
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
    let harness_id = harness["id"].as_str().unwrap();

    let session: Value = http
        .post(format!("{base}/acp/sessions"))
        .header("Authorization", &auth)
        .json(&json!({ "harness_id": harness_id }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let session_id = session["id"].as_str().unwrap();

    let prompt_resp = http
        .post(format!("{base}/acp/sessions/{session_id}/prompt"))
        .header("Authorization", &auth)
        .json(&json!({ "text": "hello" }))
        .send()
        .await
        .unwrap();
    assert_eq!(prompt_resp.status(), reqwest::StatusCode::BAD_GATEWAY);
    let prompt_err: Value = prompt_resp.json().await.unwrap();
    let expected = "protocol error: Internal error: mcp-client(autonomics): initial connection or tool synchronization failed (code -32603)";
    assert_eq!(prompt_err["error"], expected);

    // The error must be persisted into the session's timeline as an `"error"`
    // event (so the UI renders it in the session message list, not only a toast).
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
    assert_eq!(detail["status"], "error");
    assert_eq!(detail["last_error"], expected);
    let error_events: Vec<&Value> = detail["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|ev| ev["kind"] == "error")
        .collect();
    assert_eq!(error_events.len(), 1, "events: {:?}", detail["events"]);
    assert_eq!(error_events[0]["payload"]["message"], expected);

    tokio::time::timeout(Duration::from_secs(10), daemon.stop())
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn acp_create_session_auto_start_loads_models_without_prompt() {
    let daemon = start_mock_gateway("unused").await;
    let base = format!("http://{}/api/v1", daemon.addr);
    let http = reqwest::Client::new();
    let auth = format!("Bearer {}", daemon.token);

    let script = r#"
        IFS= read -r init_line
        printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentInfo":{"name":"model-acp","version":"1.0"},"agentCapabilities":{"sessionCapabilities":{"close":{}}},"authMethods":[]}}'
        IFS= read -r new_line
        printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"ext-models-1","configOptions":[{"id":"model","name":"Model","category":"model","type":"select","currentValue":"deepseek-v4-flash","options":[{"group":"deepseek-official","name":"DeepSeek","options":[{"value":"deepseek-v4-flash","name":"deepseek-v4-flash"},{"value":"deepseek-v4-pro","name":"deepseek-v4-pro"}]}]},{"id":"reasoning_effort","name":"Reasoning effort","category":"thought_level","type":"select","currentValue":"high","options":[{"value":"low","name":"Low"},{"value":"high","name":"High"}]}]}}'
        while IFS= read -r req; do
            case "$req" in
                *'"method":"session/close"'*)
                    req_id=$(printf '%s' "$req" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
                    printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$req_id"
                    exit 0
                    ;;
            esac
        done
    "#;

    let harness: Value = http
        .post(format!("{base}/acp/harnesses"))
        .header("Authorization", &auth)
        .json(&json!({
            "name": "Auto Start Model Harness",
            "command": "sh",
            "args": ["-c", script],
            "attach_mcp": false,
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
    let harness_id = harness["id"].as_str().unwrap();

    // Creating a session with `auto_start: true` warms up the harness in the
    // background so models & effort load automatically before any prompt.
    let created: Value = http
        .post(format!("{base}/acp/sessions"))
        .header("Authorization", &auth)
        .json(&json!({
            "harness_id": harness_id,
            "auto_start": true
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let session_id = created["id"].as_str().unwrap().to_string();

    // Calling `/start` immediately coalesces with the in-flight warm-up and
    // returns the hydrated SessionDetail once models are discovered.
    let started: Value = http
        .post(format!("{base}/acp/sessions/{session_id}/start"))
        .header("Authorization", &auth)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(started["status"], "idle");
    assert_eq!(started["live"], true);
    let model_opt = started["config_options"]
        .as_array()
        .unwrap()
        .iter()
        .find(|opt| opt["id"] == "model")
        .expect("model config option should be populated automatically");
    assert_eq!(model_opt["current_value"], "deepseek-v4-flash");
    let option_names: Vec<&str> = model_opt["options"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|o| o["name"].as_str())
        .collect();
    assert_eq!(option_names, vec!["deepseek-v4-flash", "deepseek-v4-pro"]);

    tokio::time::timeout(Duration::from_secs(10), daemon.stop())
        .await
        .unwrap();
}

/// `POST /acp/sessions/{id}/handoff` moves a chat to another harness: the
/// transcript stays, the next prompt carries it to the new harness once, and
/// the divider records the switch.
#[tokio::test]
async fn acp_handoff_switches_harness_and_carries_context_once() {
    let daemon = start_mock_gateway("unused").await;
    let base = format!("http://{}/api/v1", daemon.addr);
    let http = reqwest::Client::new();
    let auth = format!("Bearer {}", daemon.token);

    let script = r#"
        IFS= read -r init_line
        printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentInfo":{"name":"handoff-mock","version":"1.0"},"agentCapabilities":{"sessionCapabilities":{"close":{}}},"authMethods":[]}}'
        while IFS= read -r req; do
            case "$req" in
                *'"method":"session/prompt"'*)
                    printf '%s\n' "$req" >> "$HANDOFF_LOG"
                    req_id=$(printf '%s' "$req" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
                    printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"x","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"ok"}}}}}'
                    printf '{"jsonrpc":"2.0","id":%s,"result":{"stopReason":"end_turn"}}\n' "$req_id"
                    ;;
                *)
                    req_id=$(printf '%s' "$req" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
                    if [ -n "$req_id" ]; then
                        case "$req" in
                            *'"method":"session/new"'*)
                                printf '{"jsonrpc":"2.0","id":%s,"result":{"sessionId":"%s"}}\n' "$req_id" "$NAME"
                                ;;
                            *) printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$req_id" ;;
                        esac
                    fi
                    ;;
            esac
        done
    "#;

    let log = std::env::temp_dir().join(format!("acp-handoff-{}.log", uuid::Uuid::new_v4()));
    let mut harness_ids = Vec::new();
    for name in ["Alpha", "Beta"] {
        let harness: Value = http
            .post(format!("{base}/acp/harnesses"))
            .header("Authorization", &auth)
            .json(&json!({
                "name": name,
                "command": "sh",
                "args": ["-c", script],
                "env": { "NAME": name, "HANDOFF_LOG": log.display().to_string() },
                "attach_mcp": false,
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
        harness_ids.push(harness["id"].as_str().unwrap().to_string());
    }

    let created: Value = http
        .post(format!("{base}/acp/sessions"))
        .header("Authorization", &auth)
        .json(&json!({ "harness_id": harness_ids[0] }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let session_id = created["id"].as_str().unwrap().to_string();
    assert!(created["handoff"].is_null(), "a fresh chat owes nothing");

    let prompt = |text: &str| {
        let http = http.clone();
        let url = format!("{base}/acp/sessions/{session_id}/prompt");
        let auth = auth.clone();
        let body = json!({ "text": text }).to_string();
        async move {
            http.post(url)
                .header("Authorization", auth)
                .header("Content-Type", "application/json")
                .body(body)
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json::<Value>()
                .await
                .unwrap()
        }
    };
    let settled = |turn_id: String| {
        let http = http.clone();
        let url = format!("{base}/acp/sessions/{session_id}");
        let auth = auth.clone();
        async move {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            loop {
                let detail: Value = http
                    .get(&url)
                    .header("Authorization", &auth)
                    .send()
                    .await
                    .unwrap()
                    .json()
                    .await
                    .unwrap();
                if detail["events"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|event| event["kind"] == "turn_end" && event["turn_id"] == turn_id)
                {
                    return detail;
                }
                assert!(tokio::time::Instant::now() < deadline, "turn never settled");
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        }
    };

    let first = prompt("question on Alpha").await;
    settled(first["turn_id"].as_str().unwrap().to_string()).await;

    let handoff_url = format!("{base}/acp/sessions/{session_id}/handoff");
    let same = http
        .post(&handoff_url)
        .header("Authorization", &auth)
        .json(&json!({ "harness_id": harness_ids[0] }))
        .send()
        .await
        .unwrap();
    assert_eq!(same.status(), reqwest::StatusCode::BAD_REQUEST);

    let switched: Value = http
        .post(&handoff_url)
        .header("Authorization", &auth)
        .json(&json!({ "harness_id": harness_ids[1] }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(switched["id"], session_id);
    assert_eq!(switched["harness_id"], harness_ids[1]);
    assert_eq!(switched["external_session_id"], json!(null));
    assert_eq!(switched["handoff"]["context_pending"], true);
    assert_eq!(switched["handoff"]["from_harness_id"], harness_ids[0]);
    let divider = switched["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|event| event["kind"] == "harness_switched")
        .expect("switch divider");
    assert_eq!(divider["payload"]["to_harness_name"], "Beta");
    assert_eq!(divider["payload"]["restored"], false);

    let second = prompt("question on Beta").await;
    let after = settled(second["turn_id"].as_str().unwrap().to_string()).await;
    assert_eq!(after["external_session_id"], "Beta");
    assert_eq!(after["handoff"]["context_pending"], false);

    let third = prompt("follow-up on Beta").await;
    settled(third["turn_id"].as_str().unwrap().to_string()).await;

    let log_text = std::fs::read_to_string(&log).unwrap();
    let _ = std::fs::remove_file(&log);
    let lines: Vec<&str> = log_text.lines().collect();
    assert_eq!(lines.len(), 3);
    assert!(!lines[0].contains("Conversation context carried over"));
    assert!(lines[1].contains("Conversation context carried over"));
    assert!(lines[1].contains("question on Alpha"));
    assert!(lines[1].contains("question on Beta"));
    assert!(!lines[2].contains("Conversation context carried over"));

    tokio::time::timeout(Duration::from_secs(10), daemon.stop())
        .await
        .unwrap();
}
