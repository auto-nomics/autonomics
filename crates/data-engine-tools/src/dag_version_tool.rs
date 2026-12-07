use std::sync::Arc;

use agentik_core::tools::{ToolError, ToolFunction};
use agentik_proc::tool;
use agentik_sdk::types::ToolResult;
use async_trait::async_trait;
use data_engine::runtime::{DataEngineClient, FlowVersionAction};

use crate::ExecError;

#[tool(
    name = "dag_version",
    description = "Manage isolated DAG workspaces and immutable snapshots. Use refs to see the active workspace, branch with name to create an empty workspace (optional from seeds it from an active workspace version), and switch with name to open it. On the active ref, use commit with message, list with optional limit and offset, show with id, diff with id and optional to, or restore with id. DAG runs also save execution snapshots."
)]
pub struct DagVersionInput {
    #[serde(flatten)]
    pub request: FlowVersionAction,
}

pub struct DagVersionTool {
    client: Arc<DataEngineClient>,
}

impl DagVersionTool {
    pub fn new(client: Arc<DataEngineClient>) -> Self {
        Self { client }
    }
}

#[async_trait]
impl ToolFunction for DagVersionTool {
    type Input = DagVersionInput;

    async fn run(&self, input: Self::Input) -> Result<ToolResult, ToolError> {
        self.client
            .flow_version(input.request)
            .await
            .map(ToolResult::success_json)
            .map_err(|error| ExecError::from(error).into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentik_sdk::types::ToolResultContent;
    use data_engine::dag::DagHistory;
    use data_engine::data_engine::DataEngine;
    use data_engine::runtime::DataEngineManager;
    use serde_json::{Value, json};

    async fn execute(tool: &DagVersionTool, action: Value) -> Value {
        let result = tool.execute(action).await.unwrap();
        let ToolResultContent::Json(value) = result.content else {
            panic!("expected JSON DAG version result");
        };
        value
    }

    #[tokio::test]
    async fn version_tool_compares_and_restores_durable_agent_scoped_graphs() {
        let directory = tempfile::tempdir().unwrap();
        let db = directory.path().join("history.db");
        let history = DagHistory::open(&db).await.unwrap();
        let manager = DataEngineManager::with_policy_and_roots(
            DataEngine::builder().build().with_history(history),
            directory.path().join("work"),
            directory.path().join("receipts"),
        );
        let client = Arc::new(manager.client_for_agent("author"));
        let names: Vec<_> = crate::registrations(Arc::clone(&client))
            .into_iter()
            .map(|tool| tool.definition.name)
            .collect();
        assert!(names.iter().any(|name| name == "dag_version"));
        assert!(!names.iter().any(|name| name == "set_flow"));

        let tool = DagVersionTool::new(Arc::clone(&client));
        let edit = client
            .run_dag_shell("node('first', 'echo', {}); commit();".into(), false, None)
            .await
            .unwrap();
        assert!(edit.applied, "{:?}", edit.error);
        let first = execute(&tool, json!({"action": "commit", "message": "first graph"})).await;
        let id = first["version"]["id"].as_str().unwrap();

        let edit = client
            .run_dag_shell("node('second', 'echo', {}); commit();".into(), false, None)
            .await
            .unwrap();
        assert!(edit.applied, "{:?}", edit.error);
        let delta = execute(&tool, json!({"action": "diff", "id": id})).await;
        assert_eq!(delta["changes"]["processes"]["added"][0]["id"], "second");
        let second = execute(
            &tool,
            json!({"action": "commit", "message": "second graph"}),
        )
        .await;
        let second_id = second["version"]["id"].as_str().unwrap();
        let page = execute(&tool, json!({"action": "list", "limit": 1})).await;
        assert_eq!(page["versions"][0]["id"], second_id);
        assert_eq!(page["next_offset"], 1);
        let isolated = DagVersionTool::new(Arc::new(manager.client_for_agent("other")));
        assert_eq!(
            execute(&isolated, json!({"action": "list"})).await["versions"],
            json!([])
        );
        assert!(
            isolated
                .execute(json!({"action": "restore", "id": id}))
                .await
                .is_err()
        );

        assert_eq!(
            manager.evict_idle_actors(std::time::Duration::ZERO).await,
            2
        );
        drop(manager);
        let history = DagHistory::open(&db).await.unwrap();
        let manager = DataEngineManager::with_policy_and_roots(
            DataEngine::builder().build().with_history(history),
            directory.path().join("work"),
            directory.path().join("receipts"),
        );
        let client = Arc::new(manager.client_for_agent("author"));
        let tool = DagVersionTool::new(Arc::clone(&client));
        let stored = execute(&tool, json!({"action": "show", "id": id})).await;
        assert_eq!(stored["graph"]["processes"].as_array().unwrap().len(), 1);
        let delta = execute(&tool, json!({"action": "diff", "id": id, "to": second_id})).await;
        assert_eq!(delta["changes"]["processes"]["added"][0]["id"], "second");
        assert!(
            tool.execute(json!({"action": "restore", "id": "missing"}))
                .await
                .is_err()
        );
        assert!(client.get_flow().await.unwrap().process("second").is_some());
        assert_eq!(
            execute(&tool, json!({"action": "restore", "id": id})).await["restored"],
            true
        );
        assert_eq!(
            manager.evict_idle_actors(std::time::Duration::ZERO).await,
            1
        );
        let flow = manager.client_for_agent("author").get_flow().await.unwrap();
        assert!(flow.process("first").is_some());
        assert!(flow.process("second").is_none());
    }
    #[tokio::test]
    async fn branch_workspace_and_execution_snapshot_survive_actor_eviction() {
        let directory = tempfile::tempdir().unwrap();
        let storage = Arc::new(vfs::OpendalFileStorage::new_temp());
        let history = DagHistory::open_in_memory().await.unwrap();
        let manager = DataEngineManager::with_policy_and_roots(
            DataEngine::builder()
                .register_opendal_fs(storage.clone())
                .unwrap()
                .build()
                .with_history(history.clone()),
            directory.path().join("work"),
            directory.path().join("receipts"),
        );
        let client = Arc::new(manager.client_for_agent("author"));
        let tool = DagVersionTool::new(client.clone());
        let main = client
            .run_dag_shell(
                "node('main_node', 'echo', {}); commit();".into(),
                false,
                None,
            )
            .await
            .unwrap();
        assert!(main.applied, "{:?}", main.error);
        let version = execute(&tool, json!({"action":"commit","message":"main"})).await;
        let main_id = &version["version"]["id"];
        execute(
            &tool,
            json!({"action":"branch","name":"seeded","from":main_id}),
        )
        .await;
        execute(&tool, json!({"action":"switch","name":"seeded"})).await;
        assert!(
            client
                .get_flow()
                .await
                .unwrap()
                .process("main_node")
                .is_some()
        );
        execute(&tool, json!({"action":"branch","name":"experiment"})).await;
        execute(&tool, json!({"action":"switch","name":"experiment"})).await;
        assert!(client.get_flow().await.unwrap().processes().is_empty());
        let edit = client.run_dag_shell(
            "node('query', 'sql', {sql_query: 'SELECT 42 AS answer'}); node('extra', 'sql', {sql_query: 'SELECT * FROM port_0'}); edge('query', 0, 'extra', 0); commit();".into(),
            false, None
        ).await.unwrap();
        assert!(edit.applied, "{:?}", edit.error);
        let edit = client
            .run_dag_shell("remove_node('extra'); commit();".into(), false, None)
            .await
            .unwrap();
        assert!(edit.applied, "{:?}", edit.error);
        assert!(client.get_flow().await.unwrap().wires().is_empty());
        let report = client.run_flow(None, Default::default()).await.unwrap();
        assert!(report.ok, "{:?}", report.instances);
        let snapshot = report.snapshot_id.unwrap();
        let run_id = report.run_id.unwrap();
        assert_eq!(
            history.get_run(&run_id).await.unwrap().unwrap().ref_name,
            "flow:experiment"
        );
        let version = execute(&tool, json!({"action":"show","id":snapshot})).await;
        assert_eq!(version["graph"]["processes"][0]["id"], "query");
        let result = crate::get_output_tool::GetOutputTool(client.clone())
            .execute(json!({"id":"query"}))
            .await
            .unwrap();
        let ToolResultContent::Json(output) = result.content else {
            panic!("expected JSON output")
        };
        assert_eq!(output["items"], json!([{"answer":42}]));
        crate::dag_export_run_tool::DagExportRunTool(client.clone())
            .execute(json!({"run_id":run_id,"out_dir":"local:///exports"}))
            .await
            .unwrap();
        let metadata: Value = serde_json::from_slice(
            &storage
                .read_bytes(&format!("/exports/{run_id}/ro-crate-metadata.json"))
                .await
                .unwrap(),
        )
        .unwrap();
        assert!(
            metadata["@graph"]
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| entry["@type"] == "CreateAction"
                    && entry["name"] == report.instances[0].id.as_str())
        );
        assert_eq!(
            manager.evict_idle_actors(std::time::Duration::ZERO).await,
            1
        );
        let client = Arc::new(manager.client_for_agent("author"));
        let tool = DagVersionTool::new(client.clone());
        assert_eq!(
            execute(&tool, json!({"action":"refs"})).await["active"],
            "experiment"
        );
        assert!(client.get_flow().await.unwrap().process("query").is_some());
        execute(&tool, json!({"action":"switch","name":"main"})).await;
        assert!(
            client
                .get_flow()
                .await
                .unwrap()
                .process("main_node")
                .is_some()
        );
        assert!(client.get_flow().await.unwrap().process("query").is_none());
        assert!(
            tool.execute(json!({"action":"show","id":snapshot}))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn sql_failure_leaves_independent_processes_unaffected() {
        let (client, _handle) =
            data_engine::runtime::spawn_with_engine(DataEngine::builder().build());
        let edit = client.run_dag_shell(
            "node('bad_sql', 'sql', {sql_query: 'SELECT nonexistent FROM (SELECT 1 AS present)'}); node('downstream', 'sql', {sql_query: 'SELECT * FROM port_0'}); edge('bad_sql', 0, 'downstream', 0); for (let i = 0; i < 4; i++) node('ok_' + i, 'sql', {sql_query: 'SELECT 42 AS answer'}); commit();"
                .into(),
            false,
            None,
        ).await.unwrap();
        assert!(edit.applied, "{:?}", edit.error);
        let report = client.run_flow(None, Default::default()).await.unwrap();
        assert!(!report.ok && !report.cancelled);
        assert_eq!(report.processes["bad_sql"].failed, 1);
        assert_eq!(report.processes["downstream"].skipped, 1);
        for i in 0..4 {
            assert_eq!(report.processes[&format!("ok_{i}")].succeeded, 1);
        }
    }
}
