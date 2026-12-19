//! End-to-end integration tests for the Gateway Host MCP registry, loopback
//! `/mcp-relay/*` engine (with Antigravity normalization and Origin rejection),
//! session `/mcp` drift view, and Skills discovery/install/uninstall APIs.

use gateway::testing::start_mock_gateway;
use serde_json::{Value, json};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn gateway_host_mcp_relay_and_skills_end_to_end() {
    let daemon = start_mock_gateway("unused").await;
    let client = reqwest::Client::builder()
        .default_headers({
            let mut h = reqwest::header::HeaderMap::new();
            h.insert(
                reqwest::header::AUTHORIZATION,
                format!("Bearer {}", daemon.token).parse().unwrap(),
            );
            h
        })
        .build()
        .unwrap();
    let base = format!("http://{}/api/v1", daemon.addr);

    // 1. Add a host MCP command server & verify masked details + stale version check.
    let add_resp = client
        .post(format!("{base}/acp/mcp/servers"))
        .json(&json!({
            "servers": [{
                "kind": "command",
                "name": "bio-tools",
                "command": "uvx",
                "args": ["bio-tools-mcp"],
                "env": [{ "key": "API_KEY", "value": "super-secret-value" }]
            }],
            "name_given": true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(add_resp.status(), 201);
    let added: Value = add_resp.json().await.unwrap();
    let server_id = added[0]["id"].as_str().unwrap().to_string();
    let version = added[0]["version"].as_str().unwrap().to_string();
    assert_eq!(added[0]["name"], "bio-tools");

    let details: Value = client
        .get(format!("{base}/acp/mcp/servers/{server_id}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(details["secrets"][0]["key"], "API_KEY");
    assert_eq!(details["secrets"][0]["configured"], true);
    assert!(
        !details.to_string().contains("super-secret-value"),
        "secret value must never leak in details response"
    );

    // Stale version update is rejected with 409 + typed code `mcp_server_stale`.
    let stale_resp = client
        .put(format!("{base}/acp/mcp/servers/{server_id}"))
        .json(&json!({
            "version": "wrong-version",
            "input": {
                "kind": "command",
                "name": "bio-tools",
                "command": "uvx",
                "args": [],
                "env": []
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(stale_resp.status(), 409);
    let stale_body: Value = stale_resp.json().await.unwrap();
    assert_eq!(stale_body["code"], "mcp_server_stale");

    // Toggle shared process & check connect endpoint resolves to relay URL.
    let shared_resp = client
        .put(format!("{base}/acp/mcp/servers/{server_id}/shared-process"))
        .json(&json!({ "enabled": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(shared_resp.status(), 200);
    let shared_view: Value = shared_resp.json().await.unwrap();
    assert_eq!(shared_view["shared_process"], true);
    assert_ne!(shared_view["version"].as_str().unwrap(), version);

    let connect_resp: Value = client
        .post(format!("{base}/acp/mcp/servers/{server_id}/connect"))
        .json(&json!({ "agent": "antigravity", "workspace_key": "/repo" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(connect_resp["kind"], "url");
    assert!(
        connect_resp["url"]
            .as_str()
            .unwrap()
            .contains("/mcp-relay/processes/"),
        "shared stdio server connects via relay process URL: {connect_resp}"
    );
    assert!(
        connect_resp["url"]
            .as_str()
            .unwrap()
            .ends_with("?normalize=array-items")
    );

    // 2. Verify `/mcp-relay/builtin/autonomics-research/mcp` enforces grant tokens
    //    and rejects browser `Origin` headers, then answers `tools/list` when granted.
    let relay_url = format!(
        "http://{}/mcp-relay/builtin/autonomics-research/mcp?normalize=array-items",
        daemon.addr
    );
    let raw_client = reqwest::Client::new();
    let unauth = raw_client
        .post(&relay_url)
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), 401);

    let harness = daemon
        .acp
        .create_harness(
            &serde_json::from_value(json!({
                "name": "Test harness",
                "command": "unused"
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    let session = daemon
        .acp
        .create_session(
            serde_json::from_value(json!({
                "harness_id": harness.id,
                "attach_mcp": true
            }))
            .unwrap(),
        )
        .await
        .unwrap();

    let grant_token = daemon
        .acp
        .relay()
        .grants
        .grant(
            &session.summary.id,
            std::collections::BTreeSet::from([acp::mcp::relay::RelayTarget::Builtin(
                acp::mcp::relay::BUILTIN_RESEARCH.to_string(),
            )]),
        )
        .await
        .unwrap();

    // Browser Origin is always rejected (403) even with a valid grant token.
    let browser_origin = raw_client
        .post(&relay_url)
        .header("authorization", format!("Bearer {grant_token}"))
        .header("origin", "http://evil.example.com")
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }))
        .send()
        .await
        .unwrap();
    assert_eq!(browser_origin.status(), 403);

    // Valid harness call succeeds, returns clean JSON content-type (never
    // Axum's default application/octet-stream), and lists research tools.
    let discover_reply = raw_client
        .post(&relay_url)
        .header("authorization", format!("Bearer {grant_token}"))
        .json(&json!({
            "jsonrpc": "2.0",
            "id": "server-discover-probe-1",
            "method": "server/discover",
            "params": {}
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(discover_reply.status(), 200);
    let discover_cts: Vec<&str> = discover_reply
        .headers()
        .get_all(reqwest::header::CONTENT_TYPE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .collect();
    assert_eq!(
        discover_cts,
        vec!["application/json"],
        "relay must return a single application/json content-type without octet-stream"
    );

    let init_reply = raw_client
        .post(&relay_url)
        .header("authorization", format!("Bearer {grant_token}"))
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": { "name": "test", "version": "1.0" } }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(init_reply.status(), 200);
    let init_cts: Vec<&str> = init_reply
        .headers()
        .get_all(reqwest::header::CONTENT_TYPE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .collect();
    assert_eq!(init_cts, vec!["application/json"]);

    let notif_reply = raw_client
        .post(&relay_url)
        .header("authorization", format!("Bearer {grant_token}"))
        .json(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
        .send()
        .await
        .unwrap();
    assert_eq!(notif_reply.status(), 202);
    assert!(
        notif_reply
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .is_none(),
        "202 Accepted empty body must not carry a spurious content-type"
    );

    let tools_resp = raw_client
        .post(&relay_url)
        .header("authorization", format!("Bearer {grant_token}"))
        .json(&json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }))
        .send()
        .await
        .unwrap();
    assert_eq!(tools_resp.status(), 200);
    let tools_cts: Vec<&str> = tools_resp
        .headers()
        .get_all(reqwest::header::CONTENT_TYPE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .collect();
    assert_eq!(tools_cts, vec!["application/json"]);
    let tools_reply: Value = tools_resp.json().await.unwrap();
    let tools = tools_reply["result"]["tools"].as_array().unwrap();
    assert!(
        tools.iter().any(|t| t["name"] == "wiki_search"),
        "expected wiki_search in relay builtin tools: {tools_reply}"
    );

    assert!(tools.iter().any(|tool| tool["name"] == "desktop_browser"));

    // 3. Skills discovery + providers + transactional install & uninstall from a local folder.
    let providers: Value = client
        .get(format!("{base}/acp/skills/providers"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(providers.as_array().unwrap().len() >= 10);

    let skill_src = tempfile::tempdir().unwrap();
    let pkg_dir = skill_src.path().join("demo-bio-skill");
    std::fs::create_dir_all(&pkg_dir).unwrap();
    std::fs::write(
        pkg_dir.join("SKILL.md"),
        "---\nname: demo-bio-skill\ndescription: Demo bioinformatics helper\n---\n# Demo\n",
    )
    .unwrap();

    let workspace = tempfile::tempdir().unwrap();
    let install_resp = client
        .post(format!("{base}/acp/skills/install"))
        .json(&json!({
            "source": { "local_dir": { "path": pkg_dir.display().to_string() } },
            "scope": { "workspace": { "cwd": workspace.path().display().to_string() } },
            "providers": ["codex", "claude-code"],
            "copies": false
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(install_resp.status(), 201);
    let installed: Value = install_resp.json().await.unwrap();
    assert_eq!(installed["name"], "demo-bio-skill");
    assert_eq!(installed["status"], "installed");

    // Scan workspace skills -> demo-bio-skill appears and is visible to codex & claude-code.
    let scanned: Value = client
        .get(format!(
            "{base}/acp/skills?cwd={}&refresh=true",
            percent_encoding::utf8_percent_encode(
                &workspace.path().display().to_string(),
                percent_encoding::NON_ALPHANUMERIC
            )
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let demo = scanned["skills"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "demo-bio-skill")
        .expect("installed skill should be discovered");
    let visible: Vec<&str> = demo["visible_to"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(visible.contains(&"codex"), "visible_to: {visible:?}");
    assert!(visible.contains(&"claude-code"), "visible_to: {visible:?}");

    // Uninstall removes it cleanly.
    let uninstall_resp = client
        .post(format!("{base}/acp/skills/uninstall"))
        .json(&json!({
            "name": "demo-bio-skill",
            "scope": { "workspace": { "cwd": workspace.path().display().to_string() } }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(uninstall_resp.status(), 200);
    let uninstall_body: Value = uninstall_resp.json().await.unwrap();
    assert!(
        !uninstall_body["removed_paths"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires DeepSeek Harness (`dsh`) installed locally"]
async fn dsh_live_acp_session_connects_with_research_mcp() {
    let daemon = start_mock_gateway("unused").await;
    let client = reqwest::Client::builder()
        .default_headers({
            let mut h = reqwest::header::HeaderMap::new();
            h.insert(
                reqwest::header::AUTHORIZATION,
                format!("Bearer {}", daemon.token).parse().unwrap(),
            );
            h
        })
        .build()
        .unwrap();
    let base = format!("http://{}/api/v1", daemon.addr);

    let preset = acp::presets::builtin_presets()
        .into_iter()
        .find(|p| p.id == "dsh")
        .expect("dsh preset");
    let harness_input = acp::presets::preset_to_harness_input(&preset, false);
    let harness: Value = client
        .post(format!("{base}/acp/harnesses"))
        .json(&harness_input)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let harness_id = harness["id"].as_str().unwrap();

    let created: Value = client
        .post(format!("{base}/acp/sessions"))
        .json(&json!({
            "harness_id": harness_id,
            "attach_mcp": true,
            "auto_start": true,
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let session_id = created["id"].as_str().unwrap();

    // Coalescing `/start` awaits the background warm-up triggered by
    // `auto_start: true` and returns hydrated models + MCP status.
    let started: Value = client
        .post(format!("{base}/acp/sessions/{session_id}/start"))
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
    assert_eq!(started["mcp_attached"], true);
    assert!(
        started["last_error"].is_null(),
        "unexpected error: {started}"
    );
    let model_opt = started["config_options"]
        .as_array()
        .unwrap()
        .iter()
        .find(|opt| opt["category"] == "model" || opt["id"] == "model")
        .expect("dsh should advertise model config option on auto-start");
    assert!(
        !model_opt["options"].as_array().unwrap().is_empty(),
        "dsh should expose available models: {model_opt}"
    );

    let _ = client
        .post(format!("{base}/acp/sessions/{session_id}/stop"))
        .send()
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn citation_verification_grant_stays_restricted_through_session_changes() {
    use acp::mcp::relay::{BUILTIN_RESEARCH, RelayTarget};

    let daemon = start_mock_gateway("unused").await;
    let harness = daemon
        .acp
        .create_harness(
            &serde_json::from_value(json!({
                "name": "Citation harness",
                "command": "unused"
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    let session = daemon
        .acp
        .create_citation_verification_session(
            serde_json::from_value(json!({"harness_id": harness.id})).unwrap(),
        )
        .await
        .unwrap();
    let id = &session.summary.id;
    let grant = daemon
        .acp
        .relay()
        .grants
        .grant(
            id,
            std::collections::BTreeSet::from([RelayTarget::Builtin(BUILTIN_RESEARCH.into())]),
        )
        .await
        .unwrap();
    let url = format!(
        "http://{}/mcp-relay/builtin/{BUILTIN_RESEARCH}/mcp",
        daemon.addr
    );
    let client = reqwest::Client::new();
    let rpc = |method: &str, params: Value| {
        client.post(&url).bearer_auth(&grant).json(&json!({
            "jsonrpc": "2.0", "id": 1, "method": method, "params": params,
        }))
    };

    daemon
        .acp
        .update_session(
            id,
            acp::UpdateSessionRequest {
                mcp_access: Some(acp::McpAccessMode::Full),
                ..Default::default()
            },
        )
        .await
        .unwrap();

    let listed: Value = rpc("tools/list", json!({}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let names: std::collections::BTreeSet<_> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        std::collections::BTreeSet::from([
            "bib_get_article",
            "bib_resolve_citekeys",
            "bib_search_library",
            "wiki_get",
            "wiki_search",
        ])
    );
    let denied: Value = rpc(
        "tools/call",
        json!({"name": "literature_search", "arguments": {"query": "test"}}),
    )
    .send()
    .await
    .unwrap()
    .json()
    .await
    .unwrap();
    assert!(denied["error"].is_object() || denied["result"]["isError"] == true);

    daemon
        .acp
        .update_session(
            id,
            acp::UpdateSessionRequest {
                attach_mcp: Some(false),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let revoked: Value = rpc("tools/list", json!({}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(revoked["error"].is_object());
}
