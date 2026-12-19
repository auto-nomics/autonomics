#![cfg(unix)]

use gateway::testing::{scripted_text_model_n, start_mock_gateway_with_model};
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};
use uuid::Uuid;

#[tokio::test]
async fn remote_host_registration_requires_auth_and_starts_disconnected() {
    let daemon = start_mock_gateway_with_model(scripted_text_model_n("unused", 0)).await;
    let client = Client::new();
    let url = format!("http://{}/api/v1/hosts", daemon.addr);
    let id = Uuid::new_v4();
    let config = json!({
        "executor_id": id,
        "label": "Research server",
        "ssh_alias": "research-test",
        "socket": "/home/research/.autonomics/remote/executor.sock",
    });
    let unauthorized = client.post(&url).json(&config).send().await.unwrap();
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);

    let mut invalid = config.clone();
    invalid["ssh_alias"] = json!("-invalid");
    let rejected = client
        .post(&url)
        .bearer_auth(&daemon.token)
        .json(&invalid)
        .send()
        .await
        .unwrap();
    assert_eq!(rejected.status(), StatusCode::BAD_REQUEST);

    let registered: Value = client
        .post(&url)
        .bearer_auth(&daemon.token)
        .json(&config)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(registered["executor_id"], json!(id));
    assert_eq!(registered["state"], "offline");

    let workspaces = client
        .get(format!("{url}/{id}/workspaces"))
        .bearer_auth(&daemon.token)
        .send()
        .await
        .unwrap();
    assert_eq!(workspaces.status(), StatusCode::SERVICE_UNAVAILABLE);

    let removed = client
        .delete(format!("{url}/{id}"))
        .bearer_auth(&daemon.token)
        .send()
        .await
        .unwrap();
    assert_eq!(removed.status(), StatusCode::NO_CONTENT);

    let listed: Vec<Value> = client
        .get(&url)
        .bearer_auth(&daemon.token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(listed.is_empty());
    daemon.stop().await;
}

