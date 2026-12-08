use std::sync::Arc;

use agentik_core::tools::{ToolContext, ToolError, ToolFunction, ToolRegistration, ToolResult};
use agentik_proc::tool;
use async_trait::async_trait;
use serde_json::{Value, json};

use crate::vm::{Limits, Shell};

const NAME: &str = "js";

#[tool(
    name = "js",
    description = "Call session tools through JavaScript. Use Object.keys(tools) to list \
                   names, toolDefinitions() for descriptions and input schemas, and \
                   await tools[name](input) to call a tool. Use console.log to return output. \
                   Background tools return a task reference. Retrieve completed output with \
                   await tools.view_task_results({task: number})."
)]
struct JsInput {
    #[desc = "JavaScript async function body. Top-level await is supported."]
    code: String,
}

struct JsTool;

pub fn registration() -> ToolRegistration {
    ToolRegistration::from(JsTool).as_script_entrypoint()
}

#[async_trait]
impl ToolFunction for JsTool {
    type Input = JsInput;

    async fn run(&self, _input: JsInput) -> Result<ToolResult, ToolError> {
        Err(execution_error("js requires a session toolset"))
    }

    async fn execute_with_context(
        &self,
        input: Value,
        ctx: &ToolContext,
    ) -> Result<ToolResult, ToolError> {
        let JsInput { code } = serde_json::from_value(input)?;
        let invoker = ctx
            .invoker
            .as_ref()
            .ok_or_else(|| execution_error("js requires a session toolset"))?
            .child_scope();
        let cancel = invoker.cancellation_token();
        let cancel_on_error = cancel.clone().drop_guard();
        let definitions: Vec<_> = invoker
            .definitions()
            .into_iter()
            .filter(|definition| definition.name != NAME)
            .collect();
        let catalog = serde_json::to_string(&definitions)?;
        let catalog_literal = serde_json::to_string(&catalog)?;
        let source = format!(
            r#"
            const definitions = JSON.parse({catalog_literal});
            const toolDefinitions = () => JSON.parse({catalog_literal});
            const tools = Object.freeze(Object.fromEntries(definitions.map(
                ({{ name }}) => [name, (input = {{}}) => __callTool(name, input)]
            )));
            {{
            {code}
            }}
            "#
        );

        let shell = Shell::new(Limits::default())
            .await
            .map_err(execution_error)?;
        shell
            .register_async(
                "__callTool",
                Arc::new(move |args| {
                    let invoker = invoker.clone();
                    Box::pin(async move {
                        let mut args = args.into_iter();
                        let name = match args.next().flatten() {
                            Some(Value::String(name)) if name != NAME => name,
                            _ => return Err("expected a registered tool other than js".to_owned()),
                        };
                        let input = args.next().flatten().unwrap_or_else(|| json!({}));
                        let result = invoker
                            .invoke(name, input)
                            .await
                            .map_err(|error| error.to_string())?;
                        if result.is_error == Some(true) {
                            return Err(result.text_content());
                        }
                        serde_json::to_value(result.content).map_err(|error| error.to_string())
                    })
                }),
            )
            .await
            .map_err(execution_error)?;
        let outcome = shell
            .run(&source, Some(cancel))
            .await
            .map_err(execution_error)?;
        cancel_on_error.disarm();
        Ok(ToolResult::success(outcome.stdout))
    }
}

fn execution_error(error: impl ToString) -> ToolError {
    ToolError::ExecutionFailed {
        source: error.to_string().into(),
    }
}
