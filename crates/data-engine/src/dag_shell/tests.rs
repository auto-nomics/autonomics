use super::*;
use crate::node_registry::registry::NodeRegistry;
use dag_core::value::{ChannelValue, FileFingerprint, FileRef, NodeValue};
use serde_json::json;
use std::sync::Arc;

fn sandbox() -> (Arc<NodeRegistry>, DagShellSnapshot) {
    let engine = crate::data_engine::DataEngine::builder().build();
    let flow = crate::workflow::FlowGraph::empty();
    (engine.node_registry, DagShellSnapshot::from_flow(&flow))
}

fn eval(script: &str) -> Result<ScriptExecution, DagShellError> {
    let (registry, snapshot) = sandbox();
    execute_script(script, Duration::from_secs(1), &snapshot, &registry)
}

#[test]
fn commits_staged_edits_against_starting_snapshot() {
    let result = eval(
        r#"
        for (const name of ["a", "b"]) node(name, "echo", {});
        edge("a", 0, "b", 0);
        const existedAtStart = has_node("a");
        commit();
        existedAtStart;
    "#,
    )
    .unwrap();
    assert_eq!(result.operations.len(), 3);
    assert!(result.committed);
    assert_eq!(result.result, "false");
}

#[test]
fn rejected_host_calls_cannot_commit_partial_edits() {
    let failure = eval(
        r#"
        node("a", "echo", {});
        try { edge("a", 999, "b", 0); } catch {}
        try { commit(); } catch {}
    "#,
    )
    .unwrap_err();
    assert_eq!(failure.code, "runtime_error");
    assert!(eval("commit();\nnode(\"x\", \"echo\", {});\n").is_err());
}

#[test]
fn bounds_scripts_api_operations_and_results() {
    assert_eq!(normalize_timeout(None).unwrap(), Duration::from_secs(1));
    assert!(normalize_timeout(Some(0)).is_err());
    assert!(normalize_timeout(Some(5_001)).is_err());
    assert_eq!(
        eval(&" ".repeat(MAX_SCRIPT_BYTES + 1)).unwrap_err().code,
        "script_too_large"
    );
    assert_eq!(
        eval("for (let i = 0; i < 1001; i++) has_node('x');")
            .unwrap_err()
            .code,
        "limit_exceeded"
    );
    assert_eq!(
        eval("'x'.repeat(17_000);").unwrap_err().code,
        "limit_exceeded"
    );
    assert_eq!(
        eval("new Array(10001).fill(0);").unwrap_err().code,
        "limit_exceeded"
    );
}

#[test]
fn interrupts_a_loop_and_keeps_host_access_explicit() {
    let (registry, snapshot) = sandbox();
    let result = execute_script(
        "while (true) {}",
        Duration::from_millis(20),
        &snapshot,
        &registry,
    );
    assert_eq!(result.unwrap_err().code, "timeout");
    assert!(eval("import 'os';").is_err());
    assert_eq!(eval("typeof fetch").unwrap().result, "\"undefined\"");
}

#[test]
fn stores_and_invokes_js_channel_functions_with_explicit_captures() {
    let edit = eval(
        r#"
        node("filtered", "channel", {
            operator: "filter",
            function: channel_function(x => x > captures.threshold, {threshold: 3}),
        });
        commit();
    "#,
    )
    .unwrap();
    let GraphEditOp::AddNode { spec, .. } = &edit.operations[0] else {
        panic!("expected process");
    };
    let input = NodeValue::Channel(ChannelValue {
        items: vec![json!(4)],
    });
    let result = run_channel_function(&spec["function"], Some(&input), None).unwrap();
    assert_eq!(result.as_channel().unwrap().items, vec![json!(true)]);
    let impure = json!({"__dag_shell_function__":{"source":"x => commit()", "captures": {}}});
    assert!(run_channel_function(&impure, Some(&input), None).is_err());
}

