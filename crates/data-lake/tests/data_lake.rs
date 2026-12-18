use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use data_lake::remote::{self, RemoteTools, parse_remote_probe_output};
use data_lake::{
    DataLake, LocationInput, LocationKind, RegisterRequest, SearchQuery, StorageMode, SyncRequest,
};

struct Fixture {
    _state: tempfile::TempDir,
    host: tempfile::TempDir,
    lake: DataLake,
}

async fn fixture() -> Fixture {
    let state = tempfile::tempdir().unwrap();
    let host = tempfile::tempdir().unwrap();
    let lake =
        DataLake::open_with_root(state.path().join("datalake.db"), state.path().join("store"))
            .await
            .unwrap();
    Fixture {
        _state: state,
        host,
        lake,
    }
}

#[test]
fn remote_probe_output_parses_files_headers_and_truncation() {
    let output = "EXISTS=1\nTYPE=dir\nBYTES=1234\nCOUNT=60\nFILES_BEGIN\n42\tdata/cohort.csv\n7\tsample.tsv\nFILES_END\nHEADER_FILE=data/cohort.csv\nHEADER_BEGIN\nsample_id,age,group\n1,42,case\nHEADER_END\n";
    let profile = parse_remote_probe_output(output);
    assert!(profile.exists);
    assert_eq!(profile.entry_kind, "directory");
    assert_eq!(profile.total_bytes, 1234);
    assert_eq!(profile.file_count, 60);
    assert_eq!(profile.files.len(), 2);
    assert!(profile.truncated);
    assert_eq!(
        profile.headers,
        Some(vec!["sample_id".into(), "age".into(), "group".into()])
    );
    assert_eq!(profile.header_sample.unwrap().len(), 2);
    assert_eq!(profile.header_file.as_deref(), Some("data/cohort.csv"));
}

