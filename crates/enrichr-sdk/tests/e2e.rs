//! Live end-to-end coverage through the agent tools. Run
//! explicitly: `cargo test -p enrichr-sdk --test e2e -- --ignored`
//!
//! The scenarios share one test function so every HTTP call is strictly
//! sequential: Enrichr's front nginx rejects bursts per IP, so parallel tests
//! can exceed the burst window even with per-client one-second pacing.

use std::sync::Arc;

use agentik_core::tools::ToolFunction;

use enrichr_sdk::EnrichrClient;
use enrichr_sdk::tools::{AddListTool, EnrichTool, GeneMapTool, LibrariesTool};

async fn agent_tools_submit_enrich_and_annotate(client: Arc<EnrichrClient>) {
    let libraries = LibrariesTool::new(client.clone());
    let result = libraries
        .execute(serde_json::json!({"query": "KEGG", "limit": 5}))
        .await
        .unwrap();
    let text = result.text_content();
    assert!(text.contains("Enrichr libraries"));
    assert!(text.contains("KEGG_2021_Human"));

    let add_list = AddListTool::new(client.clone());
    let result = add_list
        .execute(serde_json::json!({
            "genes": ["TP53", "BRCA1", "EGFR", "MYC", "PTEN"],
            "description": "e2e"
        }))
        .await
        .unwrap();
    let text = result.text_content();
    assert!(text.contains("User list ID"));

    let enrich = EnrichTool::new(client.clone());
    let result = enrich
        .execute(serde_json::json!({
            "genes": ["TP53", "BRCA1", "EGFR", "MYC", "PTEN"],
            "background_type": "GO_Biological_Process_2025",
            "limit": 5
        }))
        .await
        .unwrap();
    let text = result.text_content();
    assert!(text.contains("Enrichr enrichment — GO_Biological_Process_2025"));
    assert!(
        text.to_lowercase().contains("regulation"),
        "expected regulation-related GO terms in: {text}"
    );

    let gene_map = GeneMapTool::new(client);
    let result = gene_map
        .execute(serde_json::json!({"gene": "TP53", "limit": 5}))
        .await
        .unwrap();
    let text = result.text_content();
    assert!(text.contains("Enrichr gene map"));
}

#[tokio::test]
#[ignore = "uses the public Enrichr API"]
async fn e2e_tools_against_public_enrichr() {
    agent_tools_submit_enrich_and_annotate(Arc::new(EnrichrClient::new())).await;
}
