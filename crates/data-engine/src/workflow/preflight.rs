//! Check the static contracts of an authored flow without executing it.

use std::collections::BTreeMap;

use dag_core::value::PortType;

use super::{FlowGraph, SourceSpec, WireOp, dataflow::Dataflow};
use crate::data_engine::channel_ports;
use crate::error::{Error, Result};
use crate::node_registry::NodeRegistry;

pub(crate) fn validate(flow: &FlowGraph, registry: &NodeRegistry) -> Result<()> {
    Dataflow::<()>::new(flow).map_err(Error::Custom)?;
    let layouts: BTreeMap<_, _> = flow
        .processes()
        .iter()
        .filter_map(|process| {
            let ports = if process.kind == "channel" {
                channel_ports(Some(&process.spec)).ok()
            } else {
                registry
                    .get_node_ports_for_spec(&process.kind, process.spec.clone())
                    .ok()
            };
            ports.map(|ports| (process.id.as_str(), ports))
        })
        .collect();
    for wire in flow.wires() {
        let from = if let Some(source) = flow.source(&wire.from) {
            match &source.spec {
                SourceSpec::Glob { .. } => PortType::File,
                _ => PortType::Channel,
            }
        } else {
            layouts
                .get(wire.from.as_str())
                .and_then(|ports| ports.output_port(wire.from_port))
                .map_or(PortType::Any, |port| port.data_type)
        };
        let actual = match (wire.op, from) {
            (WireOp::Collect, PortType::File | PortType::FileSet) => PortType::FileSet,
            (WireOp::Collect, PortType::Any) => PortType::Any,
            (WireOp::Collect, _) => PortType::Channel,
            (WireOp::Direct, from) => from,
        };
        let Some(expected) = layouts
            .get(wire.to.as_str())
            .and_then(|ports| ports.input_type(wire.to_port))
        else {
            continue;
        };
        // The runner accepts paths carried by channels on file inputs, and
        // exposes file references as path strings on channel inputs.
        let coerces = matches!(
            (actual, expected),
            (PortType::Channel, PortType::File | PortType::FileSet)
                | (PortType::File | PortType::FileSet, PortType::Channel)
        );
        if !expected.accepts(actual) && !coerces {
            return Err(Error::Custom(format!(
                "flow preflight: wire `{}:{} -> {}:{}` ({}) delivers {actual}, but the destination expects {expected}",
                wire.from, wire.from_port, wire.to, wire.to_port, wire.op
            )));
        }
    }
    Ok(())
}