#[tokio::test]
async fn locations_probe_and_default_lake_setup() {
    let fx = fixture().await;
    let locations = fx.lake.list_locations().await.unwrap();
    assert!(locations.iter().any(|l| l.id == "local"));

    let gpu = fx
        .lake
        .register_location(LocationInput {
            id: Some("gpu-01".into()),
            name: "Lab GPU".into(),
            kind: LocationKind::SshServer,
            ssh_host: Some("gpu-01".into()),
            network_zone: Some("lab-lan".into()),
            scheduler: None,
            default_scratch_root: Some("/scratch/wjx".into()),
            notes: "A100 node".into(),
        })
        .await
        .unwrap();
    assert_eq!(gpu.id, "gpu-01");

    let (local, probe) = fx.lake.probe_location("local").await.unwrap();
    assert!(probe.reachable);
    assert!(local.last_reachable_at.is_some());

    // A fake ssh binary that runs the last argument locally proves the probe
    // path, header sampling, and zero-copy registration without network SSH.
    let bin = fx.host.path().join("fake-ssh");
    std::fs::write(&bin, "#!/bin/sh\nshift 4\nshift\nsh -c \"$*\"\n").unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let fake_tools = RemoteTools {
        ssh: bin.clone(),
        rsync: PathBuf::from("/usr/bin/rsync"),
        timeout_secs: 10,
    };
    let lake = fx.lake.clone().with_tools(fake_tools);
    let hpc = lake
        .register_location(LocationInput {
            id: None,
            name: "HPC Login".into(),
            kind: LocationKind::HpcCluster,
            ssh_host: Some("hpc-login".into()),
            network_zone: Some("campus-vpn".into()),
            scheduler: Some("slurm".into()),
            default_scratch_root: Some("/lustre/scratch".into()),
            notes: String::new(),
        })
        .await
        .unwrap();
    let (_, probe) = lake.probe_location(&hpc.id).await.unwrap();
    assert!(probe.reachable, "{:?}", probe.error);

    let remote_dir = fx.host.path().join("large_cohort");
    std::fs::create_dir_all(&remote_dir).unwrap();
    std::fs::write(
        remote_dir.join("phenotypes.csv"),
        "sample_id,age,group\n1,42,case\n",
    )
    .unwrap();
    std::fs::write(
        remote_dir.join("genotypes.tsv"),
        "variant\tsample\nrs1\t0\n",
    )
    .unwrap();
    let registered = lake
        .register(RegisterRequest {
            namespace: "raw.ukb".into(),
            title: "UK Biobank Cohort".into(),
            kind: "cohort".into(),
            format: "csv".into(),
            location_id: Some(hpc.id.clone()),
            path: remote_dir.display().to_string(),
            storage_mode: Some(StorageMode::Linked),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(registered.version.entry_kind, "directory");
    assert_eq!(registered.version.file_count, 2);
    assert_eq!(registered.replica.storage_mode, StorageMode::Linked);
    assert_eq!(registered.replica.path, remote_dir.display().to_string());
    assert_eq!(
        registered.version.profile["headers"],
        serde_json::json!(["variant", "sample"])
    );
}

#[tokio::test]
async fn linked_and_managed_replicas_search_tags_lineage_wiki_and_recycle() {
    let fx = fixture().await;
    let source = fx.host.path().join("cohort");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(
        source.join("cohort.tsv"),
        "sample_id\tage\tgroup\ns1\t42\tcase\n",
    )
    .unwrap();
    std::fs::write(source.join("readme.txt"), "Mendelian randomization input\n").unwrap();

    // Linked: zero-copy, absolute path canonicalized, original directory still writable.
    let linked = fx
        .lake
        .register(RegisterRequest {
            namespace: "raw.ukb".into(),
            title: "UKB 队列数据".into(),
            kind: "cohort".into(),
            format: "tsv".into(),
            description: "Mendelian randomization exposures".into(),
            tags: vec!["gwas".into(), "中文标签".into()],
            bib_citekeys: vec!["Smith2024".into()],
            path: source.display().to_string(),
            storage_mode: Some(StorageMode::Linked),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(linked.asset.latest_version, 1);
    assert_eq!(
        linked.logical_uri,
        format!("datalake://{}", linked.asset.id)
    );
    let canonical_source = source.canonicalize().unwrap().display().to_string();
    assert_eq!(linked.replica.path, canonical_source);
    assert_eq!(
        std::fs::metadata(source.join("cohort.tsv"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o644
    );

    // Chinese and English search plus tabular header search.
    let hits = fx
        .lake
        .search(&SearchQuery {
            query: "基因组".into(), // not present
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(!hits.iter().any(|h| h.id == linked.asset.id));
    let hits = fx
        .lake
        .search(&SearchQuery {
            query: "队列 数据".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(hits[0].id, linked.asset.id);
    let hits = fx
        .lake
        .search(&SearchQuery {
            query: "sample_id".into(),
            namespace: Some("raw".into()),
            tag: Some("中文标签".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(hits.len(), 1);

    // Tag + stable URI resolution.
    fx.lake
        .set_tag(&linked.asset.id, "paper-v1", "v1")
        .await
        .unwrap();
    let resolved = fx
        .lake
        .resolve_ref(&format!(
            "datalake://raw.ukb/{}@paper-v1",
            linked.asset.slug
        ))
        .await
        .unwrap();
    assert_eq!(resolved.version.unwrap().id, linked.version.id);

    // Wiki bidirectional binding.
    fx.lake
        .bind_wiki_entry(&linked.asset.id, "wiki-entry-1")
        .await
        .unwrap();
    let assets = fx.lake.assets_for_wiki_entry("wiki-entry-1").await.unwrap();
    assert_eq!(assets.len(), 1);
    assert_eq!(assets[0].id, linked.asset.id);
    assert_eq!(assets[0].wiki_entry_ids, vec!["wiki-entry-1"]);

    // Second version derived from the first, stored as a managed snapshot.
    let derived_dir = fx.host.path().join("derived");
    std::fs::create_dir_all(&derived_dir).unwrap();
    std::fs::write(derived_dir.join("summary.csv"), "trait,beta\nldl,0.31\n").unwrap();
    let v2 = fx
        .lake
        .register(RegisterRequest {
            asset_ref: Some(linked.asset.id.clone()),
            location_id: Some("local".into()),
            path: derived_dir.display().to_string(),
            storage_mode: Some(StorageMode::Managed),
            parent_version_ids: vec![linked.version.id.clone()],
            notes: Some("post-QC".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(v2.version.version, 2);
    assert_eq!(v2.asset.latest_version, 2);
    assert_eq!(v2.replica.storage_mode, StorageMode::Managed);
    assert!(v2.replica.path.contains("/raw.ukb/"));
    let managed_file = std::path::Path::new(&v2.replica.path).join("summary.csv");
    assert_eq!(
        std::fs::metadata(&managed_file)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o444
    );

    // Lineage DAG.
    let graph = fx.lake.lineage(&linked.asset.id, Some("v2")).await.unwrap();
    assert_eq!(graph.ancestors, vec![linked.version.id.clone()]);
    assert_eq!(graph.edges.len(), 1);

    // Sync local managed replica to a custom location/path and verify.
    let target_rel = fx.host.path().join("copy_of_v1");
    let target = fx
        .lake
        .register_location(LocationInput {
            id: None,
            name: "Lab NFS".into(),
            kind: LocationKind::SshServer,
            ssh_host: None,
            network_zone: Some("lab-lan".into()),
            scheduler: None,
            default_scratch_root: None,
            notes: String::new(),
        })
        .await;
    assert!(target.is_err(), "ssh location requires ssh_host");
    let synced = fx
        .lake
        .sync_replica(
            &linked.version.id,
            SyncRequest {
                source_replica_id: None,
                target_location_id: "local".into(),
                target_path: target_rel.display().to_string(),
                storage_mode: Some(StorageMode::Linked),
            },
        )
        .await
        .unwrap();
    assert!(
        std::path::Path::new(&synced.path)
            .join("cohort.tsv")
            .is_file()
    );
    let verified = fx.lake.verify_replica(&synced.id).await.unwrap();
    assert_eq!(verified.status, data_lake::ReplicaStatus::Available);

    // Soft delete + undrop.
    let deleted = fx.lake.soft_delete_asset(&linked.asset.id).await.unwrap();
    assert!(deleted.deleted_at.is_some());
    assert!(fx.lake.resolve_ref(&linked.asset.id).await.is_err());
    let listed = fx
        .lake
        .search(&SearchQuery {
            include_deleted: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(listed.iter().any(|a| a.id == linked.asset.id));
    let undropped = fx.lake.undrop_asset(&linked.asset.id).await.unwrap();
    assert!(undropped.deleted_at.is_none());
    assert!(fx.lake.resolve_ref(&linked.asset.id).await.is_ok());

    // File preview from the local linked replica.
    let preview = fx
        .lake
        .read_file(&linked.asset.id, Some("v1"), "cohort.tsv", 4096)
        .await
        .unwrap();
    assert!(preview.content.starts_with("sample_id\tage"));
    assert!(
        fx.lake
            .read_file(&linked.asset.id, Some("v1"), "../escape.tsv", 4096)
            .await
            .is_err()
    );
    let _ = &remote::profile_to_value;
}
