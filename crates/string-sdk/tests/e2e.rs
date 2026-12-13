//! Live API end-to-end coverage through the agent tools. Run explicitly:
//! `cargo test -p string-sdk --test e2e -- --ignored`

use std::sync::Arc;

use agentik_core::tools::ToolFunction;

use string_sdk::StringDbClient;
use string_sdk::tools::{NetworkImageTool, NetworkSummaryTool, ResolveIdentifiersTool};

#[tokio::test]
#[ignore = "uses the public STRING API"]
async fn agent_tools_resolve_summarize_and_preview() {
    let client = Arc::new(
        StringDbClient::builder()
            .caller_identity("string-sdk-e2e")
            .build()
            .unwrap(),
    );

    let resolver = ResolveIdentifiersTool::new(client.clone());
    let result = resolver
        .execute(serde_json::json!({
            "identifiers": ["TP53", "CDK2"],
            "species": "9606"
        }))
        .await
        .unwrap();
    assert!(result.text_content().contains("9606.ENSP"));

    let summary = NetworkSummaryTool::new(client.clone());
    let result = summary
        .execute(serde_json::json!({
            "identifiers": ["TP53", "CDK2"],
            "species": "9606"
        }))
        .await
        .unwrap();
    let summary = result.text_content();
    assert!(summary.contains("STRING network summary"));
    assert!(summary.contains("Top functional terms"));

    let image = NetworkImageTool::new(client);
    let result = image
        .execute(serde_json::json!({
            "identifiers": ["TP53", "CDK2"],
            "species": "9606",
            "image_format": "png"
        }))
        .await
        .unwrap();
    let agentik_sdk::types::ToolResultContent::Blocks(blocks) = result.content else {
        panic!("network image tool should return image blocks");
    };
    assert!(blocks.iter().any(|block| {
        matches!(
            block,
            agentik_sdk::types::ToolResultBlock::Image { source: _ }
        )
    }));
}
