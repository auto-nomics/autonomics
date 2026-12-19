//! The configuration endpoints over a real daemon: the display-setting
//! whitelist on `/api/v1/settings`, and the unified `/api/v1/config`.

use gateway::testing::{TEST_TIMEOUT, start_mock_gateway};
use serde_json::{Value, json};

async fn call(
    http: &reqwest::Client,
    base: &str,
    token: &str,
    method: reqwest::Method,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let mut request = http
        .request(method, format!("{base}/api/v1{path}"))
        .bearer_auth(token);
    if let Some(body) = body {
        request = request.json(&body);
    }
    let response = tokio::time::timeout(TEST_TIMEOUT, request.send())
        .await
        .expect("request completes")
        .expect("request succeeds");
    let status = response.status().as_u16();
    let text = response.text().await.expect("body");
    let value = if text.trim().is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&text).expect("json body")
    };
    (status, value)
}

#[tokio::test]
async fn settings_only_accept_the_display_toggles() {
    let daemon = start_mock_gateway("unused").await;
    let base = format!("http://{}", daemon.addr);
    let http = reqwest::Client::new();

    let (status, body) = call(
        &http,
        &base,
        &daemon.token,
        reqwest::Method::GET,
        "/settings",
        None,
    )
    .await;
    assert_eq!(status, 200);
    // `chat_only` is a display setting and is reported with the others.
    assert_eq!(body["settings"]["chat_only"], "0");
    assert_eq!(body["settings"]["collapse_thinking"], "0");
    assert_eq!(body["settings"]["hide_tool_results"], "0");

    let (status, _) = call(
        &http,
        &base,
        &daemon.token,
        reqwest::Method::PUT,
        "/settings",
        Some(json!({"key": "chat_only", "value": "1"})),
    )
    .await;
    assert_eq!(status, 204);
    let (_, body) = call(
        &http,
        &base,
        &daemon.token,
        reqwest::Method::GET,
        "/settings",
        None,
    )
    .await;
    assert_eq!(body["settings"]["chat_only"], "1");

    let (status, body) = call(
        &http,
        &base,
        &daemon.token,
        reqwest::Method::PUT,
        "/settings",
        Some(json!({"key": "hide_tool_results", "value": "1"})),
    )
    .await;
    assert_eq!(status, 204, "{body}");
    let (status, body) = call(
        &http,
        &base,
        &daemon.token,
        reqwest::Method::GET,
        "/state",
        None,
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["display_settings"]["hide_tool_results"], true);

    // Internal keys have their own endpoints and are refused here.
    for key in ["active_model", "embedding_config", "anything_else"] {
        let (status, body) = call(
            &http,
            &base,
            &daemon.token,
            reqwest::Method::PUT,
            "/settings",
            Some(json!({"key": key, "value": "x"})),
        )
        .await;
        assert_eq!(status, 400, "{key}: {body}");
    }
    let (status, _) = call(
        &http,
        &base,
        &daemon.token,
        reqwest::Method::PUT,
        "/settings",
        Some(json!({"key": "chat_only", "value": "maybe"})),
    )
    .await;
    assert_eq!(status, 400);

    // The value landed in the `runtime.display` section, not the old table.
    let (_, section) = call(
        &http,
        &base,
        &daemon.token,
        reqwest::Method::GET,
        "/config/runtime.display",
        None,
    )
    .await;
    assert_eq!(section["values"]["chat_only"], true);
    assert_eq!(section["sources"]["chat_only"]["source"], "db");
    assert_eq!(section["values"]["hide_tool_results"], true);
    assert_eq!(section["sources"]["hide_tool_results"]["source"], "db");

    daemon.stop().await;
}

