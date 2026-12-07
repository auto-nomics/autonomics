use std::sync::Arc;

use agentik_core::tools::{ToolError, ToolFunction};
use agentik_proc::tool;
use agentik_sdk::types::ToolResult;
use async_trait::async_trait;
use data_engine::runtime::{DataEngineClient, FlowVersionAction};

use crate::ExecError;

#[tool(
    name = "dag_version",
    description = "Manage saved versions of this agent's DAG. Use commit with message to save the current graph.                   Use list with optional limit and offset to discover version IDs. Use show with id to inspect                   a version, or diff with id and optional to to compare it with the current graph or a saved version.                   Use restore with id to replace the current graph. Save work you want to keep before restoring."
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
}
