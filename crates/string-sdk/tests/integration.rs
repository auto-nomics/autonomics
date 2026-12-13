use std::sync::Arc;

use agentik_core::tools::ToolFunction;

use string_sdk::StringDbClient;
use string_sdk::tools::{NetworkImageTool, NetworkSummaryTool, ResolveIdentifiersTool};

fn client() -> Arc<StringDbClient> {
    Arc::new(
        StringDbClient::builder()
            .caller_identity("string-sdk-tests")
            .disable_rate_limit()
            .build()
            .unwrap(),
    )
}

#[test]
fn tool_registrations_expose_unique_definitions() {
    let registrations = string_sdk::string_registrations(client());
    let names: Vec<_> = registrations
        .iter()
        .map(|registration| registration.definition.name.as_str())
        .collect();
    assert_eq!(
        names,
        vec![
            "string_resolve_identifiers",
            "string_network_summary",
            "string_network_image",
        ]
    );
    for registration in registrations {
        assert!(!registration.definition.description.is_empty());
        assert_eq!(registration.definition.input_schema.schema_type, "object");
    }
}

#[tokio::test]
async fn tools_validate_inputs_before_network_calls() {
    let client = client();
    let resolve = ResolveIdentifiersTool::new(client.clone());
    let error = resolve
        .execute(serde_json::json!({"identifiers": []}))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("at least one"));

    let summary = NetworkSummaryTool::new(client.clone());
    let error = summary
        .execute(serde_json::json!({"identifiers": ["TP53"]}))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("at least two"));

    let image = NetworkImageTool::new(client);
    let error = image
        .execute(serde_json::json!({
            "identifiers": ["TP53"],
            "image_format": "pdf"
        }))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("image_format"));
}
