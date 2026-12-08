use agentik_core::tools::{ToolError, ToolFunction};
use agentik_proc::tool;
use agentik_sdk::types::ToolResult;
use async_trait::async_trait;
use data_engine::workflow::FlowGraph;
use serde_json::json;

#[tool(
    name = "flow_schema",
    description = "Return the JSON Schema for an authored flow accepted by run_flow. Includes source variants, processes, wire operators, and error strategy. Use get_node_spec and get_node_ports for the config and typed ports of individual node kinds."
)]
pub struct FlowSchemaInput {}

pub struct FlowSchemaTool;

#[async_trait]
impl ToolFunction for FlowSchemaTool {
    type Input = FlowSchemaInput;

    async fn run(&self, _input: Self::Input) -> Result<ToolResult, ToolError> {
        Ok(ToolResult::success_json(json!(schemars::schema_for!(
            FlowGraph
        ))))
    }
}
