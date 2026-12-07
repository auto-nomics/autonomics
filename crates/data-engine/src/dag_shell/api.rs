//! Graph operations made available to a JavaScript edit.

use std::sync::Arc;

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Map, Value, json};

use super::{DagShellError, DagShellSnapshot, GraphEditOp, MAX_API_OPERATIONS, ScriptState, error};
use crate::node_registry::registry::NodeRegistry;

pub(super) const HOST_FUNCTIONS: &[&str] = &[
    "node",
    "process",
    "output",
    "bind_inputs",
    "from_path",
    "from_file_pairs",
    "from_list",
    "channel_value",
    "collect_edge",
    "update_node",
    "remove_node",
    "edge",
    "remove_edge",
    "commit",
    "has_node",
    "node_info",
    "node_kinds",
    "node_spec",
    "node_ports",
    "node_ports_for_spec",
    "graph_summary",
    "dot",
];

type Result<T> = std::result::Result<T, DagShellError>;

pub(super) struct GraphApi {
    pub state: ScriptState,
    pub failure: Option<DagShellError>,
    pub snapshot: DagShellSnapshot,
    pub registry: Arc<NodeRegistry>,
}

#[derive(Serialize, Deserialize)]
struct Output {
    producer: String,
    port: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    label: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProcessOptions {
    #[serde(default)]
    inputs: Vec<Output>,
}

impl GraphApi {
    pub fn call(&mut self, name: &str, args: Vec<Option<Value>>) -> Result<Value> {
        if let Some(error) = &self.failure {
            return Err(error.clone());
        }
        let mut args: Vec<_> = args
            .into_iter()
            .map(|arg| arg.unwrap_or(Value::Null))
            .collect();
        let result = super::validate_json(&Value::Array(args.clone()))
            .and_then(|()| self.charge(1))
            .and_then(|()| self.dispatch(name, &mut args));
        if let Err(error) = &result {
            self.failure = Some(error.clone());
        }
        result
    }

    fn charge(&mut self, count: usize) -> Result<()> {
        self.state.api_operations += count;
        if self.state.api_operations > MAX_API_OPERATIONS {
            return Err(error(
                "limit_exceeded",
                "DAG Shell API limit exceeded",
                None,
                None,
            ));
        }
        Ok(())
    }

    fn stage(&mut self, operations: Vec<GraphEditOp>) -> Result<()> {
        if self.state.committed {
            return Err(runtime_error(
                "commit() was already called; graph operations cannot be staged afterward",
            ));
        }
        self.charge(operations.len().saturating_sub(1))?;
        self.state.operations.extend(operations);
        Ok(())
    }

