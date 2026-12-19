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

async fn expect_json(request: reqwest::RequestBuilder, status: reqwest::StatusCode) -> Value {
    let response = request.send().await.unwrap();
    let actual = response.status();
    let body = response.text().await.unwrap();
    assert_eq!(actual, status, "{body}");
    serde_json::from_str(&body).unwrap()
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn public_citation_verification_checks_installation_and_limits_mcp() {
    use acp::mcp::relay::BUILTIN_RESEARCH;
    use reqwest::StatusCode;

    let daemon = start_mock_gateway("unused").await;
    let client = reqwest::Client::builder()
        .timeout(gateway::testing::TEST_TIMEOUT)
        .build()
        .unwrap();
    let base = format!("http://{}/api/v1/acp", daemon.addr);
    let post = |path: &str| {
        client
            .post(format!("{base}{path}"))
            .bearer_auth(&daemon.token)
    };
    let workspace = expect_json(
        post("/workspaces").json(&json!({"name": "Citation task workspace"})),
        StatusCode::CREATED,
    )
    .await;
    let workspace_id = workspace["id"].as_str().unwrap();
    let root = std::path::Path::new(workspace["root_path"].as_str().unwrap());
    let skill_file = root.join(".agents/skills/autonomics-evidence/SKILL.md");
    let script = r#"
        IFS= read -r initialize
        printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"mcpCapabilities":{"http":true},"sessionCapabilities":{"close":{}}},"authMethods":[]}}'
        IFS= read -r open
        case "$open" in *'"method":"session/new"'*'/mcp-relay/builtin/autonomics-research/mcp'*) ;; *) exit 3;; esac
        printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"citation-ext"}}'
        IFS= read -r prompt
        printf '%s\n' "$prompt" > citation-prompt.tmp
        mv citation-prompt.tmp citation-prompt.json
        printf '%s\n' '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}'
        IFS= read -r close
        printf '%s\n' '{"jsonrpc":"2.0","id":4,"result":{}}'
    "#;
    let harness = expect_json(
        post("/harnesses").json(&json!({
            "name": "Mock citation harness",
            "preset": "codex",
            "command": "sh",
            "args": ["-c", script],
        })),
        StatusCode::CREATED,
    )
    .await;
    let harness_id = harness["id"].as_str().unwrap();
    let ordinary = expect_json(
        post("/sessions").json(&json!({"harness_id": harness_id})),
        StatusCode::CREATED,
    )
    .await;
    assert!(ordinary.get("research_task").is_none());

    let task = json!({
        "harness_id": harness_id,
        "workspace_id": workspace_id,
        "research_task": "verify_citations",
    });
    let missing = expect_json(post("/sessions").json(&task), StatusCode::CONFLICT).await;
    assert!(
        missing["error"]
            .as_str()
            .unwrap()
            .contains("autonomics-evidence")
    );

    let selection = expect_json(
        post("/sessions/selection").json(&task),
        StatusCode::BAD_REQUEST,
    )
    .await;
    assert!(
        selection["error"]
            .as_str()
            .unwrap()
            .contains("/api/v1/acp/sessions")
    );
    let mut without_mcp = task.clone();
    without_mcp["attach_mcp"] = json!(false);
    let rejected = expect_json(
        post("/sessions").json(&without_mcp),
        StatusCode::BAD_REQUEST,
    )
    .await;
    assert!(rejected["error"].as_str().unwrap().contains("Research MCP"));

    let no_http_script = script.replace(r#""http":true"#, r#""http":false"#).replace(
        "IFS= read -r open",
        "IFS= read -r open || exit 0\n        touch citation-unexpected-open",
    );
    let no_http_harness = expect_json(
        post("/harnesses").json(&json!({
            "name": "Mock citation harness without HTTP MCP",
            "preset": "codex",
            "command": "sh",
            "args": ["-c", no_http_script],
        })),
        StatusCode::CREATED,
    )
    .await;
    let no_http_id = no_http_harness["id"].as_str().unwrap();
    expect_json(
        client
            .put(format!("{base}/workspaces/{workspace_id}/system-skills"))
            .bearer_auth(&daemon.token)
            .json(&json!({
                "action": "set",
                "harness_ids": [harness_id, no_http_id],
                "skill_id": "autonomics-evidence",
                "revision": null,
            })),
        StatusCode::OK,
    )
    .await;
    let mut no_http_task = task.clone();
    no_http_task["harness_id"] = json!(no_http_id);
    let cannot_start =
        expect_json(post("/sessions").json(&no_http_task), StatusCode::CREATED).await;
    let cannot_start_id = cannot_start["id"].as_str().unwrap();
    let unavailable = expect_json(
        post(&format!("/sessions/{cannot_start_id}/start")),
        StatusCode::BAD_GATEWAY,
    )
    .await;
    assert!(
        unavailable["error"]
            .as_str()
            .unwrap()
            .contains("Research MCP")
    );
    assert!(!root.join("citation-unexpected-open").exists());
    assert!(
        daemon
            .acp
            .relay()
            .grants
            .token_of(cannot_start_id)
            .await
            .is_none()
    );

    let clean_skill = std::fs::read(&skill_file).unwrap();
    std::fs::write(&skill_file, "local edit").unwrap();
    expect_json(post("/sessions").json(&task), StatusCode::CONFLICT).await;
    std::fs::write(&skill_file, &clean_skill).unwrap();

    let session = expect_json(post("/sessions").json(&task), StatusCode::CREATED).await;
    assert_eq!(session["research_task"], "verify_citations");
    assert_eq!(session["mcp_access"], "read_only");
    assert_eq!(session["attach_mcp"], true);
    let id = session["id"].as_str().unwrap();
    let start = format!("/sessions/{id}/start");
    std::fs::remove_file(&skill_file).unwrap();
    expect_json(post(&start), StatusCode::CONFLICT).await;
    std::fs::write(&skill_file, &clean_skill).unwrap();
    let started = expect_json(post(&start), StatusCode::OK).await;
    assert_eq!(started["external_session_id"], "citation-ext");
    assert_eq!(started["research_task"], "verify_citations");
    assert_eq!(started["mcp_attached"], true);

    let prompt_text = "Check the claim and citations.";
    expect_json(
        post(&format!("/sessions/{id}/prompt")).json(&json!({"text": prompt_text})),
        StatusCode::ACCEPTED,
    )
    .await;
    let captured = tokio::time::timeout(gateway::testing::TEST_TIMEOUT, async {
        let path = root.join("citation-prompt.json");
        loop {
            match std::fs::read_to_string(&path) {
                Ok(text) => break text,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
                Err(error) => panic!("read captured ACP prompt: {error}"),
            }
        }
    })
    .await
    .unwrap();
    let prompt: Value = serde_json::from_str(&captured).unwrap();
    assert_eq!(prompt["method"], "session/prompt");
    assert!(
        captured.contains(skill_file.to_str().unwrap()),
        "{captured}"
    );
    assert!(captured.contains(prompt_text), "{captured}");

    let grant = daemon
        .acp
        .relay()
        .grants
        .token_of(id)
        .await
        .expect("the harness starts with a Research MCP grant");
    let url = format!(
        "http://{}/mcp-relay/builtin/{BUILTIN_RESEARCH}/mcp",
        daemon.addr
    );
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
