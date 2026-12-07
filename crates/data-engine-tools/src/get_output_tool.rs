use std::sync::Arc;

use agentik_core::tools::{ToolError, ToolFunction};
use agentik_proc::tool;
use agentik_sdk::types::ToolResult;
use async_trait::async_trait;
use data_engine::{NodeValue, runtime::DataEngineClient};
use serde_json::{Value, json};

use crate::ExecError;

#[tool(
    name = "get_output",
    description = "Read a page of values from an output port of the current DAG's latest completed run. Use a process name or, when it produced multiple instances, the instance ID from dag_runs_log. Tables return row objects, channels return items, and files return references. Rerun the current graph if its live outputs are unavailable."
)]
pub struct GetOutputInput {
    pub id: String,
    pub port: Option<u8>,
    pub offset: Option<usize>,
    pub limit: Option<usize>,
}

pub struct GetOutputTool(pub Arc<DataEngineClient>);

#[async_trait]
impl ToolFunction for GetOutputTool {
    type Input = GetOutputInput;

    async fn run(&self, input: Self::Input) -> Result<ToolResult, ToolError> {
        let port = input.port.unwrap_or(0);
        let offset = input.offset.unwrap_or(0);
        let limit = input.limit.unwrap_or(50).clamp(1, 500);
        let (id, value) = self
            .0
            .get_output(input.id, port)
            .await
            .map_err(ExecError::from)?;
        let page = |values: &[Value]| {
            values
                .iter()
                .skip(offset)
                .take(limit + 1)
                .cloned()
                .collect::<Vec<_>>()
        };
        let (kind, mut items) = match value {
            NodeValue::DataFrame(frame) => {
                let batches = frame
                    .limit(offset, Some(limit + 1))
                    .map_err(output_error)?
                    .collect()
                    .await
                    .map_err(output_error)?;
                let mut writer: arrow::json::ArrayWriter<_> = arrow::json::WriterBuilder::new()
                    .with_explicit_nulls(true)
                    .build(Vec::new());
                writer
                    .write_batches(&batches.iter().collect::<Vec<_>>())
                    .map_err(output_error)?;
                writer.finish().map_err(output_error)?;
                (
                    "table",
                    serde_json::from_slice(&writer.into_inner()).map_err(output_error)?,
                )
            }
            NodeValue::File(file) => ("file", page(&[json!(file)])),
            NodeValue::FileSet(files) => (
                "files",
                files
                    .iter()
                    .skip(offset)
                    .take(limit + 1)
                    .map(|file| json!(file))
                    .collect(),
            ),
            NodeValue::Channel(channel) => ("channel", page(&channel.items)),
            NodeValue::Structured(value) => ("channel", page(&[json!(value)])),
        };
        let next_offset = (items.len() > limit).then(|| offset.saturating_add(limit));
        items.truncate(limit);
        Ok(ToolResult::success_json(json!({
            "id": id, "port": port, "kind": kind, "items": items, "next_offset": next_offset,
        })))
    }
}

fn output_error(error: impl std::fmt::Display) -> ToolError {
    ExecError::Format(error.to_string()).into()
}