    fn dispatch(&mut self, name: &str, args: &mut Vec<Value>) -> Result<Value> {
        match name {
            "process" => {
                let options: Option<ProcessOptions> = options(args, 3)?;
                let (id, kind, spec): (String, String, Value) = decode(args)?;
                let inputs = options.map_or_else(Vec::new, |options| options.inputs);
                let output = self.output(&id, &kind, &spec)?;
                let edges = self.bind(&id, &kind, &spec, inputs)?;
                let mut operations = vec![GraphEditOp::AddNode { id, kind, spec }];
                operations.extend(edges);
                self.stage(operations)?;
                Ok(output)
            }
            "bind_inputs" => {
                let (id, inputs): (String, Vec<Output>) = decode(args)?;
                let (kind, spec) = self.definition(&id)?;
                if is_source(&kind, &spec) {
                    return Err(runtime_error("cannot bind inputs to a channel source"));
                }
                let mut incoming: Vec<(String, u8, u8)> = self
                    .snapshot
                    .edges
                    .iter()
                    .filter(|edge| edge.get("to").and_then(Value::as_str) == Some(id.as_str()))
                    .filter_map(|edge| {
                        Some((
                            edge.get("from")?.as_str()?.to_owned(),
                            u8::try_from(edge.get("from_port")?.as_u64()?).ok()?,
                            u8::try_from(edge.get("to_port")?.as_u64()?).ok()?,
                        ))
                    })
                    .collect();
                for operation in &self.state.operations {
                    match operation {
                        GraphEditOp::RemoveNode { id: node, .. } if node == &id => incoming.clear(),
                        GraphEditOp::RemoveNode {
                            id: node,
                            cascade: true,
                        } => {
                            incoming.retain(|(from, ..)| from != node);
                        }
                        GraphEditOp::AddEdge {
                            from,
                            from_port,
                            to,
                            to_port,
                        }
                        | GraphEditOp::AddCollectEdge {
                            from,
                            from_port,
                            to,
                            to_port,
                        } if to == &id => incoming.push((from.clone(), *from_port, *to_port)),
                        GraphEditOp::RemoveEdge {
                            from,
                            from_port,
                            to,
                            to_port,
                        } if to == &id => {
                            incoming.retain(|edge| edge != &(from.clone(), *from_port, *to_port))
                        }
                        _ => {}
                    }
                }
                let mut operations: Vec<_> = incoming
                    .into_iter()
                    .map(|(from, from_port, to_port)| GraphEditOp::RemoveEdge {
                        from,
                        from_port,
                        to: id.clone(),
                        to_port,
                    })
                    .collect();
                operations.extend(self.bind(&id, &kind, &spec, inputs)?);
                self.stage(operations)?;
                Ok(Value::Null)
            }
            "node" => {
                let (id, kind, spec) = decode(args)?;
                self.stage(vec![GraphEditOp::AddNode { id, kind, spec }])?;
                Ok(Value::Null)
            }
            "output" => {
                let (id,): (String,) = decode(args)?;
                let (kind, spec) = self.definition(&id)?;
                self.output(&id, &kind, &spec)
            }
            "from_path" | "from_file_pairs" | "from_list" | "channel_value" => {
                let settings: Option<Map<String, Value>> =
                    if matches!(name, "from_path" | "from_file_pairs") {
                        options(args, 2)?
                    } else {
                        None
                    };
                let (id, value): (String, Value) = decode(args)?;
                let mut spec = match name {
                    "from_path" => json!({"type":"glob", "pattern":value}),
                    "from_file_pairs" => json!({"type":"file_pairs", "pattern":value}),
                    "from_list" => json!({"type":"items", "values":value}),
                    _ => json!({"type":"value", "value":value}),
                };
                for (key, value) in settings.into_iter().flatten() {
                    let key = match key.as_str() {
                        "hidden" | "checkIfExists" | "glob" if value.is_boolean() => key,
                        "maxDepth"
                            if value.is_null()
                                || value.as_i64().is_some_and(|n| i32::try_from(n).is_ok()) =>
                        {
                            key
                        }
                        "type"
                            if value
                                .as_str()
                                .is_some_and(|kind| ["file", "dir", "any"].contains(&kind)) =>
                        {
                            "pathType".into()
                        }
                        "flat" if name == "from_file_pairs" && value.is_boolean() => key,
                        "size"
                            if name == "from_file_pairs"
                                && (value.is_null() || value.as_i64().is_some()) =>
                        {
                            key
                        }
                        "grouping"
                            if name == "from_file_pairs"
                                && (value.is_null()
                                    || value.get("__dag_shell_function__").is_some()) =>
                        {
                            key
                        }
                        _ => return Err(runtime_error(format!("invalid {name} option '{key}'"))),
                    };
                    spec[key] = value;
                }
                let output = self.output(&id, "__channel_source", &spec)?;
                self.stage(vec![GraphEditOp::AddNode {
                    id,
                    kind: "__channel_source".into(),
                    spec,
                }])?;
                Ok(output)
            }
            "update_node" => {
                let (id, spec) = decode(args)?;
                self.stage(vec![GraphEditOp::UpdateNode { id, spec }])?;
                Ok(Value::Null)
            }
            "remove_node" => {
                let cascade = options(args, 1)?.unwrap_or(true);
                let (id,) = decode(args)?;
                self.stage(vec![GraphEditOp::RemoveNode { id, cascade }])?;
                Ok(Value::Null)
            }
            "edge" | "remove_edge" | "collect_edge" => {
                let (from, from_port, to, to_port) = decode(args)?;
                let operation = match name {
                    "edge" => GraphEditOp::AddEdge {
                        from,
                        from_port,
                        to,
                        to_port,
                    },
                    "remove_edge" => GraphEditOp::RemoveEdge {
                        from,
                        from_port,
                        to,
                        to_port,
                    },
                    _ => GraphEditOp::AddCollectEdge {
                        from,
                        from_port,
                        to,
                        to_port,
                    },
                };
                self.stage(vec![operation])?;
                Ok(Value::Null)
            }
            "commit" => {
                no_args(args)?;
                self.state.committed = true;
                Ok(Value::Null)
            }
            "has_node" => {
                let (id,): (String,) = decode(args)?;
                Ok(json!(self.snapshot.node(&id).is_some()))
            }
            "node_info" => {
                let (id,): (String,) = decode(args)?;
                let node = self
                    .snapshot
                    .node(&id)
                    .ok_or_else(|| runtime_error(format!("unknown node `{id}`")))?;
                Ok(json!({"id": id, "kind": node.kind, "spec": node.spec, "ports": node.ports}))
            }
            "node_spec" => {
                let (kind,): (String,) = decode(args)?;
                encode(self.registry.get_node_spec(&kind).map_err(runtime_error)?)
            }
            "node_ports" => {
                let (kind,): (String,) = decode(args)?;
                encode(self.registry.get_node_ports(&kind).map_err(runtime_error)?)
            }
            "node_ports_for_spec" => {
                let (kind, spec): (String, Value) = decode(args)?;
                encode(
                    self.registry
                        .get_node_ports_for_spec(&kind, spec)
                        .map_err(runtime_error)?,
                )
            }
            "node_kinds" | "graph_summary" | "dot" => {
                no_args(args)?;
                Ok(match name {
                    "node_kinds" => json!(self.snapshot.node_kinds()),
                    "graph_summary" => self.snapshot.summary(),
                    _ => json!(self.snapshot.dot()),
                })
            }
            _ => Err(runtime_error(format!("unknown host function '{name}'"))),
        }
    }

