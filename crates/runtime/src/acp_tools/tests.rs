use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agentik_core::tools::{ExecutionMode, ProgressLog, ToolContext, ToolRegistration};
use serde_json::{Value, json};

use super::{acp_tools, sanitize_workspace_name, truncate_chars};

fn find_tool<'a>(tools: &'a [ToolRegistration], name: &str) -> &'a ToolRegistration {
    tools
        .iter()
        .find(|t| t.definition.name == name)
        .unwrap_or_else(|| panic!("missing tool `{name}`"))
}

fn parse_tool_json(result: &agentik_sdk::types::ToolResult) -> Value {
    assert!(
        !result.is_error.unwrap_or(false),
        "expected tool success, got error: {}",
        result.text_content()
    );
    serde_json::from_str(&result.text_content())
        .unwrap_or_else(|e| panic!("invalid JSON output ({e}): {}", result.text_content()))
}

#[test]
fn sanitize_workspace_name_and_truncate_chars_handle_edge_cases() {
    assert_eq!(
        sanitize_workspace_name("  RNA Seq / Cohort #1  ").as_deref(),
        Some("RNA-Seq-Cohort-1")
    );
    assert_eq!(sanitize_workspace_name(".."), None);
    assert_eq!(sanitize_workspace_name("   "), None);

    let (short, truncated) = truncate_chars("你好世界abc", 3);
    assert_eq!(short, "你好世");
    assert!(truncated);
    let (full, truncated) = truncate_chars("hello", 10);
    assert_eq!(full, "hello");
    assert!(!truncated);
}

#[tokio::test]
async fn acp_tools_registers_expected_surface_only_when_manager_installed() {
    let caller = agentik_types::AgentPath::try_from("/root/researcher").unwrap();
    assert!(acp_tools(None, &caller).is_empty());

    let dir = tempfile::tempdir().unwrap();
    let storage = acp::AcpStorage::open_in_memory().await.unwrap();
    let manager = acp::AcpManager::new(storage, dir.path().to_path_buf(), None)
        .await
        .unwrap();

    let tools = acp_tools(Some(manager), &caller);
    let names: Vec<&str> = tools.iter().map(|t| t.definition.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "acp_list_harnesses",
            "acp_list_sessions",
            "acp_dispatch",
            "acp_get_session",
            "acp_control_session",
        ]
    );
    assert_eq!(
        find_tool(&tools, "acp_dispatch")
            .implementation
            .execution_mode(),
        ExecutionMode::Async
    );
    assert_eq!(
        find_tool(&tools, "acp_list_harnesses")
            .implementation
            .execution_mode(),
        ExecutionMode::Sync
    );
}

#[tokio::test]
async fn acp_list_harnesses_filters_disabled_and_never_leaks_env() {
    let dir = tempfile::tempdir().unwrap();
    let storage = acp::AcpStorage::open_in_memory().await.unwrap();
    let manager = acp::AcpManager::new(storage, dir.path().to_path_buf(), None)
        .await
        .unwrap();

    manager
        .create_harness(&acp::HarnessInput {
            name: "Bio Codex".into(),
            preset: Some("codex".into()),
            command: "sh".into(),
            args: vec![],
            env: BTreeMap::from([("SECRET_API_KEY".into(), "super-secret-value".into())]),
            env_remove: vec![],
            default_cwd: None,
            auth_method: None,
            permission_mode: acp::PermissionMode::AutoAllowWorkspace,
            description: Some("Fast statistical scripting".into()),
            tags: vec!["python".into(), "stats".into()],
            attach_mcp: true,
            mcp_access: acp::McpAccessMode::ReadOnly,
            enabled: true,
        })
        .await
        .unwrap();
    manager
        .create_harness(&acp::HarnessInput {
            name: "Disabled Harness".into(),
            preset: None,
            command: "sh".into(),
            args: vec![],
            env: BTreeMap::new(),
            env_remove: vec![],
            default_cwd: None,
            auth_method: None,
            permission_mode: acp::PermissionMode::Ask,
            description: None,
            tags: vec![],
            attach_mcp: false,
            mcp_access: acp::McpAccessMode::ReadOnly,
            enabled: false,
        })
        .await
        .unwrap();

    let caller = agentik_types::AgentPath::try_from("/root/researcher").unwrap();
    let tools = acp_tools(Some(manager), &caller);
    let list_tool = find_tool(&tools, "acp_list_harnesses");

    let res = list_tool.implementation.execute(json!({})).await.unwrap();
    assert!(!res.text_content().contains("super-secret-value"));
    let body = parse_tool_json(&res);
    assert_eq!(body["count"], 1);
    assert_eq!(body["harnesses"][0]["name"], "Bio Codex");
    assert_eq!(
        body["harnesses"][0]["description"],
        "Fast statistical scripting"
    );
    assert_eq!(body["harnesses"][0]["tags"], json!(["python", "stats"]));

    let all_res = list_tool
        .implementation
        .execute(json!({ "include_disabled": true }))
        .await
        .unwrap();
    let all_body = parse_tool_json(&all_res);
    assert_eq!(all_body["count"], 2);
}

