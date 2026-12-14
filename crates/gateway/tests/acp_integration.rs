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
