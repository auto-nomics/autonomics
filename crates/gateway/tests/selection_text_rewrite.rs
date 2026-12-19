use std::sync::{Arc, Mutex};

use axum::{Json, Router, extract::State, routing::post};
use gateway::{
    proto::{SaveModelRequest, SaveProviderRequest},
    testing::start_mock_gateway,
};
use reqwest::StatusCode;
use serde_json::{Value, json};

async fn model(
    State(calls): State<Arc<Mutex<Vec<Value>>>>,
    Json(body): Json<Value>,
) -> Json<Value> {
    let prompt = body["messages"].to_string();
    let (content, stop_reason) = if prompt.contains("tool-fixture") {
        (
            json!([{"type":"tool_use","id":"unexpected","name":"write","input":{}}]),
            "tool_use",
        )
    } else if prompt.contains("partial-fixture") {
        (
            json!([{"type":"text","text":"{\"replacement\":\"partial\"}"}]),
            "max_tokens",
        )
    } else if prompt.contains("path-fixture") {
        (
            json!([{"type":"text","text":"{\"replacement\":\"changed\",\"path\":\"other\"}"}]),
            "end_turn",
        )
    } else {
        (
            json!([{"type":"text","text":"{\"replacement\":\"  changed\\n\"}"}]),
            "end_turn",
        )
    };
    let name = body["model"].clone();
    calls.lock().unwrap().push(body);
    Json(json!({
        "id":"msg_rewrite","type":"message","role":"assistant","model":name,
        "content":content,"stop_reason":stop_reason,"stop_sequence":null,
        "usage":{"input_tokens":10,"output_tokens":10}
    }))
}

#[tokio::test]
async fn direct_rewrite_uses_configured_model_without_tools_or_sessions() {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let provider = Router::new()
        .route("/v1/messages", post(model))
        .with_state(Arc::clone(&calls));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, provider).await.unwrap() });
    let gateway = start_mock_gateway("unused").await;
    let client = gateway.client();
    client
        .save_provider(&SaveProviderRequest {
            name: "rewrite-fixture".into(),
            provider_type: "anthropic".into(),
            base_url,
            api_key: "synthetic-key".into(),
        })
        .await
        .unwrap();
    client
        .save_model(&SaveModelRequest {
            provider_name: "rewrite-fixture".into(),
            original_model_name: None,
            model_name: "rewrite-v1".into(),
            context_length: 32_768,
            max_output_tokens: 1024,
            vision_ability: false,
            supports_function_calling: true,
            supports_streaming: false,
            supports_thinking: false,
            thinking_enabled: false,
            input_token_price: 0.,
            output_token_price: 0.,
        })
        .await
        .unwrap();

    let http = reqwest::Client::new();
    let base = format!("http://{}/api/v1", gateway.addr);
    let request = |text: &str| {
        http.post(format!("{base}/selection/rewrite")).json(&json!({
            "text":text,"provider":"rewrite-fixture","model":"rewrite-v1"
        }))
    };
    assert_eq!(
        request("Rewrite.").send().await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    let result: Value = request("Rewrite the selected text.")
        .bearer_auth(&gateway.token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(result, json!({"replacement":"  changed\n"}));
    for invalid in ["tool-fixture", "partial-fixture", "path-fixture"] {
        let response = request(invalid)
            .bearer_auth(&gateway.token)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    }
    {
        let calls = calls.lock().unwrap();
        assert_eq!(calls.len(), 4);
        assert!(calls.iter().all(|call| call["model"] == "rewrite-v1"
            && (call["tools"].is_null() || call["tools"].as_array().is_some_and(Vec::is_empty))));
    }
    let sessions: Value = http
        .get(format!("{base}/acp/sessions"))
        .bearer_auth(&gateway.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(sessions, json!([]));
    gateway.stop().await;
    server.abort();
}
