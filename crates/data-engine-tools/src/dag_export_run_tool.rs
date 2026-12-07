use std::sync::Arc;

use agentik_core::tools::{ToolError, ToolFunction};
use agentik_proc::tool;
use agentik_sdk::types::ToolResult;
use async_trait::async_trait;
use data_engine::runtime::DataEngineClient;

use crate::ExecError;

#[tool(
    name = "dag_export_run",
    description = "Export an audited DAG run by its run ID from dag_runs_log as PROV-JSON and RO-Crate 1.1 metadata. Specify a mounted out_dir URI such as local:///exports. Files are written in a subdirectory named after the run ID. Output artifacts are referenced at their original paths."
)]
pub struct DagExportRunInput {
    pub run_id: String,
    pub out_dir: String,
}

pub struct DagExportRunTool(pub Arc<DataEngineClient>);

#[async_trait]
impl ToolFunction for DagExportRunTool {
    type Input = DagExportRunInput;

    async fn run(&self, input: Self::Input) -> Result<ToolResult, ToolError> {
        self.0
            .export_flow_run(input.run_id, input.out_dir)
            .await
            .map(ToolResult::success_json)
            .map_err(|error| ExecError::from(error).into())
    }
}
