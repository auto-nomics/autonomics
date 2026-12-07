//! Evaluate persisted JavaScript channel functions with typed file references.

use std::time::Duration;

use agentik_shell::vm::{Limits, eval_sync};
use dag_core::dag::execution::ChannelTransportValue as Transport;
use dag_core::value::{ChannelValue, FileRef, NodeValue};
use serde_json::{Value, json};

use super::{
    DEFAULT_TIMEOUT_MS, MAX_ARRAY_SIZE, MAX_EXPRESSION_DEPTH, MAX_MAP_SIZE,
    execution::{check_source, validate_json},
};

const FILE_SLOT: &str = "__dag_file__";

pub(crate) fn run_channel_function(
    function: &Value,
    input: Option<&NodeValue>,
    second_input: Option<&NodeValue>,
) -> Result<NodeValue, String> {
    let descriptor = function
        .get("__dag_shell_function__")
        .ok_or("invalid channel function")?;
    let source = descriptor
        .get("source")
        .and_then(Value::as_str)
        .ok_or("missing channel function source")?;
    check_source(source).map_err(|error| error.message)?;
    let captures = descriptor
        .get("captures")
        .filter(|value| value.is_object())
        .ok_or("missing channel function captures")?;
    validate_json(captures).map_err(|error| error.message)?;

    let mut files = Vec::new();
    let inputs: Vec<_> = input.into_iter().chain(second_input).collect();
    let args = inputs
        .iter()
        .map(|value| to_js(value, &mut files))
        .collect::<Result<Vec<_>, _>>()?;
    let file_sets: Vec<_> = inputs
        .iter()
        .map(|value| matches!(value, NodeValue::FileSet(_)))
        .collect();
    let args_literal = json!(Value::Array(args).to_string());
    let captures_literal = json!(captures.to_string());
    let script = format!(
        r#"
        (() => {{
            const captures = JSON.parse({captures_literal});
            const args = JSON.parse({args_literal});
            const fileSets = {file_sets};
            const result = ({source}
            )(...args);
            if (result instanceof Promise) throw new TypeError("channel functions must return synchronously");
            return {{
                result,
                emptyFileSet: args.some((arg, index) =>
                    fileSets[index] && arg === result && arg.length === 0)
            }};
        }})()
    "#,
        file_sets = json!(file_sets)
    );
    let output = eval_sync(
        &script,
        &Limits {
            timeout: Duration::from_millis(DEFAULT_TIMEOUT_MS),
            ..Limits::default()
        },
        &[],
        |_, _| unreachable!("channel functions have no host functions"),
    )
    .map_err(|error| format!("channel function: {error}"))?
    .ok_or("missing channel result")?;
    validate_json(&output).map_err(|error| error.message)?;
    if output.get("emptyFileSet").and_then(Value::as_bool) == Some(true) {
        return Ok(NodeValue::FileSet(Vec::new()));
    }

    let value = output.get("result").cloned().unwrap_or_default();
    let transport = from_js(value.clone(), &files)?;
    match transport {
        Transport::File(file) => Ok(NodeValue::File(file)),
        Transport::List(items)
            if !items.is_empty() && items.iter().all(|item| matches!(item, Transport::File(_))) =>
        {
            Ok(NodeValue::FileSet(
                items
                    .into_iter()
                    .filter_map(|item| match item {
                        Transport::File(file) => Some(file),
                        _ => None,
                    })
                    .collect(),
            ))
        }
        structured if !structured.artifacts().is_empty() => Ok(NodeValue::Structured(structured)),
        _ => Ok(NodeValue::Channel(ChannelValue { items: vec![value] })),
    }
}

fn to_js(value: &NodeValue, files: &mut Vec<FileRef>) -> Result<Value, String> {
    match value {
        NodeValue::File(file) => Ok(file_ref(file, files)),
        NodeValue::FileSet(items) if items.len() <= MAX_ARRAY_SIZE => Ok(Value::Array(
            items.iter().map(|file| file_ref(file, files)).collect(),
        )),
        NodeValue::FileSet(_) => Err("file set exceeds channel function list limit".into()),
        NodeValue::Channel(channel) if channel.items.len() == 1 => Ok(channel.items[0].clone()),
        NodeValue::Channel(channel) => Ok(json!(channel.items)),
        NodeValue::Structured(value) => {
            value.validate(MAX_EXPRESSION_DEPTH, MAX_MAP_SIZE)?;
            Ok(transport_to_js(value, files))
        }
        NodeValue::DataFrame(_) => Err("unsupported channel function input type".into()),
    }
}

fn file_ref(file: &FileRef, files: &mut Vec<FileRef>) -> Value {
    let slot = files.len();
    files.push(file.clone());
    let path = std::path::Path::new(&file.path);
    json!({
        (FILE_SLOT): slot,
        "path": file.path,
        "name": path.file_name().and_then(|part| part.to_str()),
        "stem": path.file_stem().and_then(|part| part.to_str()),
        "suffix": path.extension().map(|part| format!(".{}", part.to_string_lossy())).unwrap_or_default(),
        "parent": path.parent().and_then(|part| part.to_str()),
    })
}

fn transport_to_js(value: &Transport, files: &mut Vec<FileRef>) -> Value {
    match value {
        Transport::Json(value) => value.clone(),
        Transport::File(file) | Transport::Arrow(file) => file_ref(file, files),
        Transport::List(items) | Transport::Tuple(items) => Value::Array(
            items
                .iter()
                .map(|item| transport_to_js(item, files))
                .collect(),
        ),
        Transport::Map(fields) => Value::Object(
            fields
                .iter()
                .map(|(key, item)| (key.clone(), transport_to_js(item, files)))
                .collect(),
        ),
    }
}

fn from_js(value: Value, files: &[FileRef]) -> Result<Transport, String> {
    match value {
        Value::Object(fields) if fields.contains_key(FILE_SLOT) => {
            let file = fields
                .get(FILE_SLOT)
                .and_then(Value::as_u64)
                .and_then(|slot| usize::try_from(slot).ok())
                .and_then(|slot| files.get(slot))
                .ok_or("unknown file reference in channel result")?;
            Ok(Transport::File(file.clone()))
        }
        Value::Array(items) => items
            .into_iter()
            .map(|item| from_js(item, files))
            .collect::<Result<_, _>>()
            .map(Transport::List),
        Value::Object(fields) => fields
            .into_iter()
            .map(|(key, item)| from_js(item, files).map(|value| (key, value)))
            .collect::<Result<_, _>>()
            .map(Transport::Map),
        value => Ok(Transport::Json(value)),
    }
}
