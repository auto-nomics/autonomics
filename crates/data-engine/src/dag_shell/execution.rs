use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use agentik_shell::vm::{Error as VmError, Limits, eval_sync};
use serde_json::Value;

use super::api::{GraphApi, HOST_FUNCTIONS};
use super::{
    DagShellError, DagShellSnapshot, MAX_ARRAY_SIZE, MAX_EXPRESSION_DEPTH, MAX_MAP_SIZE,
    MAX_RESULT_BYTES, MAX_SCRIPT_BYTES, MAX_STRING_SIZE, ScriptExecution, ScriptState, error,
};
use crate::node_registry::registry::NodeRegistry;

const PRELUDE: &str = r#"
function channel_function(fn, captures = {}) {
    if (typeof fn !== "function") throw new TypeError("expected a channel function");
    return {__dag_shell_function__: {source: Function.prototype.toString.call(fn), captures}};
}
"#;

pub(crate) fn execute_script(
    script: &str,
    timeout: Duration,
    snapshot: &DagShellSnapshot,
    registry: &Arc<NodeRegistry>,
) -> Result<ScriptExecution, DagShellError> {
    check_source(script)?;
    let graph = Rc::new(RefCell::new(GraphApi {
        state: ScriptState::default(),
        failure: None,
        snapshot: snapshot.clone(),
        registry: Arc::clone(registry),
    }));
    let dispatch = Rc::clone(&graph);
    let result = eval_sync(
        &format!("{PRELUDE}\n{script}"),
        &Limits {
            timeout,
            ..Limits::default()
        },
        HOST_FUNCTIONS,
        move |name, args| {
            dispatch
                .borrow_mut()
                .call(name, args)
                .map_err(|error| error.message)
        },
    );
    let mut graph = graph.borrow_mut();
    if let Some(failure) = graph.failure.take() {
        return Err(failure);
    }
    let result = result.map_err(vm_error)?.unwrap_or(Value::Null);
    validate_json(&result)?;
    let result = result.to_string();
    if result.len() > MAX_RESULT_BYTES {
        return Err(error(
            "limit_exceeded",
            format!("script result exceeds {MAX_RESULT_BYTES} bytes"),
            None,
            None,
        ));
    }
    let state = std::mem::take(&mut graph.state);
    Ok(ScriptExecution {
        operations: state.operations,
        committed: state.committed,
        result,
    })
}

pub(super) fn check_source(source: &str) -> Result<(), DagShellError> {
    if source.len() > MAX_SCRIPT_BYTES {
        return Err(error(
            "script_too_large",
            format!("script exceeds {MAX_SCRIPT_BYTES} bytes"),
            None,
            None,
        ));
    }
    Ok(())
}

pub(super) fn validate_json(value: &Value) -> Result<(), DagShellError> {
    let mut pending = vec![(value, 0)];
    while let Some((value, depth)) = pending.pop() {
        if depth > MAX_EXPRESSION_DEPTH {
            return Err(value_limit());
        }
        match value {
            Value::String(text) if text.len() > MAX_STRING_SIZE => return Err(value_limit()),
            Value::Array(items) => {
                if items.len() > MAX_ARRAY_SIZE {
                    return Err(value_limit());
                }
                pending.extend(items.iter().map(|item| (item, depth + 1)));
            }
            Value::Object(fields) => {
                if fields.len() > MAX_MAP_SIZE
                    || fields.keys().any(|key| key.len() > MAX_STRING_SIZE)
                {
                    return Err(value_limit());
                }
                pending.extend(fields.values().map(|item| (item, depth + 1)));
            }
            _ => {}
        }
    }
    Ok(())
}

fn value_limit() -> DagShellError {
    error(
        "limit_exceeded",
        "script value exceeds size or nesting limit",
        None,
        None,
    )
}

fn vm_error(failure: VmError) -> DagShellError {
    let code = match &failure {
        VmError::Timeout(_) => "timeout",
        VmError::OutputOverflow(_) => "limit_exceeded",
        VmError::Script(message)
            if message.contains("out of memory") || message.contains("stack size") =>
        {
            "limit_exceeded"
        }
        VmError::Script(message) if message.starts_with("SyntaxError") => "parse_error",
        _ => "runtime_error",
    };
    error(code, failure.to_string(), None, None)
}