#[test]
fn channel_functions_preserve_files_and_file_sets() {
    let function = json!({"__dag_shell_function__":{"source":"x => x", "captures": {}}});
    let mut file = FileRef::new("local://data/a.csv", Some("csv".into()));
    file.fingerprint = Some(FileFingerprint {
        size: 12,
        mtime_ns: 34,
        content_hash: Some("hash".into()),
        immutable_remote: false,
    });
    let input = NodeValue::File(file.clone());
    let result = run_channel_function(&function, Some(&input), None).unwrap();
    assert_eq!(
        serde_json::to_value(result.as_file().unwrap()).unwrap(),
        json!(file)
    );
    let input = NodeValue::FileSet(vec![file]);
    let result = run_channel_function(&function, Some(&input), None).unwrap();
    assert_eq!(result.as_file_set().unwrap().len(), 1);
    let empty = NodeValue::FileSet(Vec::new());
    let result = run_channel_function(&function, Some(&empty), None).unwrap();
    assert!(result.as_file_set().unwrap().is_empty());
}

#[cfg(feature = "bundle-sql")]
#[tokio::test]
async fn shell_binds_variadic_sql_inputs_on_create_and_rebind() {
    use crate::data_engine::DataEngine;
    let (client, _handle) = crate::runtime::spawn_with_engine(DataEngine::builder().build());
    let script = "let left = process(\"left\", \"core/sql\", {\"sql_query\": \"SELECT 2 AS value\"});\nlet right = process(\"right\", \"core/sql\", {\"sql_query\": \"SELECT 3 AS value\"});\nprocess(\"join\", \"core/sql\", {\"sql_query\": \"SELECT a.value * 10 + b.value AS total FROM port_0 a CROSS JOIN port_1 b\"}, {inputs: [left, right]});\ncommit();\n";
    let edit = client
        .run_dag_shell(script.into(), false, None)
        .await
        .unwrap();
    assert!(edit.applied, "{:?}", edit.error);
    let report = client.run_flow(None, Default::default()).await.unwrap();
    assert!(report.ok, "{:?}", report.instances);
    let record = report
        .instances
        .iter()
        .find(|record| record.process == "join")
        .unwrap();
    let crate::value::NodeValue::DataFrame(frame) = record.outputs.get(&0).unwrap() else {
        panic!("SQL dataframe");
    };
    let batches = frame.clone().collect().await.unwrap();
    assert_eq!(
        batches[0]
            .column(0)
            .as_ref()
            .as_any()
            .downcast_ref::<datafusion::arrow::array::Int64Array>()
            .unwrap()
            .value(0),
        23
    );
    let edit = client
        .run_dag_shell(
            "bind_inputs(\"join\", [output(\"right\"), output(\"left\")]);\ncommit();\n".into(),
            false,
            None,
        )
        .await
        .unwrap();
    assert!(edit.applied, "{:?}", edit.error);
    let graph = client.get_flow().await.unwrap();
    let wires = graph
        .wires()
        .iter()
        .filter(|wire| wire.to == "join")
        .collect::<Vec<_>>();
    assert_eq!(wires.len(), 2);
    assert!(
        wires
            .iter()
            .any(|wire| wire.from == "right" && wire.to_port == 0)
    );
    assert!(
        wires
            .iter()
            .any(|wire| wire.from == "left" && wire.to_port == 1)
    );
    let rebound = client.run_flow(None, Default::default()).await.unwrap();
    assert!(rebound.ok);
    let record = rebound
        .instances
        .iter()
        .find(|record| record.process == "join")
        .unwrap();
    let crate::value::NodeValue::DataFrame(frame) = record.outputs.get(&0).unwrap() else {
        panic!("SQL dataframe");
    };
    let batches = frame.clone().collect().await.unwrap();
    assert_eq!(
        batches[0]
            .column(0)
            .as_ref()
            .as_any()
            .downcast_ref::<datafusion::arrow::array::Int64Array>()
            .unwrap()
            .value(0),
        32
    );
    let rejected = client.run_dag_shell("process(\"bad\", \"table_transpose\", {\"id_column\": \"value\"}, {inputs: [output(\"left\"), output(\"right\")]});\ncommit();\n".into(), false, None).await.unwrap();
    assert!(!rejected.applied);
    assert!(
        rejected
            .error
            .unwrap()
            .message
            .contains("1 declared inputs")
    );
    assert!(client.get_flow().await.unwrap().process("bad").is_none());
}
