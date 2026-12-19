//! HTTP contract for built-in ACP npm adapter version management.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::extract::Path;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::{Json, Router, routing::get};
use gateway::testing::start_mock_gateway_with_adapter_registry;
use serde_json::{Value, json};

#[tokio::test]
async fn adapter_version_endpoints_use_read_only_metadata_and_revision_checked_writes() {
    let requests = Arc::new(AtomicUsize::new(0));
    let registry = Router::new().route(
        "/-/package/{package}/dist-tags",
        get({
            let requests = requests.clone();
            move |Path(package): Path<String>| {
                let requests = requests.clone();
                async move {
                    requests.fetch_add(1, Ordering::Relaxed);
                    match package.as_str() {
                        "@agentclientprotocol/codex-acp" => {
                            Json(json!({ "latest": "2.2.0" })).into_response()
                        }
                        "@agentclientprotocol/claude-agent-acp" => {
                            StatusCode::SERVICE_UNAVAILABLE.into_response()
                        }
                        _ => StatusCode::NOT_FOUND.into_response(),
                    }
                }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let registry_url = format!("http://{}", listener.local_addr().unwrap());
    let registry_server =
        tokio::spawn(async move { axum::serve(listener, registry).await.unwrap() });
    let gateway = start_mock_gateway_with_adapter_registry(registry_url.parse().unwrap()).await;
    let harnesses = format!("http://{}/api/v1/acp/harnesses", gateway.addr);
    let http = reqwest::Client::new();

    let openapi: Value = http
        .get(format!(
            "http://{}/api/v1/api-docs/openapi.json",
            gateway.addr
        ))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    for (path, method) in [
        ("/api/v1/acp/harnesses/{id}/version", "get"),
        ("/api/v1/acp/harnesses/{id}/version", "put"),
        ("/api/v1/acp/harnesses/{id}/version/check", "post"),
        ("/api/v1/acp/harnesses/{id}/version/restore", "post"),
    ] {
        assert!(
            openapi["paths"][path][method].is_object(),
            "{method} {path}"
        );
    }

    let runners = format!("http://{}/api/v1/acp/runners", gateway.addr);
    let states: Vec<Value> = http
        .get(&runners)
        .bearer_auth(&gateway.token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(states.len(), 2);
    assert_eq!(states[0]["runner"], "npx");
    assert_eq!(states[1]["runner"], "uvx");
    let invalid = http
        .post(format!("{runners}/npx/install"))
        .bearer_auth(&gateway.token)
        .json(&json!({"revision": 0, "version": "latest"}))
        .send()
        .await
        .unwrap();
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
    let restore_missing = http
        .post(format!("{runners}/uvx/restore"))
        .bearer_auth(&gateway.token)
        .json(&json!({"revision": 0}))
        .send()
        .await
        .unwrap();
    assert_eq!(restore_missing.status(), StatusCode::CONFLICT);

    let bad_native_digest = http
        .post(format!(
            "{}/native/omp/deploy",
            harnesses.trim_end_matches("/harnesses")
        ))
        .bearer_auth(&gateway.token)
        .json(&json!({"version": "1.0.0", "digest": "not-a-release-digest"}))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_native_digest.status(), StatusCode::BAD_REQUEST);

    let config = json!({
        "name": "Codex version fixture",
        "preset": "codex",
        "command": "npx",
        "args": ["-y", "@agentclientprotocol/codex-acp@2.1.0", "--extra"]
    });
    let created: Value = http
        .post(&harnesses)
        .bearer_auth(&gateway.token)
        .json(&config)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let harness = format!("{harnesses}/{}", created["id"].as_str().unwrap());
    let version = format!("{harness}/version");
    let check = format!("{version}/check");
    let restore = format!("{version}/restore");

    assert_eq!(
        http.get(&version).send().await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    let initial: Value = http
        .get(&version)
        .bearer_auth(&gateway.token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(initial["configured_version"], "2.1.0");
    assert_eq!(requests.load(Ordering::Relaxed), 0);
    let offered: Value = http
        .post(&check)
        .bearer_auth(&gateway.token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(offered["status"], "available");
    assert_eq!(offered["registry"], "https://registry.npmjs.org");
    assert_eq!(offered["current"], initial);
    assert_eq!(offered["candidate_version"], "2.2.0");
    assert_eq!(requests.load(Ordering::Relaxed), 1);

    let wrong = http
        .put(&version)
        .bearer_auth(&gateway.token)
        .json(&json!({"revision": initial["revision"], "version": "3.0.0"}))
        .send()
        .await
        .unwrap();
    assert_eq!(wrong.status(), StatusCode::CONFLICT);
    let invalid = http
        .put(&version)
        .bearer_auth(&gateway.token)
        .json(&json!({"revision": initial["revision"], "version": "latest"}))
        .send()
        .await
        .unwrap();
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);

    let request = json!({"revision": initial["revision"], "version": offered["candidate_version"]});
    let applied: Value = http
        .put(&version)
        .bearer_auth(&gateway.token)
        .json(&request)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(applied["configured_version"], "2.2.0");
    assert_eq!(applied["previous_version"], "2.1.0");
    assert!(applied["verification"].is_null());
    assert_eq!(requests.load(Ordering::Relaxed), 1);
    let retried: Value = http
        .put(&version)
        .bearer_auth(&gateway.token)
        .json(&request)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(retried, applied);

    let up_to_date: Value = http
        .post(&check)
        .bearer_auth(&gateway.token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(up_to_date["status"], "current");
    assert_eq!(requests.load(Ordering::Relaxed), 1);

    let old_edit = http
        .put(&harness)
        .bearer_auth(&gateway.token)
        .query(&[("revision", initial["revision"].as_i64().unwrap())])
        .json(&config)
        .send()
        .await
        .unwrap();
    assert_eq!(old_edit.status(), StatusCode::CONFLICT);

    let claude: Value = http
        .post(&harnesses)
        .bearer_auth(&gateway.token)
        .json(&json!({
            "name": "Claude version fixture",
            "preset": "claude-code",
            "command": "npx",
            "args": ["-y", "@agentclientprotocol/claude-agent-acp"]
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let failed_check = http
        .post(format!(
            "{harnesses}/{}/version/check",
            claude["id"].as_str().unwrap()
        ))
        .bearer_auth(&gateway.token)
        .send()
        .await
        .unwrap();
    assert_eq!(failed_check.status(), StatusCode::BAD_GATEWAY);
    assert_eq!(requests.load(Ordering::Relaxed), 2);
    registry_server.abort();

    let restored: Value = http
        .post(&restore)
        .bearer_auth(&gateway.token)
        .json(&json!({"revision": applied["revision"]}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(restored["configured_version"], "2.1.0");
    assert!(restored["previous_version"].is_null());
    assert_eq!(requests.load(Ordering::Relaxed), 2);
    gateway.stop().await;
}