#[tokio::test]
async fn config_sections_report_sources_and_apply_what_can_be_applied() {
    let daemon = start_mock_gateway("unused").await;
    let base = format!("http://{}", daemon.addr);
    let http = reqwest::Client::new();
    let get = |path: &'static str| {
        call(
            &http,
            &base,
            &daemon.token,
            reqwest::Method::GET,
            path,
            None,
        )
    };

    let (status, overview) = get("/config").await;
    assert_eq!(status, 200);
    let namespaces: Vec<&str> = overview["sections"]
        .as_array()
        .expect("sections")
        .iter()
        .map(|s| s["namespace"].as_str().expect("namespace"))
        .collect();
    for wanted in [
        "runtime.http",
        "runtime.memory",
        "runtime.agent",
        "runtime.tectonic",
        "runtime.gateway",
        "runtime.display",
        "runtime.oauth",
        "external.resources",
        "wiki.preferences",
        "runtime.mcp",
    ] {
        assert!(namespaces.contains(&wanted), "{wanted}: {namespaces:?}");
    }

    // Unset: the built-in default, and nothing overridden.
    let (status, section) = get("/config/runtime.http").await;
    assert_eq!(status, 200);
    assert_eq!(section["values"]["proxy_url"], Value::Null);
    assert_eq!(section["sources"]["proxy_url"]["source"], "default");
    assert_eq!(section["restart_required"], true);

    let (status, result) = call(
        &http,
        &base,
        &daemon.token,
        reqwest::Method::PUT,
        "/config/runtime.http",
        Some(json!({"proxy_url": "http://proxy.corp:3128", "connect_timeout_secs": 7})),
    )
    .await;
    assert_eq!(status, 200, "{result}");
    assert_eq!(result["restart_required"], true);
    assert_eq!(result["applied"]["connect_timeout_secs"], 7);
    let (_, section) = get("/config/runtime.http").await;
    assert_eq!(section["values"]["proxy_url"], "http://proxy.corp:3128");
    assert_eq!(section["sources"]["proxy_url"]["source"], "db");
    // A field the body omitted keeps its value; `null` forgets one.
    let (status, _) = call(
        &http,
        &base,
        &daemon.token,
        reqwest::Method::PUT,
        "/config/runtime.http",
        Some(json!({"proxy_url": null})),
    )
    .await;
    assert_eq!(status, 200);
    let (_, section) = get("/config/runtime.http").await;
    assert_eq!(section["values"]["proxy_url"], Value::Null);
    assert_eq!(section["values"]["connect_timeout_secs"], 7);

    // Values are checked before they are stored.
    for (namespace, body, status) in [
        ("runtime.http", json!({"connect_timeout_secs": "soon"}), 400),
        ("runtime.agent", json!({"tool_images": "sometimes"}), 400),
        ("runtime.mcp", json!({"access_mode": "root"}), 400),
        ("runtime.mcp", json!({"max_body_mb": 0}), 400),
        ("runtime.http", json!({"not_a_field": 1}), 400),
        ("runtime.nope", json!({"x": 1}), 404),
    ] {
        let (got, error) = call(
            &http,
            &base,
            &daemon.token,
            reqwest::Method::PUT,
            &format!("/config/{namespace}"),
            Some(body.clone()),
        )
        .await;
        assert_eq!(got, status, "{body}: {error}");
    }
    let (status, _) = get("/config/runtime.nope").await;
    assert_eq!(status, 404);

    daemon.stop().await;
}

