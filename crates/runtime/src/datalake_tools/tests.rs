use super::*;
use agentik_core::tools::ToolRegistration;
use serde_json::json;

fn find<'a>(tools: &'a [ToolRegistration], name: &str) -> &'a ToolRegistration {
    tools
        .iter()
        .find(|t| t.definition.name == name)
        .unwrap_or_else(|| panic!("missing {name}"))
}

#[tokio::test]
async fn datalake_tools_register_search_register_inspect_and_manage() {
    let lake = Arc::new(data_lake::DataLake::open_in_memory().await.unwrap());
    let tools = datalake_tool_registrations(lake.clone(), None, None);
    let names: Vec<&str> = tools.iter().map(|t| t.definition.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "datalake_locations",
            "datalake_search",
            "datalake_inspect",
            "datalake_register",
            "datalake_sync_and_manage"
        ]
    );

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("cohort.csv"), "sample_id,age\ns1,42\n").unwrap();

    let register = find(&tools, "datalake_register")
        .implementation
        .execute(json!({
            "action": "linked_local",
            "title": "UKB cohort",
            "namespace": "raw.ukb",
            "path": dir.path().display().to_string(),
            "format": "csv",
            "tags": ["gwas"]
        }))
        .await
        .unwrap();
    assert!(
        !register.is_error.unwrap_or(false),
        "{}",
        register.text_content()
    );
    let created: Value = serde_json::from_str(&register.text_content()).unwrap();
    let asset_id = created["asset"]["id"].as_str().unwrap().to_string();
    assert_eq!(created["logical_uri"], format!("datalake://{asset_id}"));

    let search = find(&tools, "datalake_search")
        .implementation
        .execute(json!({ "query": "sample_id" }))
        .await
        .unwrap();
    let found: Value = serde_json::from_str(&search.text_content()).unwrap();
    assert_eq!(found["count"], 1);

    let bind = find(&tools, "datalake_sync_and_manage")
        .implementation
        .execute(json!({
            "action": "bind_wiki",
            "reference": asset_id,
            "wiki_entry_id": "entry-1"
        }))
        .await
        .unwrap();
    assert!(!bind.is_error.unwrap_or(false));
    let inspect = find(&tools, "datalake_inspect")
        .implementation
        .execute(json!({ "reference": asset_id }))
        .await
        .unwrap();
    let detail: Value = serde_json::from_str(&inspect.text_content()).unwrap();
    assert_eq!(detail["wiki_entries"][0]["id"], "entry-1");

    let tag = find(&tools, "datalake_sync_and_manage")
        .implementation
        .execute(json!({
            "action": "tag",
            "reference": asset_id,
            "tag_name": "paper-v1",
            "version": "v1"
        }))
        .await
        .unwrap();
    assert!(!tag.is_error.unwrap_or(false), "{}", tag.text_content());

    let locations = find(&tools, "datalake_locations")
        .implementation
        .execute(json!({ "action": "register", "name": "GPU", "kind": "ssh_server", "ssh_host": "gpu-01", "network_zone": "lab-lan" }))
        .await
        .unwrap();
    assert!(
        !locations.is_error.unwrap_or(false),
        "{}",
        locations.text_content()
    );

    // Read-only registrations hide mutation actions on locations.
    let ro = datalake_read_registrations(lake, None);
    let denied = find(&ro, "datalake_locations")
        .implementation
        .execute(json!({ "action": "register", "name": "X", "ssh_host": "x" }))
        .await
        .unwrap();
    assert!(denied.is_error.unwrap_or(false));
}
