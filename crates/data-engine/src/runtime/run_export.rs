//! Durable run evidence exported through the mounted filesystem.

use serde_json::{Map, Value, json};

use crate::data_engine::DataEngine;
use crate::error::{Error, Result};

pub(super) async fn export(
    engine: &DataEngine,
    agent_id: &str,
    run_id: &str,
    out_dir: &str,
) -> Result<Value> {
    let run = engine
        .get_run(run_id)
        .await?
        .filter(|run| run.trigger.as_deref() == Some(&format!("agent:{agent_id}")))
        .ok_or_else(|| Error::Custom(format!("no run matching {run_id} for this agent")))?;
    let report: Value = serde_json::from_str(run.run_report_json.as_deref().unwrap_or("{}"))
        .map_err(|error| Error::Custom(error.to_string()))?;
    let flow = report
        .get("flow")
        .ok_or_else(|| Error::Custom("run has no recorded flow definition".into()))?;
    let storage = engine
        .engine_ctx
        .opendal
        .as_ref()
        .ok_or_else(|| Error::Custom("no mounted storage configured".into()))?;
    let out_dir = out_dir.trim();
    let (scheme, path) = vfs::uri::split_scheme(out_dir)
        .filter(|(scheme, path)| *scheme != "file" && path.starts_with('/'))
        .ok_or_else(|| {
            Error::Custom("out_dir must be a mounted URI such as local:///exports".into())
        })?;
    let uri = format!("{scheme}://{}/{}", path.trim_end_matches('/'), run.id);
    let nodes = report["nodes"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let run_metadata = json!({
        "id": run.id, "ref": run.ref_name, "snapshot_id": run.snapshot_id,
        "manifest_hash": run.manifest_hash, "engine_version": run.engine_version,
        "source_revision": run.source_revision, "ok": run.ok, "cancelled": run.cancelled,
        "started_at": run.started_at, "finished_at": run.finished_at, "error": run.error,
    });

    let mut graph = vec![
        json!({"@id":"ro-crate-metadata.json","@type":"CreativeWork",
            "about":{"@id":"./"},"conformsTo":{"@id":"https://w3id.org/ro/crate/1.1"}}),
        json!({"@id":"./","@type":"Dataset","name":format!("DAG run {}", run.id),
            "description":"Workflow definition and execution evidence. Output artifact paths refer to their original storage.",
            "datePublished":run.finished_at,"license":"Unspecified",
            "hasPart":[{"@id":"flow.json"},{"@id":"run-report.json"},{"@id":"prov.json"}]}),
        json!({"@id":"flow.json","@type":"File","name":"Executed flow definition"}),
        json!({"@id":"run-report.json","@type":"File","name":"Execution report"}),
        json!({"@id":"prov.json","@type":"File","name":"PROV-JSON execution provenance"}),
        json!({"@id":"#run","@type":"CreateAction","name":run.id,
            "startTime":run.started_at,"endTime":run.finished_at,
            "object":{"@id":"flow.json"},"result":{"@id":"run-report.json"}}),
    ];
    let mut activities = Map::new();
    let mut entities = Map::new();
    let mut generated = Map::new();
    let mut informed = Map::new();
    entities.insert(
        "auto:flow".into(),
        json!({
            "prov:label":"flow.json", "auto:manifestHash":run.manifest_hash,
            "auto:snapshotId":run.snapshot_id
        }),
    );
    entities.insert(
        "auto:report".into(),
        json!({"prov:label":"run-report.json"}),
    );
    generated.insert(
        "_:report".into(),
        json!({"prov:entity":"auto:report","prov:activity":"auto:run"}),
    );
    activities.insert(
        "auto:run".into(),
        json!({
            "prov:startTime":run.started_at, "prov:endTime":run.finished_at, "prov:label":run.id
        }),
    );
    for (index, node) in nodes.iter().enumerate() {
        let action = format!("#instance-{index}");
        let activity = format!("auto:instance-{index}");
        let evidence = format!("run-report.json#/nodes/{index}");
        let name = node["id"].as_str().unwrap_or("Instance");
        let image = node["execution"]["image_digest"].as_str();
        let mut results = vec![json!({"@id":evidence})];
        graph.push(json!({"@id":evidence,"@type":"CreativeWork","name":format!("Execution evidence for {name}")}));
        for (file_index, file) in node["output_files"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let fragment = format!("#artifact-{index}-{file_index}");
            let entity = format!("auto:artifact-{index}-{file_index}");
            let mut artifact = json!({"@id":fragment,"@type":"CreativeWork",
                "name":file["path"],"description":"Reference to an output at its original storage location."});
            let mut attributes = json!({"prov:label":file["path"],"auto:path":file["path"]});
            if !file["fingerprint"].is_null() {
                artifact["identifier"] = json!({"@type":"PropertyValue","name":"File fingerprint","value":file["fingerprint"].to_string()});
                attributes["auto:fingerprint"] = json!(file["fingerprint"].to_string());
            }
            graph.push(artifact);
            results.push(json!({"@id":fragment}));
            entities.insert(entity.clone(), attributes);
            generated.insert(
                format!("_:artifact-{index}-{file_index}"),
                json!({"prov:entity":entity,"prov:activity":activity}),
            );
        }
        let mut create = json!({"@id":action,"@type":"CreateAction","name":name,
            "description":format!("Instance status: {}", node["status"].as_str().unwrap_or("unknown")),
            "object":{"@id":"flow.json"},"result":results});
        let mut attributes = json!({"prov:label":name,"auto:status":node["status"]});
        if let Some(image) = image {
            let instrument = format!("#image-{index}");
            graph.push(json!({"@id":instrument,"@type":"SoftwareApplication",
                "name":"Container image","identifier":image}));
            create["instrument"] = json!({"@id":instrument});
            attributes["auto:imageDigest"] = json!(image);
        }
        graph.push(create);
        activities.insert(activity.clone(), attributes);
        informed.insert(
            format!("_:instance-{index}"),
            json!({"prov:informed":activity,"prov:informant":"auto:run"}),
        );
    }

    let crate_metadata = json!({"@context":"https://w3id.org/ro/crate/1.1/context","@graph":graph});
    let prov = json!({
        "prefix":{"auto":"https://w3id.org/autonomics/prov#"},
        "entity":entities,"activity":activities,"wasGeneratedBy":generated,
        "wasInformedBy":informed,"used":{"_:flow":{"prov:activity":"auto:run","prov:entity":"auto:flow"}}
    });
    let mut durable_report = report.clone();
    durable_report["run"] = run_metadata.clone();
    let mut files = Map::new();
    for (filename, value) in [
        ("flow.json", flow),
        ("run-report.json", &durable_report),
        ("prov.json", &prov),
        ("ro-crate-metadata.json", &crate_metadata),
    ] {
        let target = format!("{uri}/{filename}");
        let path = vfs::uri::storage_path(&target)
            .ok_or_else(|| Error::Custom("invalid export URI".into()))?;
        let bytes =
            serde_json::to_vec_pretty(value).map_err(|error| Error::Custom(error.to_string()))?;
        storage
            .write_bytes(path, bytes)
            .await
            .map_err(|error| Error::Custom(error.to_string()))?;
        files.insert(filename.into(), json!(target));
    }
    Ok(json!({"run":run_metadata,"files":files}))
}