#[cfg(unix)]
#[tokio::test]
async fn acp_dispatch_full_lifecycle_workspace_clamping_followup_and_control() {
    let dir = tempfile::tempdir().unwrap();
    let storage = acp::AcpStorage::open_in_memory().await.unwrap();
    let manager = acp::AcpManager::new(storage, dir.path().to_path_buf(), None)
        .await
        .unwrap();

    let script = r#"
        IFS= read -r init_line
        printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentInfo":{"name":"bio-mock","title":"Bio Mock","version":"1.0"},"agentCapabilities":{"sessionCapabilities":{"close":{}}},"authMethods":[]}}'
        IFS= read -r new_line
        printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"ext-bio-1","configOptions":[{"id":"model","name":"Model","category":"model","currentValue":"fast","options":[{"value":"fast","name":"Fast"},{"value":"deep","name":"Deep"}]}]}}'
        IFS= read -r prompt_1
        printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"ext-bio-1","update":{"sessionUpdate":"plan","entries":[{"content":"Run DESeq2","status":"completed"}]}}}'
        printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"ext-bio-1","update":{"sessionUpdate":"tool_call","toolCallId":"tc-1","title":"Run DESeq2 script","kind":"execute","status":"completed","locations":[{"path":"results/deseq2.tsv"}]}}}'
        printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"ext-bio-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Turn 1 complete: 42 DEGs found."}}}}'
        printf '%s\n' '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}'
        IFS= read -r prompt_2
        printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"ext-bio-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Turn 2 complete: volcano plot saved."}}}}'
        printf '%s\n' '{"jsonrpc":"2.0","id":4,"result":{"stopReason":"end_turn"}}'
        IFS= read -r cfg_req
        printf '%s\n' '{"jsonrpc":"2.0","id":5,"result":{"configOptions":[{"id":"model","name":"Model","category":"model","currentValue":"deep","options":[{"value":"fast","name":"Fast"},{"value":"deep","name":"Deep"}]}]}}'
        IFS= read -r close_req
        printf '%s\n' '{"jsonrpc":"2.0","id":6,"result":{}}'
    "#;

    let harness = manager
        .create_harness(&acp::HarnessInput {
            name: "Bio Runner".into(),
            preset: Some("codex".into()),
            command: "sh".into(),
            args: vec!["-c".into(), script.into()],
            env: BTreeMap::new(),
            env_remove: vec![],
            default_cwd: None,
            auth_method: None,
            permission_mode: acp::PermissionMode::AutoAllowWorkspace,
            description: Some("Runs DESeq2 and R scripts".into()),
            tags: vec!["bioinformatics".into()],
            attach_mcp: false,
            mcp_access: acp::McpAccessMode::ReadOnly,
            enabled: true,
        })
        .await
        .unwrap();

    let caller = agentik_types::AgentPath::try_from("/root/researcher").unwrap();
    let tools = acp_tools(Some(manager.clone()), &caller);
    let dispatch = find_tool(&tools, "acp_dispatch");
    let list_sessions = find_tool(&tools, "acp_list_sessions");
    let get_session = find_tool(&tools, "acp_get_session");
    let control = find_tool(&tools, "acp_control_session");

    // 1. Dispatch turn 1 requesting AutoAllowAll (must clamp to AutoAllowWorkspace)
    //    and a managed workspace folder.
    let progress_buf = Arc::new(Mutex::new(ProgressLog::new()));
    let ctx = ToolContext {
        output: Some(progress_buf.clone()),
        ..ToolContext::default()
    };
    let turn1_res = dispatch
        .implementation
        .execute_with_context(
            json!({
                "harness": "Bio Runner",
                "title": "DESeq2 cohort check",
                "workspace_name": "Cohort A / Run 1",
                "permission_mode": "auto_allow_all",
                "wiki_entry_id": "wiki-entry-42",
                "task": "Run differential expression on cohort A."
            }),
            &ctx,
        )
        .await
        .unwrap();
    let turn1 = parse_tool_json(&turn1_res);
    let session_id = turn1["session_id"].as_str().unwrap().to_string();

    assert_eq!(turn1["harness_id"], harness.id);
    assert_eq!(turn1["permission_mode"], "auto_allow_workspace");
    assert_eq!(turn1["permission_clamped_to_harness_max"], true);
    assert_eq!(turn1["wiki_entry_id"], "wiki-entry-42");
    assert_eq!(turn1["stop_reason"], "end_turn");
    assert_eq!(turn1["assistant_text"], "Turn 1 complete: 42 DEGs found.");
    assert_eq!(turn1["touched_paths"], json!(["results/deseq2.tsv"]));
    let expected_ws = dir
        .path()
        .join("workspaces")
        .join("Cohort-A-Run-1")
        .canonicalize()
        .unwrap();
    assert_eq!(turn1["cwd"], expected_ws.display().to_string());

    // Live metadata and progress records were populated during execution.
    let meta = ctx.metadata.lock().unwrap().clone();
    assert_eq!(meta["kind"], "acp_dispatch");
    assert_eq!(meta["session_id"], session_id);
    let progress_records = progress_buf.lock().unwrap().snapshot();
    assert!(
        progress_records
            .iter()
            .any(|r| r.label.as_deref() == Some("Run DESeq2 script")),
        "expected tool call progress record: {progress_records:?}"
    );
    assert!(
        progress_records
            .iter()
            .any(|r| r.kind == "finished" && r.status.as_deref() == Some("success")),
        "expected finished progress record: {progress_records:?}"
    );

    // 2. Follow-up turn reuses the same live session.
    let turn2_res = dispatch
        .implementation
        .execute(json!({
            "session_id": session_id,
            "task": "Generate volcano plot."
        }))
        .await
        .unwrap();
    let turn2 = parse_tool_json(&turn2_res);
    assert_eq!(turn2["session_id"], session_id);
    assert_eq!(
        turn2["assistant_text"],
        "Turn 2 complete: volcano plot saved."
    );

    // 3. acp_list_sessions filters by wiki_entry_id and only_mine.
    let sessions_res = list_sessions
        .implementation
        .execute(json!({
            "wiki_entry_id": "wiki-entry-42",
            "only_mine": true
        }))
        .await
        .unwrap();
    let sessions_json = parse_tool_json(&sessions_res);
    assert_eq!(sessions_json["total_matched"], 1);
    assert_eq!(sessions_json["sessions"][0]["id"], session_id);
    assert_eq!(
        sessions_json["sessions"][0]["created_by_agent"],
        "/root/researcher"
    );

    // 4. acp_get_session filters events by kind.
    let detail_res = get_session
        .implementation
        .execute(json!({
            "session_id": session_id,
            "kinds": ["assistant_message"]
        }))
        .await
        .unwrap();
    let detail_json = parse_tool_json(&detail_res);
    assert_eq!(detail_json["events"].as_array().unwrap().len(), 2);

    // 5. acp_control_session updates live config option and stops session.
    let cfg_res = control
        .implementation
        .execute(json!({
            "session_id": session_id,
            "action": "set_config_option",
            "config_id": "model",
            "value": "deep"
        }))
        .await
        .unwrap();
    let cfg_json = parse_tool_json(&cfg_res);
    assert_eq!(cfg_json["config_options"][0]["current_value"], "deep");

    let stop_res = control
        .implementation
        .execute(json!({
            "session_id": session_id,
            "action": "stop"
        }))
        .await
        .unwrap();
    let stop_json = parse_tool_json(&stop_res);
    assert_eq!(stop_json["summary"]["status"], "stopped");
}

