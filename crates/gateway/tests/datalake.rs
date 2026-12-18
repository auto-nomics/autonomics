#![cfg(unix)]

use std::path::Path;

use gateway::testing::start_mock_gateway;
use reqwest::StatusCode;
use serde_json::{Value, json};

struct Api {
    http: reqwest::Client,
    base: String,
    auth: String,
}

impl Api {
    fn new(addr: std::net::SocketAddr, token: &str) -> Self {
        Self {
            http: reqwest::Client::new(),
            base: format!("http://{addr}/api/v1"),
            auth: format!("Bearer {token}"),
        }
    }

    async fn request(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut req = self
            .http
            .request(method, format!("{}{path}", self.base))
            .header("Authorization", &self.auth);
        if let Some(body) = body {
            req = req.json(&body);
        }
        let resp = req.send().await.unwrap();
        let status = resp.status();
        let text = resp.text().await.unwrap();
        if !status.is_success() {
            eprintln!("request {path} -> {status}: {text}");
        }
        let value = serde_json::from_str(&text).unwrap_or(Value::Null);
        (status, value)
    }

    async fn ok(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> Value {
        let (status, value) = self.request(method, path, body).await;
        assert!(status.is_success(), "{path} returned {status}: {value}");
        value
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn datalake_rest_lifecycle_workspace_promote_and_mcp_readonly() {
    let daemon = start_mock_gateway("unused").await;
    let api = Api::new(daemon.addr, &daemon.token);

    // 1. Locations + local probe.
    let locations = api
        .ok(reqwest::Method::GET, "/datalake/locations", None)
        .await;
    assert!(
        locations["locations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["id"] == "local")
    );
    let created_location = api
        .ok(
            reqwest::Method::POST,
            "/datalake/locations",
            Some(json!({
                "id": "hpc-a",
                "name": "HPC A",
                "kind": "hpc_cluster",
                "ssh_host": "hpc-a",
                "network_zone": "campus-vpn",
                "scheduler": "slurm",
                "default_scratch_root": "/scratch/wjx"
            })),
        )
        .await;
    assert_eq!(created_location["location"]["id"], "hpc-a");
    let probed = api
        .ok(
            reqwest::Method::POST,
            "/datalake/locations/local/probe",
            None,
        )
        .await;
    assert_eq!(probed["probe"]["reachable"], true);

    // 2. Warehouses and namespaces.
    let warehouses = api
        .ok(reqwest::Method::GET, "/datalake/warehouses", None)
        .await;
    assert!(
        warehouses["warehouses"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["slug"] == "default")
    );
    let ns = api
        .ok(
            reqwest::Method::POST,
            "/datalake/warehouses/default/namespaces",
            Some(json!({ "full_name": "raw.ukb", "description": "UKB raw" })),
        )
        .await;
    assert_eq!(ns["namespace"]["full_name"], "raw.ukb");
    let namespaces = api
        .ok(
            reqwest::Method::GET,
            "/datalake/warehouses/default/namespaces",
            None,
        )
        .await;
    assert_eq!(namespaces["namespaces"].as_array().unwrap().len(), 1);

    // 3. Register a linked local dataset and search it by CSV header.
    let raw = tempfile::tempdir().unwrap();
    let data_dir = raw.path().join("cohort");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::write(
        data_dir.join("phenotypes.csv"),
        "sample_id,age,group\ns1,42,case\n",
    )
    .unwrap();
    let registered = api
        .ok(
            reqwest::Method::POST,
            "/datalake/assets",
            Some(json!({
                "namespace": "raw.ukb",
                "title": "UKB 队列数据",
                "kind": "cohort",
                "format": "csv",
                "tags": ["gwas"],
                "path": data_dir.display().to_string(),
                "storage_mode": "linked"
            })),
        )
        .await;
    let asset_id = registered["asset"]["id"].as_str().unwrap().to_string();
    assert_eq!(registered["logical_uri"], format!("datalake://{asset_id}"));
    let search = api
        .ok(
            reqwest::Method::GET,
            "/datalake/assets?query=sample_id",
            None,
        )
        .await;
    assert_eq!(search["count"], 1);
    assert_eq!(search["assets"][0]["id"], asset_id);

    // 4. Tag, inspect detail, files and file preview.
    api.ok(
        reqwest::Method::POST,
        &format!("/datalake/assets/{asset_id}/tags"),
        Some(json!({ "tag_name": "paper-v1", "version": "v1" })),
    )
    .await;
    let detail = api
        .ok(
            reqwest::Method::GET,
            &format!("/datalake/assets/{asset_id}"),
            None,
        )
        .await;
    assert_eq!(detail["tags"][0]["tag_name"], "paper-v1");
    assert_eq!(detail["replicas"].as_array().unwrap().len(), 1);
    let files = api
        .ok(
            reqwest::Method::GET,
            &format!("/datalake/assets/{asset_id}/files?version=v1"),
            None,
        )
        .await;
    assert_eq!(files["headers"], json!(["sample_id", "age", "group"]));
    let preview = api
        .ok(
            reqwest::Method::GET,
            &format!("/datalake/assets/{asset_id}/file?version=v1&path=phenotypes.csv"),
            None,
        )
        .await;
    assert!(
        preview["content"]
            .as_str()
            .unwrap()
            .contains("sample_id,age")
    );

    // 5. Sync to a second local path and verify the new replica.
    let sync_dir = raw.path().join("copy_v1");
    let synced = api
        .ok(
            reqwest::Method::POST,
            &format!("/datalake/assets/{asset_id}/replicas/sync"),
            Some(json!({
                "version": "v1",
                "target_location_id": "local",
                "target_path": sync_dir.display().to_string(),
                "storage_mode": "linked"
            })),
        )
        .await;
    let replica_id = synced["replica"]["id"].as_str().unwrap().to_string();
    let verified = api
        .ok(
            reqwest::Method::POST,
            &format!("/datalake/replicas/{replica_id}/verify"),
            None,
        )
        .await;
    assert_eq!(verified["replica"]["status"], "available");

    // 6. Second version + lineage, soft delete and undrop.
    let derived = raw.path().join("derived");
    std::fs::create_dir_all(&derived).unwrap();
    std::fs::write(derived.join("summary.tsv"), "trait\tbeta\nldl\t0.31\n").unwrap();
    let v2 = api
        .ok(
            reqwest::Method::POST,
            "/datalake/assets",
            Some(json!({
                "asset_ref": asset_id,
                "path": derived.display().to_string(),
                "storage_mode": "managed",
                "parent_version_ids": [registered["version"]["id"]]
            })),
        )
        .await;
    assert_eq!(v2["version"]["version"], 2);
    let lineage = api
        .ok(
            reqwest::Method::GET,
            &format!("/datalake/assets/{asset_id}/lineage?version=v2"),
            None,
        )
        .await;
    assert_eq!(lineage["ancestors"].as_array().unwrap().len(), 1);
    api.ok(
        reqwest::Method::DELETE,
        &format!("/datalake/assets/{asset_id}"),
        None,
    )
    .await;
    let deleted = api
        .ok(
            reqwest::Method::GET,
            "/datalake/assets?include_deleted=true",
            None,
        )
        .await;
    assert!(
        deleted["assets"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["id"] == asset_id && !a["deleted_at"].is_null())
    );
    let undropped = api
        .ok(
            reqwest::Method::POST,
            &format!("/datalake/assets/{asset_id}/undrop"),
            None,
        )
        .await;
    assert!(undropped["asset"]["deleted_at"].is_null());

    // 7. Managed workspace outputs promoted into the lake and linked back to
    //    the workspace's Wiki entry.
    let entry = api
        .ok(
            reqwest::Method::POST,
            "/wiki/entries",
            Some(json!({ "title": "Lake Cohort Note", "content": "References the cohort." })),
        )
        .await;
    let entry_id = entry["id"].as_str().unwrap().to_string();
    let ws = api
        .ok(
            reqwest::Method::POST,
            "/acp/workspaces",
            Some(json!({
                "name": "Analysis WS",
                "wiki_entry_id": entry_id,
                "target_location_id": "hpc-a",
                "remote_root_path": "/scratch/ws",
                "mounts": [{
                    "path": "",
                    "source": { "kind": "data_pool", "dataset_id": asset_id, "version": "v1" }
                }]
            })),
        )
        .await;
    let workspace_id = ws["id"].as_str().unwrap().to_string();
    let root_path = ws["root_path"].as_str().unwrap().to_string();
    let mounted = &ws["mounts"][0];
    assert_eq!(mounted["access"], "read_only");
    assert_eq!(mounted["data_pool"]["status"], "needs_transfer");
    assert_eq!(mounted["data_pool"]["ssh_host"], "hpc-a");
    let manifest: Value = serde_json::from_slice(
        &std::fs::read(Path::new(&root_path).join("AUTONOMICS_MANIFEST.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(manifest["workspace"]["target_location_id"], "hpc-a");
    assert_eq!(manifest["inputs"][0]["status"], "needs_transfer");
    assert_eq!(manifest["inputs"][0]["ssh_host"], "hpc-a");
    assert_eq!(manifest["inputs"][0]["network_zone"], "campus-vpn");
    assert_eq!(manifest["inputs"][0]["scheduler"], "slurm");
    assert_eq!(
        manifest["inputs"][0]["remote_path"],
        format!(
            "/scratch/ws/{}",
            registered["asset"]["slug"].as_str().unwrap()
        )
    );

    std::fs::write(
        Path::new(&root_path).join("outputs/result.tsv"),
        "trait\tp\nldl\t1e-8\n",
    )
    .unwrap();
    let promoted = api
        .ok(
            reqwest::Method::POST,
            "/datalake/promote",
            Some(json!({
                "workspace_id": workspace_id,
                "namespace": "derived.mr",
                "title": "MR result"
            })),
        )
        .await;
    let promoted_id = promoted["asset"]["id"].as_str().unwrap().to_string();
    assert_eq!(promoted["asset"]["wiki_entry_ids"], json!([entry_id]));
    assert_eq!(promoted["replica"]["storage_mode"], "managed");
    let wiki_assets = api
        .ok(
            reqwest::Method::GET,
            &format!("/datalake/wiki/{entry_id}/assets"),
            None,
        )
        .await;
    assert_eq!(wiki_assets["count"], 1);
    assert_eq!(wiki_assets["assets"][0]["id"], promoted_id);

    // 8. External /mcp surface exposes only the three read-only data lake tools.
    let mcp_url = format!("http://{}/mcp", daemon.addr);
    let init = api
        .http
        .post(&mcp_url)
        .header("Authorization", &api.auth)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": { "name": "lake-test", "version": "1.0" }
            }
        }))
        .send()
        .await
        .unwrap();
    assert!(init.status().is_success());
    let sid = init
        .headers()
        .get("mcp-session-id")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let list: Value = api
        .http
        .post(&mcp_url)
        .header("Authorization", &api.auth)
        .header("Mcp-Session-Id", &sid)
        .json(&json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let tools = list["result"]["tools"].as_array().unwrap();
    for name in ["datalake_locations", "datalake_search", "datalake_inspect"] {
        let tool = tools.iter().find(|t| t["name"] == name).expect(name);
        assert_eq!(tool["annotations"]["readOnlyHint"], true);
    }
    assert!(!tools.iter().any(|t| t["name"] == "datalake_register"));
    let call: Value = api
        .http
        .post(&mcp_url)
        .header("Authorization", &api.auth)
        .header("Mcp-Session-Id", &sid)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "datalake_search", "arguments": { "query": "sample_id" } }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(call["result"]["isError"], false, "{call}");
    assert!(
        call["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains(&asset_id)
    );

    let _ = daemon.stop().await;
}
