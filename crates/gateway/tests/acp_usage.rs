//! External harness account usage API: readings and preferences round
//! trip, optional credentials are sealed and never echoed, and changes are
//! broadcast. The polling loop is never started here, so no provider is
//! read from this machine.

use gateway::testing::start_mock_gateway;
use reqwest::StatusCode;
use serde_json::{Value, json};

fn client(token: &str) -> reqwest::Client {
    reqwest::Client::builder()
        .default_headers({
            let mut headers = reqwest::header::HeaderMap::new();
            headers.insert(
                reqwest::header::AUTHORIZATION,
                format!("Bearer {token}").parse().unwrap(),
            );
            headers
        })
        .build()
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn account_usage_readings_and_preferences_round_trip() {
    let daemon = start_mock_gateway("unused").await;
    let base = format!("http://{}/api/v1/acp/usage", daemon.addr);

    let state: Value = client(&daemon.token)
        .get(&base)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        state["providers"],
        json!({}),
        "nothing is read before polling starts"
    );
    assert_eq!(state["refreshing"], false);
    assert_eq!(state["preferences"]["poll_interval_secs"], 300);
    assert_eq!(state["preferences"]["percentage_display"], "used");
    assert_eq!(state["preferences"]["status_bar_mode"], "compact");
    assert_eq!(state["preferences"]["gemini_cli_oauth_enabled"], false);
    let credentials = state["credentials"].as_object().unwrap();
    assert_eq!(
        credentials.len(),
        4,
        "only the providers that take a saved credential"
    );
    for provider in ["deepseek", "minimax", "opencode-go", "zcode"] {
        assert_eq!(
            credentials[provider]["configured_in_vault"], false,
            "{provider}"
        );
        assert_eq!(
            credentials[provider]["supports_vault_credentials"], true,
            "{provider}"
        );
    }

    // Every change is broadcast to the SSE bridge.
    let mut events = daemon.acp.subscribe();

    // A patch changes only the fields it names.
    let client = client(&daemon.token);
    let updated: Value = client
        .put(format!("{base}/preferences"))
        .json(&json!({
            "percentage_display": "remaining",
            "status_bar_mode": "verbose",
            "pinned_providers": ["codex"],
            "poll_interval_secs": 900,
            "zcode_site": "bigmodel"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(updated["preferences"]["percentage_display"], "remaining");
    assert_eq!(updated["preferences"]["status_bar_mode"], "verbose");
    assert_eq!(updated["preferences"]["pinned_providers"], json!(["codex"]));
    assert_eq!(updated["preferences"]["poll_interval_secs"], 900);
    assert_eq!(updated["preferences"]["zcode_site"], "bigmodel");
    assert_eq!(updated["preferences"]["minimax_endpoint_mode"], "overseas");
    let broadcast = tokio::time::timeout(std::time::Duration::from_secs(5), events.recv())
        .await
        .unwrap()
        .unwrap();
    let wire = serde_json::to_value(&broadcast).unwrap();
    assert_eq!(wire["kind"], "account_usage_updated");
    assert_eq!(
        wire["state"]["preferences"]["percentage_display"],
        "remaining"
    );
    let again: Value = client
        .get(&base)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(again["preferences"], updated["preferences"]);
    // Out-of-range values are pulled back in rather than refused.
    let clamped: Value = client
        .put(format!("{base}/preferences"))
        .json(&json!({"poll_interval_secs": 5, "minimax_endpoint_mode": "nowhere"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(clamped["preferences"]["poll_interval_secs"], 60);
    assert_eq!(clamped["preferences"]["minimax_endpoint_mode"], "overseas");
    let platform: Value = client
        .put(format!("{base}/preferences"))
        .json(&json!({"minimax_endpoint_mode": "cn-platform"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        platform["preferences"]["minimax_endpoint_mode"],
        "cn-platform"
    );
    assert_eq!(
        client
            .put(format!("{base}/preferences"))
            .json(&json!({"percentage_display": "sideways"}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn saved_credentials_are_sealed_and_never_echoed() {
    let daemon = start_mock_gateway("unused").await;
    let base = format!("http://{}/api/v1/acp/usage/credentials", daemon.addr);
    let client = client(&daemon.token);
    let secret = "sk-usage-test-secret-0123456789abcdef";

    let saved = client
        .put(format!("{base}/deepseek"))
        .json(&json!({"fields": {"api_key": secret}}))
        .send()
        .await
        .unwrap();
    assert_eq!(saved.status(), 200);
    let saved: Value = saved.json().await.unwrap();
    assert_eq!(
        saved["credentials"]["deepseek"]["configured_in_vault"],
        true
    );
    assert_eq!(
        saved["credentials"]["deepseek"]["saved_fields"],
        json!(["api_key"])
    );
    assert_eq!(
        saved["credentials"]["deepseek"]["masked_fields"]["api_key"],
        json!("sk-\u{2022}\u{2022}\u{2022}\u{2022}cdef")
    );
    assert!(
        !saved.to_string().contains(secret),
        "the key must never come back in a response"
    );

    // A field the provider does not take is refused, not stored.
    let refused = client
        .put(format!("{base}/deepseek"))
        .json(&json!({"fields": {"cookie": "pasted"}}))
        .send()
        .await
        .unwrap();
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    let refused = client
        .put(format!("{base}/minimax"))
        .json(&json!({"fields": {"cookie": "a=b", "group_id": "g1"}}))
        .send()
        .await
        .unwrap();
    assert_eq!(refused.status(), 200);
    let shown: Value = client
        .get(format!("http://{}/api/v1/acp/usage", daemon.addr))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        shown["credentials"]["minimax"]["saved_fields"],
        json!(["cookie", "group_id"])
    );
    assert_eq!(
        shown["credentials"]["minimax"]["masked_fields"]["cookie"],
        json!("\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}")
    );
    assert_eq!(
        shown["credentials"]["minimax"]["masked_fields"]["group_id"],
        json!("\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}")
    );

    // The sealed store holds no plaintext, and the session store holds
    // nothing about it at all.
    let vault =
        std::fs::read_to_string(daemon.acp.state_dir().join("mcp").join("credentials.json"))
            .unwrap();
    assert!(vault.contains("usage:deepseek"), "the entry is there");
    assert!(!vault.contains(secret), "and sealed");

    assert_eq!(
        client
            .put(format!("{base}/claude"))
            .json(&json!({"fields": {"api_key": "x"}}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST,
        "providers that read the harness's own sign-in take no saved credential"
    );
    assert_eq!(
        client
            .put(format!("{base}/nope"))
            .json(&json!({"fields": {}}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );

    let cleared: Value = client
        .delete(format!("{base}/deepseek"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        cleared["credentials"]["deepseek"]["configured_in_vault"],
        false
    );
    assert_eq!(
        daemon.acp.usage_monitor().state().credentials[&acp::usage::UsageProviderId::Deepseek]
            .saved_fields,
        Vec::<String>::new()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reading_of_one_provider_can_be_forced() {
    let daemon = start_mock_gateway("unused").await;
    let client = client(&daemon.token);
    let base = format!("http://{}/api/v1/acp/usage/refresh", daemon.addr);
    // Polling is not running here: a refresh request is accepted, changes
    // nothing, and reads nothing from this machine.
    // An empty body is a valid request.
    let state: Value = client
        .post(&base)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(state["refreshing"], false);
    assert_eq!(state["last_full_refresh_at"], Value::Null);
    let bad = client
        .post(&base)
        .json(&json!({"provider": "nope"}))
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
}