/// Run with a loopback OpenSSH fixture configured in PATH. Its ssh launcher
/// records each exec'd client PID. The fixture closes the active TCP
/// connections when the test creates its drop marker.
#[tokio::test]
#[ignore = "requires an isolated OpenSSH server and recording ssh launcher"]
async fn reconnects_after_real_ssh_disconnect() {
    use std::{path::PathBuf, time::Duration};
    let pid_file = PathBuf::from(std::env::var_os("AUTONOMICS_TEST_SSH_PID").unwrap());
    let controller = start_mock_gateway_with_model(scripted_text_model_n("unused", 0)).await;
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("executor.toml");
    let state = root.path().join("state");
    std::fs::write(&config, format!(
        "state_dir = {:?}\n[[workspaces]]\nid = \"fixture\"\nname = \"Fixture\"\nroot_path = {:?}\n",
        state, root.path()
    )).unwrap();
    let mut executor =
        tokio::process::Command::new(std::env::var_os("AUTONOMICS_TEST_EXECUTOR").unwrap())
            .arg("serve")
            .arg("--config")
            .arg(config)
            .kill_on_drop(true)
            .spawn()
            .unwrap();
    let socket = state.join("executor.sock");
    tokio::time::timeout(Duration::from_secs(5), async {
        while !socket.exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    let executor_id: Uuid =
        serde_json::from_slice(&std::fs::read(state.join("executor-id")).unwrap()).unwrap();
    let workspace_id = "fixture";
    let client = Client::new();
    let base = format!("http://{}/api/v1/hosts", controller.addr);
    let host = format!("{base}/{executor_id}");
    let request = |method, url: &str| client.request(method, url).bearer_auth(&controller.token);
    request(reqwest::Method::POST, &base)
        .json(&json!({
            "executor_id": executor_id, "socket": socket, "label": "Loopback SSH",
            "ssh_alias": "autonomics-reconnect-fixture",
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    let base = base.as_str();
    let wait_for = async |expected: &'static str| {
        tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let rows: Vec<Value> = request(reqwest::Method::GET, base)
                    .send()
                    .await
                    .unwrap()
                    .error_for_status()
                    .unwrap()
                    .json()
                    .await
                    .unwrap();
                if rows[0]["state"] == expected {
                    break;
                }
                assert_ne!(rows[0]["state"], "failed", "{rows:?}");
                tokio::time::sleep(Duration::from_millis(35)).await;
            }
        })
        .await
        .unwrap();
    };
    let post = |suffix: &'static str| {
        let builder = request(reqwest::Method::POST, &format!("{host}/{suffix}"));
        async move {
            builder.send().await.unwrap().error_for_status().unwrap();
        }
    };
    let pid = || {
        std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse::<i32>()
            .unwrap()
    };
    let drop_request = PathBuf::from(std::env::var_os("AUTONOMICS_TEST_SSH_DROP").unwrap());
    let cut = || std::fs::write(&drop_request, []).unwrap();
    let browse = || {
        let builder = request(reqwest::Method::GET, &format!("{host}/workspaces"));
        async move {
            let rows: Vec<Value> = builder
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json()
                .await
                .unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0]["id"], workspace_id);
        }
    };

    post("connect").await;
    wait_for("ready").await;
    browse().await;
    let job = format!("{host}/jobs/{}", Uuid::new_v4());
    let submit = || {
        request(reqwest::Method::PUT, &job).json(&json!({
            "workspace_id": workspace_id,
            "argv": ["/bin/sh", "-c", "printf started; sleep 6; printf finished"],
        }))
    };
    submit().send().await.unwrap().error_for_status().unwrap();
    let first = pid();
    cut();
    wait_for("reconnecting").await;
    wait_for("ready").await;
    assert_ne!(pid(), first);
    browse().await;

    submit().send().await.unwrap().error_for_status().unwrap();
    tokio::time::timeout(Duration::from_secs(12), async {
        loop {
            let status: Value = request(reqwest::Method::GET, &job)
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json()
                .await
                .unwrap();
            if status["status"] == "succeeded" {
                break;
            }
            assert!(matches!(
                status["status"].as_str(),
                Some("starting" | "running")
            ));
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    let logs: Value = request(
        reqwest::Method::GET,
        &format!("{job}/logs?stream=stdout&offset=7"),
    )
    .send()
    .await
    .unwrap()
    .error_for_status()
    .unwrap()
    .json()
    .await
    .unwrap();
    assert_eq!(logs["bytes"], json!(b"finished"));
    assert_eq!(logs["next_offset"], 15);

    verify_session_remote_tools(&controller, executor_id, root.path()).await;

    let second = pid();
    cut();
    wait_for("reconnecting").await;
    post("disconnect").await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    wait_for("offline").await;
    assert_eq!(pid(), second, "disconnect must cancel the pending retry");
    controller.stop().await;
    executor.kill().await.unwrap();
}

async fn verify_session_remote_tools(
    controller: &gateway::testing::TestGateway,
    executor_id: Uuid,
    root: &std::path::Path,
) {
    use std::time::Duration;

    let http = Client::new();
    let base = format!("http://{}/api/v1/acp", controller.addr);
    let wire = root.join("session-new.json");
    let script = r#"
        IFS= read -r initialize
        printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"mcpCapabilities":{"http":true}},"authMethods":[]}}'
        IFS= read -r session_new
        printf '%s\n' "$session_new" > "$WIRE"
        printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"remote-test"}}'
        while IFS= read -r message; do
            case "$message" in
                *'"method":"session/prompt"'*) ;;
                *) break ;;
            esac
        done
    "#;
    let harness: Value = http
        .post(format!("{base}/harnesses"))
        .bearer_auth(&controller.token)
        .json(&json!({
            "name":"Remote MCP fixture", "preset":"custom","command":"sh","args":["-c",script],
            "env":{"WIRE":wire}, "attach_mcp":true, "enabled":true,
            "permission_mode":"auto_allow_all",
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
        .post(format!("{base}/sessions"))
        .bearer_auth(&controller.token)
        .json(&json!({"harness_id":harness["id"], "cwd":root}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let id = session["id"].as_str().unwrap();
    let session_url = format!("{base}/sessions/{id}");
    controller
        .acp
        .send_prompt(id, "Test remote execution".into())
        .await
        .unwrap();
    let launch: Value = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(bytes) = std::fs::read(&wire)
                && let Ok(message) = serde_json::from_slice(&bytes)
            {
                break message;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    let mcp = launch["params"]["mcpServers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|server| server["name"] == "autonomics-remote")
        .expect("remote MCP delivered to harness");
    let url = mcp["url"].as_str().unwrap();
    let token = controller.acp.relay().grants.token_of(id).await.unwrap();
    let call = |name: &'static str, arguments: Value| {
        let request = http.post(url).bearer_auth(&token).json(&json!({
            "jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":arguments},
        }));
        async move {
            let reply: Value = request
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json()
                .await
                .unwrap();
            reply["result"].clone()
        }
    };
    let agent_grant = http
        .put(format!("{session_url}/remote-targets"))
        .bearer_auth(&token)
        .json(&json!({"executor_id":executor_id,"workspace_id":"fixture","enabled":true}))
        .send()
        .await
        .unwrap();
    assert_eq!(agent_grant.status(), StatusCode::UNAUTHORIZED);
    let grant = |enabled| {
        let request = http
            .put(format!("{session_url}/remote-targets"))
            .bearer_auth(&controller.token)
            .json(&json!({"executor_id":executor_id,"workspace_id":"fixture","enabled":enabled}));
        async move { request.send().await.unwrap() }
    };
    let pending = || async {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let detail = controller.acp.get_session(id).await.unwrap();
                if let Some(permission) = detail.pending_permissions.into_iter().next() {
                    break permission;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap()
    };
    let respond = |permission: String, option: &'static str| {
        let request = http
            .post(format!("{session_url}/permissions/{permission}"))
            .bearer_auth(&controller.token)
            .json(&json!({"outcome":"selected","option_id":option}));
        async move { request.send().await.unwrap().error_for_status().unwrap() }
    };

    let args = json!({"executor_id":executor_id,"workspace_id":"fixture","argv":["/bin/sh","-c","printf approved > mcp-marker; sleep 30"]});
    let forbidden = call("remote_exec", args.clone()).await;
    assert_eq!(forbidden["isError"], true, "{forbidden:#}");
    assert_eq!(grant(true).await.status(), StatusCode::NO_CONTENT);

    let rejected = tokio::spawn(call("remote_exec", args.clone()));
    let approval = pending().await;
    let input = approval.raw_input.unwrap();
    assert_eq!(input["cwd"], json!(root.canonicalize().unwrap()));
    assert_eq!(input["argv"], args["argv"]);
    assert!(!root.join("mcp-marker").exists());
    respond(approval.request_id, "reject-once").await;
    assert_eq!(rejected.await.unwrap()["isError"], true);
    assert!(!root.join("mcp-marker").exists());

    let accepted = tokio::spawn(call("remote_exec", args.clone()));
    let approval = pending().await;
    let job_id = approval.raw_input.unwrap()["job_id"].clone();
    respond(approval.request_id, "allow-once").await;
    let result = accepted.await.unwrap();
    assert_eq!(result["isError"], false, "{result:#}");
    tokio::time::timeout(Duration::from_secs(5), async {
        while !root.join("mcp-marker").exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();

    let job_args = json!({"executor_id":executor_id,"workspace_id":"fixture","job_id":job_id});
    let cancellation = tokio::spawn(call("remote_job_cancel", job_args.clone()));
    let approval = pending().await;
    assert!(approval.title.starts_with("Cancel task"));
    respond(approval.request_id, "allow-once").await;
    assert_eq!(cancellation.await.unwrap()["isError"], false);

    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let result = call("remote_job_status", job_args.clone()).await;
            let payload: Value =
                serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
            if payload["status"] == "cancelled" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();

    let other: Value = http
        .post(format!("{base}/sessions"))
        .bearer_auth(&controller.token)
        .json(&json!({"harness_id":harness["id"], "cwd":root}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let other_id = other["id"].as_str().unwrap();
    http.put(format!("{base}/sessions/{other_id}/remote-targets"))
        .bearer_auth(&controller.token)
        .json(&json!({"executor_id":executor_id,"workspace_id":"fixture","enabled":true}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    controller
        .acp
        .send_prompt(other_id, "Check task isolation".into())
        .await
        .unwrap();
    let other_token = controller
        .acp
        .relay()
        .grants
        .token_of(other_id)
        .await
        .unwrap();
    let other_reply: Value = http
        .post(url)
        .bearer_auth(other_token)
        .json(
            &json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{
                "name":"remote_job_status","arguments":job_args
            }}),
        )
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(other_reply["result"]["isError"], true);

    let revoked = tokio::spawn(call("remote_exec", args.clone()));
    let approval = pending().await;
    assert_eq!(grant(false).await.status(), StatusCode::NO_CONTENT);
    assert_eq!(revoked.await.unwrap()["isError"], true);
    let decision = http
        .post(format!("{session_url}/permissions/{}", approval.request_id))
        .bearer_auth(&controller.token)
        .json(&json!({"outcome":"selected","option_id":"allow-once"}))
        .send()
        .await
        .unwrap();
    assert_eq!(decision.status(), StatusCode::NOT_FOUND);
    assert_eq!(call("remote_job_status", job_args).await["isError"], true);
}
