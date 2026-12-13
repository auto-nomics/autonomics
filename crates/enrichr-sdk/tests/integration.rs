//! Offline integration tests: registration shape and input validation without
//! network access.

use std::sync::Arc;

use agentik_core::tools::ToolFunction;

use enrichr_sdk::EnrichrClient;
use enrichr_sdk::tools::{AddListTool, BackgroundEnrichTool, EnrichTool};

fn client() -> Arc<EnrichrClient> {
    Arc::new(
        EnrichrClient::builder()
            .disable_rate_limit()
            .build()
            .unwrap(),
    )
}

#[test]
fn tool_registrations_expose_unique_definitions() {
    let registrations = enrichr_sdk::enrichr_registrations(client());
    let names: Vec<_> = registrations
        .iter()
        .map(|registration| registration.definition.name.as_str())
        .collect();
    assert_eq!(
        names,
        vec![
            "enrichr_libraries",
            "enrichr_add_list",
            "enrichr_enrich",
            "enrichr_view_list",
            "enrichr_background_enrich",
            "enrichr_gene_map",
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

    let add_list = AddListTool::new(client.clone());
    let error = add_list
        .execute(serde_json::json!({"genes": []}))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("at least one"));

    let enrich = EnrichTool::new(client.clone());
    let error = enrich
        .execute(serde_json::json!({"background_type": "KEGG_2021_Human"}))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("either genes or user_list_id"));
    let error = enrich
        .execute(serde_json::json!({
            "genes": ["TP53"],
            "user_list_id": 123,
            "background_type": "KEGG_2021_Human"
        }))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("not both"));

    let background = BackgroundEnrichTool::new(client);
    let error = background
        .execute(serde_json::json!({
            "genes": ["TP53"],
            "background_genes": [],
            "background_type": "KEGG_2021_Human"
        }))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("background_genes"));
}