    fn definition(&self, id: &str) -> Result<(String, Value)> {
        let mut node = self
            .snapshot
            .node(id)
            .map(|node| (node.kind.clone(), node.spec.clone().unwrap_or_default()));
        for operation in &self.state.operations {
            match operation {
                GraphEditOp::AddNode {
                    id: name,
                    kind,
                    spec,
                } if name == id => node = Some((kind.clone(), spec.clone())),
                GraphEditOp::UpdateNode { id: name, spec } if name == id => {
                    if let Some((_, current)) = &mut node {
                        *current = spec.clone();
                    }
                }
                GraphEditOp::RemoveNode { id: name, .. } if name == id => node = None,
                _ => {}
            }
        }
        node.ok_or_else(|| runtime_error(format!("unknown process or source `{id}`")))
    }

    fn output(&self, id: &str, kind: &str, spec: &Value) -> Result<Value> {
        let ports = if kind == "channel"
            && spec.get("operator").and_then(Value::as_str) == Some("branch")
        {
            let branches = spec
                .get("branches")
                .and_then(Value::as_array)
                .ok_or_else(|| runtime_error("branch requires named outputs"))?;
            branches
                .iter()
                .enumerate()
                .map(|(index, branch)| {
                    let port = u8::try_from(index).map_err(runtime_error)?;
                    let label = branch
                        .get("name")
                        .and_then(Value::as_str)
                        .ok_or_else(|| runtime_error("branch output requires a name"))?;
                    Ok((port, Some(label.to_owned())))
                })
                .collect::<Result<Vec<_>>>()?
        } else if kind == "channel" || is_source(kind, spec) {
            vec![(0, None)]
        } else {
            self.registry
                .get_node_ports_for_spec(kind, spec.clone())
                .map_err(runtime_error)?
                .output_ports()
                .iter()
                .map(|port| (port.index, port.label.clone()))
                .collect()
        };
        let channel = |port, label| Output {
            producer: id.to_owned(),
            port,
            label,
        };
        match ports.as_slice() {
            [] => Ok(Value::Null),
            [(port, label)] => encode(channel(*port, label.clone())),
            _ => {
                let mut named = Map::new();
                for (index, (port, label)) in ports.into_iter().enumerate() {
                    let output = encode(channel(port, label.clone()))?;
                    named.insert(index.to_string(), output.clone());
                    if let Some(label) = label {
                        named.insert(label, output);
                    }
                }
                Ok(Value::Object(named))
            }
        }
    }

    fn bind(
        &self,
        id: &str,
        kind: &str,
        spec: &Value,
        inputs: Vec<Output>,
    ) -> Result<Vec<GraphEditOp>> {
        if inputs.len() > 256 {
            return Err(error(
                "limit_exceeded",
                "too many process inputs",
                None,
                None,
            ));
        }
        if inputs.is_empty() {
            return Ok(Vec::new());
        }
        let mut ports = if kind == "channel" {
            (0..inputs.len()).map(|index| index as u8).collect()
        } else {
            let layout = self
                .registry
                .get_node_ports_for_spec(kind, spec.clone())
                .map_err(runtime_error)?;
            let mut ports: Vec<_> = layout.input_ports().iter().map(|port| port.index).collect();
            if !layout.is_fixed_input() {
                for index in 0..=u8::MAX {
                    if ports.len() >= inputs.len() {
                        break;
                    }
                    if !ports.contains(&index) {
                        ports.push(index);
                    }
                }
            } else if ports.is_empty() && inputs.len() == 1 && spec.to_string().contains("{{item") {
                ports.push(0);
            }
            ports
        };
        if inputs.len() > ports.len() {
            return Err(runtime_error(format!(
                "process `{id}` has {} declared inputs but received {} channels",
                ports.len(),
                inputs.len()
            )));
        }
        Ok(inputs
            .into_iter()
            .zip(ports.drain(..))
            .map(|(input, to_port)| GraphEditOp::AddEdge {
                from: input.producer,
                from_port: input.port,
                to: id.to_owned(),
                to_port,
            })
            .collect())
    }
}

fn is_source(kind: &str, spec: &Value) -> bool {
    kind == "__channel_source" || (kind == "channel" && spec.get("type").is_some())
}

fn encode(value: impl Serialize) -> Result<Value> {
    serde_json::to_value(value).map_err(runtime_error)
}

fn decode<T: DeserializeOwned>(args: &[Value]) -> Result<T> {
    T::deserialize(serde_json::Value::Array(args.to_vec())).map_err(runtime_error)
}

fn options<T: DeserializeOwned>(args: &mut Vec<Value>, required: usize) -> Result<Option<T>> {
    if args.len() == required + 1 {
        serde_json::from_value(args.pop().unwrap()).map_err(runtime_error)
    } else {
        Ok(None)
    }
}

fn no_args(args: &[Value]) -> Result<()> {
    if args.is_empty() {
        Ok(())
    } else {
        Err(runtime_error("expected no arguments"))
    }
}

fn runtime_error(error_value: impl std::fmt::Display) -> DagShellError {
    error("runtime_error", error_value.to_string(), None, None)
}
