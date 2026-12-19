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
