use std::collections::BTreeMap;

use chrono::{SecondsFormat, Utc};
use dag_core::dag::history::{DagHistory, FlowRef, FlowVersion};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::actor::{AgentEngineActor, flow_content_hash};
use crate::data_engine::DataEngine;
use crate::error::{Error, Result};

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum FlowVersionAction {
    /// Save the current flow as an immutable version.
    Commit { message: String },
    /// List this agent's versions newest first.
    List {
        limit: Option<u32>,
        offset: Option<u32>,
    },
    /// Return one saved version and its graph.
    Show { id: String },
    /// Compare a saved version to another version or the current graph.
    Diff { id: String, to: Option<String> },
    /// Replace this agent's current graph with a saved version.
    Restore { id: String },
    /// List named workspaces and the active ref.
    Refs,
    /// Create a ref, empty by default or seeded from a saved version of the active ref.
    Branch { name: String, from: Option<String> },
    /// Switch to a different ref and load its working graph.
    Switch { name: String },
}

pub(super) async fn execute(
    engine: &DataEngine,
    agent_id: &str,
    workspace_id: &str,
    active_ref: &str,
    action: FlowVersionAction,
) -> Result<Value> {
    let history = engine.history().ok_or_else(|| {
        Error::Custom("DAG history is disabled; enable it to manage flow versions".into())
    })?;
    let current = || engine.flow.read().expect("flow lock").clone();

    match action {
        FlowVersionAction::Commit { message } => {
            let message = message.trim();
            if message.is_empty() {
                return Err(Error::Custom("a commit message is required".into()));
            }
            let flow = current();
            let version = FlowVersion {
                id: uuid::Uuid::new_v4().to_string(),
                message: message.to_owned(),
                created_at: Utc::now().to_rfc3339_opts(SecondsFormat::Nanos, true),
                content_hash: flow_content_hash(&flow),
            };
            let encoded = serde_json::to_string(&flow).map_err(json_error)?;
            history
                .store_flow_version(workspace_id, &version, &encoded)
                .await?;
            Ok(json!({ "version": version }))
        }
        FlowVersionAction::List { limit, offset } => {
            let limit = limit.unwrap_or(20).clamp(1, 100);
            let offset = offset.unwrap_or_default();
            let mut versions = history
                .list_flow_versions(workspace_id, limit + 1, offset)
                .await?;
            let next_offset = offset
                .checked_add(limit)
                .filter(|_| versions.len() > limit as usize);
            versions.truncate(limit as usize);
            Ok(json!({ "versions": versions, "next_offset": next_offset }))
        }
        FlowVersionAction::Show { id } => {
            let (version, flow) = load(history, workspace_id, &id).await?;
            Ok(json!({ "version": version, "graph": flow }))
        }
        FlowVersionAction::Diff { id, to } => {
            let (_, before) = load(history, workspace_id, &id).await?;
            let after = match &to {
                Some(target) => load(history, workspace_id, target).await?.1,
                None => serde_json::to_value(current()).map_err(json_error)?,
            };
            Ok(json!({
                "from": id,
                "to": to.as_deref().unwrap_or("current"),
                "changes": {
                    "sources": diff(&before["sources"], &after["sources"]),
                    "processes": diff(&before["processes"], &after["processes"]),
                    "wires": diff(&before["wires"], &after["wires"]),
                },
            }))
        }
        FlowVersionAction::Restore { id } => {
            let (version, flow) = load(history, workspace_id, &id).await?;
            let flow = serde_json::from_value(flow).map_err(json_error)?;
            AgentEngineActor::install_flow(engine, workspace_id, flow).await?;
            Ok(json!({ "restored": true, "version": version }))
        }
        FlowVersionAction::Refs => {
            let mut refs = vec!["main".to_owned()];
            refs.extend(history.list_flow_refs(agent_id).await?);
            Ok(json!({ "active": active_ref, "refs": refs }))
        }
        FlowVersionAction::Branch { name, from } => {
            if name == "main" || name.is_empty() || name.chars().any(char::is_control) {
                return Err(Error::Custom("expected a new, nonempty ref name".into()));
            }
            let graph = match from {
                Some(id) => load(history, workspace_id, &id).await?.1,
                None => {
                    serde_json::to_value(crate::workflow::FlowGraph::empty()).map_err(json_error)?
                }
            };
            history
                .create_flow_ref(
                    agent_id,
                    &FlowRef {
                        name: name.clone(),
                        workspace_id: format!("flow-ref:{}", uuid::Uuid::new_v4()),
                        seed_graph: graph.to_string(),
                    },
                )
                .await?;
            Ok(json!({ "created": name, "active": active_ref }))
        }
        FlowVersionAction::Switch { .. } => unreachable!("the actor switches workspaces"),
    }
}

async fn load(history: &DagHistory, agent_id: &str, id: &str) -> Result<(FlowVersion, Value)> {
    let (version, graph) = history
        .get_flow_version(agent_id, id)
        .await?
        .ok_or_else(|| Error::Custom(format!("DAG version '{id}' was not found")))?;
    Ok((version, serde_json::from_str(&graph).map_err(json_error)?))
}

fn diff(before: &Value, after: &Value) -> Value {
    fn index(value: &Value) -> BTreeMap<String, &Value> {
        value
            .as_array()
            .into_iter()
            .flatten()
            .map(|item| {
                let key = match item.get("id").and_then(Value::as_str) {
                    Some(id) => id.to_owned(),
                    None => item.to_string(),
                };
                (key, item)
            })
            .collect()
    }
    let before = index(before);
    let after = index(after);
    let added: Vec<_> = after
        .iter()
        .filter(|(id, _)| !before.contains_key(*id))
        .map(|(_, item)| item)
        .collect();
    let removed: Vec<_> = before
        .iter()
        .filter(|(id, _)| !after.contains_key(*id))
        .map(|(_, item)| item)
        .collect();
    let modified: Vec<_> = before
        .iter()
        .filter_map(|(id, old)| {
            let new = after.get(id)?;
            (old != new).then(|| json!({ "id": id, "before": old, "after": new }))
        })
        .collect();
    json!({ "added": added, "removed": removed, "modified": modified })
}

fn json_error(error: serde_json::Error) -> Error {
    Error::Custom(format!("invalid flow version graph: {error}"))
}

/// Save an execution snapshot only when this graph has no saved version yet.
pub(super) async fn snapshot(
    history: &DagHistory,
    workspace_id: &str,
    flow: &crate::workflow::FlowGraph,
    hash: &str,
) -> Result<String> {
    if let Some(id) = history.find_flow_snapshot(workspace_id, hash).await? {
        return Ok(id);
    }
    let version = FlowVersion {
        id: uuid::Uuid::new_v4().to_string(),
        message: "Execution snapshot".into(),
        created_at: Utc::now().to_rfc3339_opts(SecondsFormat::Nanos, true),
        content_hash: hash.to_owned(),
    };
    let json = serde_json::to_string(flow).map_err(json_error)?;
    history
        .store_flow_version(workspace_id, &version, &json)
        .await?;
    Ok(version.id)
}