#[tokio::test]
async fn secrets_are_redacted_and_a_placeholder_keeps_the_stored_one() {
    let daemon = start_mock_gateway("unused").await;
    let base = format!("http://{}", daemon.addr);
    let http = reqwest::Client::new();
    let put = |body: Value| {
        call(
            &http,
            &base,
            &daemon.token,
            reqwest::Method::PUT,
            "/config/runtime.oauth",
            Some(body),
        )
    };

    let (status, result) =
        put(json!({"gemini_client_secret": "s3cr3t", "gemini_client_id": "id-1"})).await;
    assert_eq!(status, 200, "{result}");
    assert_eq!(result["applied"]["gemini_client_secret"], "<redacted>");

    let (_, section) = call(
        &http,
        &base,
        &daemon.token,
        reqwest::Method::GET,
        "/config/runtime.oauth",
        None,
    )
    .await;
    let text = section.to_string();
    assert!(!text.contains("s3cr3t"), "{text}");
    assert_eq!(section["values"]["gemini_client_secret"], "<redacted>");
    assert_eq!(section["values"]["gemini_client_id"], "id-1");
    assert_eq!(section["values"]["antigravity_client_secret"], Value::Null);

    // Sending the placeholder back must not replace the secret with it.
    let (status, _) =
        put(json!({"gemini_client_secret": "<redacted>", "gemini_client_id": "id-2"})).await;
    assert_eq!(status, 200);
    let (_, overview) = call(
        &http,
        &base,
        &daemon.token,
        reqwest::Method::GET,
        "/config",
        None,
    )
    .await;
    assert!(!overview.to_string().contains("s3cr3t"));
    let (_, section) = call(
        &http,
        &base,
        &daemon.token,
        reqwest::Method::GET,
        "/config/runtime.oauth",
        None,
    )
    .await;
    assert_eq!(section["values"]["gemini_client_secret"], "<redacted>");
    assert_eq!(section["values"]["gemini_client_id"], "id-2");
    // `null` really forgets it.
    put(json!({"gemini_client_secret": null})).await;
    let (_, section) = call(
        &http,
        &base,
        &daemon.token,
        reqwest::Method::GET,
        "/config/runtime.oauth",
        None,
    )
    .await;
    assert_eq!(section["values"]["gemini_client_secret"], Value::Null);

    daemon.stop().await;
}

#[tokio::test]
async fn external_resources_reload_live_without_restart() {
    let daemon = start_mock_gateway("unused").await;
    let base = format!("http://{}", daemon.addr);
    let http = reqwest::Client::new();

    let (status, result) = call(
        &http,
        &base,
        &daemon.token,
        reqwest::Method::PUT,
        "/config/external.resources",
        Some(json!({
            "pubmed_api_key": "ncbi-live-key",
            "pubmed_email": "researcher@example.org",
            "pubmed_tool": "autonomics-test",
            "openalex_api_key": "oa-live-key",
            "crossref_mailto": "polite@example.org",
            "crossref_plus_api_token": "cr-plus-key",
            "semantic_scholar_api_key": "s2-live-key",
            "opengwas_token": "opengwas-live-jwt",
        })),
    )
    .await;
    assert_eq!(status, 200, "{result}");
    assert_eq!(result["restart_required"], false);
    assert_eq!(result["applied"]["pubmed_api_key"], "<redacted>");
    assert_eq!(result["applied"]["openalex_api_key"], "<redacted>");
    assert_eq!(result["applied"]["crossref_plus_api_token"], "<redacted>");
    assert_eq!(result["applied"]["semantic_scholar_api_key"], "<redacted>");
    assert_eq!(result["applied"]["opengwas_token"], "<redacted>");
    assert!(!result.to_string().contains("ncbi-live-key"));

    assert!(daemon.infra.bib.eutils.has_api_key());
    assert!(daemon.infra.bib.openalex.has_api_key());
    assert!(daemon.infra.bib.crossref.has_api_token());
    assert!(daemon.infra.bib.s2.has_api_key());
    assert!(daemon.infra.opengwas.has_token());

    let (status, section) = call(
        &http,
        &base,
        &daemon.token,
        reqwest::Method::GET,
        "/config/external.resources",
        None,
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(section["restart_required"], false);
    assert_eq!(section["values"]["pubmed_api_key"], "<redacted>");
    assert_eq!(section["values"]["pubmed_email"], "researcher@example.org");
    assert_eq!(section["sources"]["pubmed_api_key"]["source"], "db");

    // Clearing a secret updates both storage and the live client immediately.
    let (status, _) = call(
        &http,
        &base,
        &daemon.token,
        reqwest::Method::PUT,
        "/config/external.resources",
        Some(json!({
            "pubmed_api_key": null,
            "opengwas_token": null,
        })),
    )
    .await;
    assert_eq!(status, 200);
    assert!(!daemon.infra.bib.eutils.has_api_key());
    assert!(!daemon.infra.opengwas.has_token());
    // Untouched fields stay live.
    assert!(daemon.infra.bib.openalex.has_api_key());

    daemon.stop().await;
}