#[cfg(unix)]
#[tokio::test]
async fn acp_dispatch_abort_cancels_inflight_external_turn() {
    let dir = tempfile::tempdir().unwrap();
    let storage = acp::AcpStorage::open_in_memory().await.unwrap();
    let manager = acp::AcpManager::new(storage, dir.path().to_path_buf(), None)
        .await
        .unwrap();

    let script = r#"
        IFS= read -r init_line
        printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentInfo":{"name":"slow-mock","title":"Slow Mock","version":"1.0"},"agentCapabilities":{"sessionCapabilities":{"close":{}}},"authMethods":[]}}'
        IFS= read -r new_line
        printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"ext-slow-1"}}'
        IFS= read -r prompt_line
        # Wait for session/cancel notification and finish with stopReason=cancelled.
        while IFS= read -r line; do
            case "$line" in
                *'"method":"session/cancel"'*)
                    printf '%s\n' '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"cancelled"}}'
                    break
                    ;;
            esac
        done
        IFS= read -r close_line
        printf '%s\n' '{"jsonrpc":"2.0","id":4,"result":{}}'
    "#;

    let harness = manager
        .create_harness(&acp::HarnessInput {
            name: "Slow Mock".into(),
            preset: None,
            command: "sh".into(),
            args: vec!["-c".into(), script.into()],
            env: BTreeMap::new(),
            env_remove: vec![],
            default_cwd: None,
            auth_method: None,
            permission_mode: acp::PermissionMode::Ask,
            description: None,
            tags: vec![],
            attach_mcp: false,
            mcp_access: acp::McpAccessMode::ReadOnly,
            enabled: true,
        })
        .await
        .unwrap();

    let session = manager
        .create_session(acp::CreateSessionRequest {
            harness_id: harness.id,
            title: Some("Cancel test".into()),
            cwd: Some(dir.path().display().to_string()),
            additional_dirs: vec![],
            permission_mode: Some(acp::PermissionMode::Ask),
            attach_mcp: Some(false),
            mcp_access: None,
            created_by_agent: Some("/root/researcher".into()),
            wiki_entry_id: None,
            linked_skill_roots: vec![],
            standing_instructions: None,
            auto_start: false,
        })
        .await
        .unwrap();
    let sid = session.summary.id.clone();

    let caller = agentik_types::AgentPath::try_from("/root/researcher").unwrap();
    let tools = acp_tools(Some(manager.clone()), &caller);
    let dispatch_fn = Arc::clone(&find_tool(&tools, "acp_dispatch").implementation);

    let mut rx = manager.subscribe();
    let sid_for_task = sid.clone();
    let handle = tokio::spawn(async move {
        let _ = dispatch_fn
            .execute_with_context(
                json!({
                    "session_id": sid_for_task,
                    "task": "run a long task"
                }),
                &ToolContext::default(),
            )
            .await;
    });

    // Wait until the turn is actually running before aborting the background task.
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(detail) = manager.get_session(&sid).await
                && detail.summary.status == acp::SessionStatus::Running
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("session never entered running state");

    handle.abort();

    // The Drop guard should have cancelled the external turn cleanly.
    let stop_reason = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(acp::AcpGatewayEvent::TurnFinished {
                session_id,
                stop_reason,
                ..
            }) = rx.recv().await
                && session_id == sid
            {
                return stop_reason;
            }
        }
    })
    .await
    .expect("expected TurnFinished after task abort");
    assert_eq!(stop_reason, "cancelled");

    manager.stop_session(&sid).await.unwrap();
}
