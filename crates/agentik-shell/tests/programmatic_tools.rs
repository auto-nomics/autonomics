#![cfg(feature = "agent-tools")]

use std::sync::Arc;
use std::time::Duration;

use agentik_core::tools::task_runtime::TaskStatus;
use agentik_core::tools::{
    ExecutionMode, TaskStore, ToolError, ToolFunction, ToolRegistry, ToolResult, ToolUse, Toolset,
};
use agentik_proc::tool;
use async_trait::async_trait;
use serde_json::json;
use tokio::sync::{Notify, RwLock};

#[tool(name = "echo", description = "Return the given count.")]
struct EchoInput {
    count: u64,
}

struct Echo;

#[async_trait]
impl ToolFunction for Echo {
    type Input = EchoInput;

    async fn run(&self, input: EchoInput) -> Result<ToolResult, ToolError> {
        Ok(ToolResult::success_json(json!({"count": input.count})))
    }
}

#[tool(name = "gated", description = "Wait for a test signal.")]
struct GatedInput {}

struct Gated(Arc<Notify>);

#[async_trait]
impl ToolFunction for Gated {
    type Input = GatedInput;

    fn execution_mode(&self) -> ExecutionMode {
        ExecutionMode::Async
    }

    async fn run(&self, _: GatedInput) -> Result<ToolResult, ToolError> {
        self.0.notified().await;
        Ok(ToolResult::success("completed"))
    }
}

fn toolset(gate: Arc<Notify>) -> (Toolset, Arc<RwLock<TaskStore>>) {
    let mut registry = ToolRegistry::new();
    registry
        .register_all(vec![
            agentik_shell::tools::registration(),
            Echo.into(),
            Gated(gate).into(),
        ])
        .unwrap();
    let tasks = Arc::new(RwLock::new(TaskStore::new()));
    let toolset = Toolset::from_registry_with_tasks(Arc::new(registry), Arc::clone(&tasks), None);
    (toolset, tasks)
}

async fn js(toolset: &Toolset, code: &str) -> ToolResult {
    let call = ToolUse {
        id: "script".to_owned(),
        name: "js".to_owned(),
        input: json!({ "code": code }),
    };
    toolset
        .execute_model(&[call], None)
        .await
        .unwrap()
        .remove(0)
}

#[tokio::test]
async fn model_can_call_registered_tools_directly_and_through_js() {
    let (toolset, _) = toolset(Arc::default());
    let advertised = toolset.model_tools();
    for name in ["js", "echo", "gated"] {
        assert!(advertised.iter().any(|tool| tool.name == name), "{name}");
    }

    let direct = ToolUse {
        id: "direct".to_owned(),
        name: "echo".to_owned(),
        input: json!({"count": 2}),
    };
    let result = toolset
        .execute_model(&[direct], None)
        .await
        .unwrap()
        .remove(0);
    assert_eq!(result.tool_use_id, "direct");
    assert_eq!(
        result.content,
        agentik_core::tools::ToolResultContent::Json(json!({"count": 2}))
    );
    let scripted = js(&toolset, "console.log(await tools.echo({count: 2}));").await;
    assert!(scripted.text_content().contains(r#""count":2"#));
}

#[tokio::test]
async fn sessions_without_js_keep_direct_tools() {
    let mut registry = ToolRegistry::new();
    registry.register(Echo.into()).unwrap();
    let toolset = Toolset::from_registry(Arc::new(registry), None);
    assert_eq!(toolset.model_tools()[0].name, "echo");

    let direct = ToolUse {
        id: "direct".to_owned(),
        name: "echo".to_owned(),
        input: json!({"count": 2}),
    };
    let result = toolset
        .execute_model(&[direct], None)
        .await
        .unwrap()
        .remove(0);
    assert_eq!(
        result.content,
        agentik_core::tools::ToolResultContent::Json(json!({"count": 2}))
    );
}

#[tokio::test]
async fn dispatches_registered_tools_with_validation_and_discovery() {
    let (toolset, _) = toolset(Arc::default());
    let result = js(
        &toolset,
        r#"
        console.log(Object.keys(tools));
        console.log(toolDefinitions()[0].input_schema.required);
        console.log(await tools.echo({count: "2"}));
        try { await tools.echo({}); } catch (e) { console.log("invalid input"); }
        try { await __callTool("js", {}); } catch (e) { console.log("recursion blocked"); }
        "#,
    )
    .await;
    assert_ne!(result.is_error, Some(true), "{result:?}");
    assert_eq!(
        result.text_content(),
        "[\"echo\",\"gated\"]\n[\"count\"]\n{\"count\":2}\ninvalid input\nrecursion blocked\n"
    );
}

#[tokio::test]
async fn background_dispatch_uses_the_session_task_store() {
    let gate = Arc::new(Notify::new());
    let (toolset, tasks) = toolset(Arc::clone(&gate));
    let result = js(&toolset, "console.log(await tools.gated());").await;
    assert_ne!(result.is_error, Some(true), "{result:?}");
    assert!(result.text_content().contains("Task #"));
    let mut status = {
        let tasks = tasks.read().await;
        let task = tasks.iter().find(|task| task.name() == "gated").unwrap();
        assert!(!task.is_done());
        task.status_receiver_clone()
    };
    gate.notify_one();
    tokio::time::timeout(Duration::from_secs(2), status.changed())
        .await
        .unwrap()
        .unwrap();
    let tasks = tasks.read().await;
    let task = tasks.iter().find(|task| task.name() == "gated").unwrap();
    assert_eq!(task.tool_result().unwrap().text_content(), "completed");
}

#[tokio::test]
async fn failed_script_cancels_its_background_call() {
    let (toolset, tasks) = toolset(Arc::default());
    let result = js(&toolset, "await tools.gated(); throw new Error('failed');").await;
    assert_eq!(result.is_error, Some(true));
    assert!(result.text_content().contains("failed"));
    let mut status = {
        let tasks = tasks.read().await;
        let task = tasks.iter().find(|task| task.name() == "gated").unwrap();
        task.status_receiver_clone()
    };
    let failed = tokio::time::timeout(
        Duration::from_secs(2),
        status.wait_for(|state| matches!(state, TaskStatus::Failed(_))),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(matches!(&*failed, TaskStatus::Failed(ToolError::Cancel)));
}
