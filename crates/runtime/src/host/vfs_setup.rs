//! VFS assembly: the `state_dir/vfs.toml` manifest and its
//! lifecycle-managed mounts (literature, browser downloads, wiki
//! attachments).

use std::sync::Arc;

use vfs::{BackendConfig, BackendDefinition, MountDefinition, MountedObjectStore, VfsManifest};

use crate::config::RuntimeConfig;
use crate::error::{Error, Result};

/// Agent-visible mount for files downloaded by browser agents.
pub(super) const BROWSER_DOWNLOAD_VFS_PATH: &str = "/browser-downloads";

pub(super) fn browser_download_root(config: &RuntimeConfig) -> std::path::PathBuf {
    config
        .browser_download_dir
        .clone()
        .unwrap_or_else(|| config.state_dir.join("browser-downloads"))
}

/// Wiki attachment blobs' own VFS mount — isolated from the root workspace so
/// workspace turnover cannot delete them. `VfsBlobStore` in `open_wiki` writes
/// through the `wiki-attachments` prefix, which resolves onto this mount.
pub(super) const WIKI_ATTACHMENTS_VFS_PATH: &str = "/wiki-attachments";

pub(super) fn wiki_attachments_root(config: &RuntimeConfig) -> std::path::PathBuf {
    config.state_dir.join("wiki-attachments")
}

/// Build the bibliography VFS without opening agent or writing-system storage.
///
/// CLI commands use this to ensure they follow exactly the same
/// `state_dir/vfs.toml` mount rules as `SharedInfra`.
pub fn bibliography_file_storage(config: &RuntimeConfig) -> Result<Arc<vfs::OpendalFileStorage>> {
    let vfs = Arc::new(build_vfs(config)?);
    Ok(Arc::new(vfs::OpendalFileStorage::with_mounts(
        &config.data_dir,
        vfs.clone(),
    )))
}
pub(super) fn build_vfs(config: &RuntimeConfig) -> Result<MountedObjectStore> {
    let state = load_or_create_vfs_manifest(config)?;
    let manifest = state.manifest;
    MountedObjectStore::from_manifest(&manifest).map_err(|e| Error::Other(e.to_string()))
}

/// Map an agent path to a stable, non-root Unix identity.
///
/// All agents initially receive the plugin-developer group; kind-specific
/// group membership can replace this deterministic mapping later.
pub(super) fn agent_vfs_principal(agent_path: &str) -> vfs::permission::VfsPrincipal {
    let mut hash = 0xcbf29ce484222325_u64;
    for byte in agent_path.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    let uid = 10_000_u32 + u32::try_from(hash % 55_536).unwrap_or_default();
    vfs::permission::VfsPrincipal::plugin_developer(uid)
}
struct VfsManifestState {
    manifest: VfsManifest,
}

/// Read `state_dir/vfs.toml`, preserve sections unknown to `VfsManifest`, and
/// materialize the default manifest on first launch.
fn load_or_create_vfs_manifest(config: &RuntimeConfig) -> Result<VfsManifestState> {
    let manifest_path = config.state_dir.join("vfs.toml");
    match std::fs::read_to_string(&manifest_path) {
        Ok(source) => {
            let mut manifest = VfsManifest::from_toml(&source)
                .map_err(|e| Error::Other(format!("invalid {}: {e}", manifest_path.display())))?;
            let domains_changed = manifest.migrate_domains();
            if domains_changed {
                // Edit only domain fields in the source document: preserve
                // operator extensions unknown to VfsManifest.
                let mut document: toml::Value = toml::from_str(&source)
                    .map_err(|e| Error::Other(format!("parse VFS migration: {e}")))?;
                if let Some(mounts) = document
                    .get_mut("mount")
                    .and_then(toml::Value::as_array_mut)
                {
                    for mount in mounts {
                        let path = mount.get("path").and_then(toml::Value::as_str);
                        let domain = manifest
                            .mount
                            .iter()
                            .find(|m| Some(m.path.as_str()) == path)
                            .and_then(|m| m.domain.clone());
                        if let (Some(table), Some(domain)) = (mount.as_table_mut(), domain) {
                            table.insert("domain".into(), toml::Value::String(domain));
                        }
                    }
                }
                let migrated =
                    toml::to_string_pretty(&document).map_err(|e| Error::Other(e.to_string()))?;
                let backup = manifest_path.with_extension("toml.pre-domain.bak");
                let mut options = std::fs::OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    options.mode(0o600);
                }
                use std::io::Write;
                match options.open(&backup) {
                    Ok(mut file) => file
                        .write_all(source.as_bytes())
                        .and_then(|_| file.sync_all())
                        .map_err(|e| Error::Other(format!("backup VFS manifest: {e}")))?,
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(e) => return Err(Error::Other(format!("backup VFS manifest: {e}"))),
                }
                let mut staged = tempfile::NamedTempFile::new_in(&config.state_dir)
                    .map_err(|e| Error::Other(e.to_string()))?;
                staged
                    .write_all(migrated.as_bytes())
                    .and_then(|_| staged.as_file().sync_all())
                    .map_err(|e| Error::Other(e.to_string()))?;
                staged
                    .persist(&manifest_path)
                    .map_err(|e| Error::Other(e.to_string()))?;
            }
            let literature_changed = ensure_literature_mount(&mut manifest, config);
            let browser_downloads_changed = ensure_browser_download_mount(&mut manifest, config)?;
            let wiki_attachments_changed = ensure_wiki_attachments_mount(&mut manifest, config)?;
            if literature_changed || browser_downloads_changed || wiki_attachments_changed {
                write_vfs_manifest(&manifest_path, &manifest)?;
            }
            Ok(VfsManifestState { manifest })
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let manifest = default_vfs_manifest(config);
            write_vfs_manifest(&manifest_path, &manifest)?;
            Ok(VfsManifestState { manifest })
        }
        Err(e) => Err(Error::Other(format!(
            "read {}: {e}",
            manifest_path.display()
        ))),
    }
}

fn write_vfs_manifest(path: &std::path::Path, manifest: &VfsManifest) -> Result<()> {
    let Some(parent) = path.parent() else {
        return Err(Error::Other(format!(
            "VFS manifest path has no parent: {}",
            path.display()
        )));
    };
    std::fs::create_dir_all(parent).map_err(|e| {
        Error::Other(format!(
            "create VFS manifest directory {}: {e}",
            parent.display()
        ))
    })?;

    let mut document = match std::fs::read_to_string(path) {
        Ok(source) => {
            toml::from_str::<toml::Value>(&source).map_err(|e| Error::Other(e.to_string()))?
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            toml::Value::Table(Default::default())
        }
        Err(e) => return Err(Error::Other(e.to_string())),
    };
    let typed = toml::Value::try_from(manifest).map_err(|e| Error::Other(e.to_string()))?;
    for (section, identity) in [("backend", "id"), ("mount", "path")] {
        let old = document
            .get(section)
            .and_then(toml::Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut entries = typed
            .get(section)
            .and_then(toml::Value::as_array)
            .cloned()
            .unwrap_or_default();
        for entry in &mut entries {
            if let Some(previous) = old
                .iter()
                .find(|old| old.get(identity) == entry.get(identity))
                && let (Some(previous), Some(current)) = (previous.as_table(), entry.as_table_mut())
            {
                for (key, value) in previous {
                    current.entry(key.clone()).or_insert_with(|| value.clone());
                }
            }
        }
        document
            .as_table_mut()
            .ok_or_else(|| Error::Other("VFS manifest must be a table".into()))?
            .insert(section.into(), toml::Value::Array(entries));
    }
    let source = toml::to_string_pretty(&document).map_err(|e| Error::Other(e.to_string()))?;
    use std::io::Write;
    let mut staged =
        tempfile::NamedTempFile::new_in(parent).map_err(|e| Error::Other(e.to_string()))?;
    staged
        .write_all(source.as_bytes())
        .and_then(|_| staged.as_file().sync_all())
        .map_err(|e| Error::Other(format!("write {}: {e}", path.display())))?;
    staged
        .persist(path)
        .map_err(|e| Error::Other(format!("replace {}: {e}", path.display())))?;
    Ok(())
}

fn default_vfs_manifest(config: &RuntimeConfig) -> VfsManifest {
    let mut backend = vec![BackendDefinition {
        id: "default".into(),
        config: vfs::BackendConfig::local("/"),
    }];
    let mut mount = vec![MountDefinition {
        domain: Some("local".into()),
        path: "/".into(),
        backend: "default".into(),
        source: if config.state_dir.join("storage-layout-v1").is_file() {
            config.state_dir.join("data").display().to_string()
        } else {
            config.data_dir.display().to_string()
        },
        read_only: false,
        permissions: Default::default(),
    }];
    let literature_root = config.state_dir.join("literature");
    backend.push(BackendDefinition {
        id: "literature".into(),
        config: vfs::BackendConfig::local(literature_root.to_string_lossy().to_string()),
    });
    mount.push(MountDefinition {
        domain: None,
        path: "/literature".into(),
        backend: "literature".into(),
        source: "/".into(),
        read_only: false,
        permissions: Default::default(),
    });
    let browser_download_root = browser_download_root(config);
    backend.push(BackendDefinition {
        id: "browser-downloads".into(),
        config: vfs::BackendConfig::local(browser_download_root.to_string_lossy().to_string()),
    });
    mount.push(MountDefinition {
        domain: None,
        path: BROWSER_DOWNLOAD_VFS_PATH.into(),
        backend: "browser-downloads".into(),
        source: "/".into(),
        read_only: false,
        permissions: Default::default(),
    });
    backend.push(BackendDefinition {
        id: "wiki-attachments".into(),
        config: vfs::BackendConfig::local(
            wiki_attachments_root(config).to_string_lossy().to_string(),
        ),
    });
    mount.push(MountDefinition {
        domain: None,
        path: WIKI_ATTACHMENTS_VFS_PATH.into(),
        backend: "wiki-attachments".into(),
        source: "/".into(),
        read_only: false,
        permissions: Default::default(),
    });

    if let (Ok(bucket), Ok(ak), Ok(sk)) = (
        std::env::var("OSS_BUCKET"),
        std::env::var("OSS_ACCESS_KEY_ID"),
        std::env::var("OSS_SECRET_ACCESS_KEY"),
    ) {
        let endpoint =
            std::env::var("OSS_ENDPOINT").unwrap_or_else(|_| "oss-cn-beijing.aliyuncs.com".into());
        backend.push(BackendDefinition {
            id: "oss-prod".into(),
            config: vfs::BackendConfig::oss(bucket, endpoint, ak, sk),
        });
        mount.push(MountDefinition {
            domain: Some("oss".into()),
            path: "/data/oss".into(),
            backend: "oss-prod".into(),
            source: "/".into(),
            read_only: true,
            permissions: Default::default(),
        });
    }

    VfsManifest { backend, mount }
}

/// Keep the literature namespace mounted even for manifests created before
/// bibliography storage used the VFS.
fn ensure_literature_mount(manifest: &mut VfsManifest, config: &RuntimeConfig) -> bool {
    if manifest
        .mount
        .iter()
        .any(|mount| mount.path == "/literature")
    {
        return false;
    }

    let mut backend_id = "literature".to_owned();
    while manifest
        .backend
        .iter()
        .any(|backend| backend.id == backend_id)
    {
        backend_id.push('_');
    }
    manifest.backend.push(BackendDefinition {
        id: backend_id.clone(),
        config: vfs::BackendConfig::local(
            config
                .state_dir
                .join("literature")
                .to_string_lossy()
                .to_string(),
        ),
    });
    manifest.mount.push(MountDefinition {
        domain: None,
        path: "/literature".into(),
        backend: backend_id,
        source: "/".into(),
        read_only: false,
        permissions: Default::default(),
    });
    true
}

/// Keep a local directory mounted at `vfs_path` even for manifests created
/// before the capability existed. A custom configured root retargets the
/// existing mount (shared backends get a fresh one instead of being mutated).
///
/// Returns whether the manifest changed and needs persisting.
fn ensure_local_dir_mount(
    manifest: &mut VfsManifest,
    vfs_path: &str,
    backend_prefix: &str,
    root: &std::path::Path,
) -> Result<bool> {
    let root_text = root.to_string_lossy().to_string();
    let Some(mount_index) = manifest
        .mount
        .iter()
        .position(|mount| mount.path == vfs_path)
    else {
        let backend_id = unique_backend_id(manifest, backend_prefix);
        manifest.backend.push(BackendDefinition {
            id: backend_id.clone(),
            config: vfs::BackendConfig::local(root_text),
        });
        manifest.mount.push(MountDefinition {
            domain: None,
            path: vfs_path.into(),
            backend: backend_id,
            source: "/".into(),
            read_only: false,
            permissions: Default::default(),
        });
        return Ok(true);
    };

    let existing_backend_id = manifest.mount[mount_index].backend.clone();
    let Some(backend_index) = manifest
        .backend
        .iter()
        .position(|backend| backend.id == existing_backend_id)
    else {
        return Err(Error::Other(format!(
            "the `{vfs_path}` VFS mount has no backend"
        )));
    };
    let backend_root = match &manifest.backend[backend_index].config {
        vfs::BackendConfig::Local { root } => Some(root.clone()),
        _ => None,
    };
    if backend_root.as_deref() == Some(root_text.as_str())
        && manifest.mount[mount_index].source == "/"
    {
        return Ok(false);
    }

    let shared_backend = manifest
        .mount
        .iter()
        .enumerate()
        .any(|(index, mount)| index != mount_index && mount.backend == existing_backend_id);
    if shared_backend {
        let backend_id = unique_backend_id(manifest, backend_prefix);
        manifest.backend.push(BackendDefinition {
            id: backend_id.clone(),
            config: vfs::BackendConfig::local(root_text),
        });
        manifest.mount[mount_index].backend = backend_id;
    } else {
        manifest.backend[backend_index].config = vfs::BackendConfig::local(root_text);
    }
    manifest.mount[mount_index].source = "/".into();
    manifest.mount[mount_index].read_only = false;
    Ok(true)
}

/// Fresh backend id for `prefix`, suffixed with `_` on collision.
fn unique_backend_id(manifest: &VfsManifest, prefix: &str) -> String {
    let mut backend_id = prefix.to_owned();
    while manifest
        .backend
        .iter()
        .any(|backend| backend.id == backend_id)
    {
        backend_id.push('_');
    }
    backend_id
}

/// Keep browser downloads mounted even for manifests created before this
/// capability existed. A custom configured root retargets the existing mount.
fn ensure_browser_download_mount(
    manifest: &mut VfsManifest,
    config: &RuntimeConfig,
) -> Result<bool> {
    ensure_local_dir_mount(
        manifest,
        BROWSER_DOWNLOAD_VFS_PATH,
        "browser-downloads",
        &browser_download_root(config),
    )
}

/// Wiki attachment blobs live under their own VFS mount instead of the root
/// workspace, so cleaning or rebuilding the root mount never touches them.
/// Root: `state_dir/wiki-attachments` (see `open_wiki` for the blob writer).
fn ensure_wiki_attachments_mount(
    manifest: &mut VfsManifest,
    config: &RuntimeConfig,
) -> Result<bool> {
    ensure_local_dir_mount(
        manifest,
        WIKI_ATTACHMENTS_VFS_PATH,
        "wiki-attachments",
        &wiki_attachments_root(config),
    )
}

#[cfg(test)]
mod vfs_tests {
    use super::*;

    #[test]
    fn legacy_domains_migrate_once_with_backup_and_operator_extensions() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = RuntimeConfig::default();
        config.state_dir = dir.path().to_path_buf();
        config.data_dir = dir.path().join("data");
        let path = dir.path().join("vfs.toml");
        let source = "[operator]\nlabel='preserved'\n[[backend]]\nid='shared'\ntype='ssh'\nalias='fixture'\nroot='/share'\ncustom='backend-extension'\n[[mount]]\npath='/cluster'\nbackend='shared'\nsource='/'\nread_only=true\ncustom='mount-extension'\n[catalog]\nrepository='owner/index'\n";
        std::fs::write(&path, source).unwrap();
        let first = load_or_create_vfs_manifest(&config).unwrap();
        assert_eq!(
            first
                .manifest
                .mount
                .iter()
                .find(|m| m.path == "/cluster")
                .unwrap()
                .domain
                .as_deref(),
            Some("shared")
        );
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("backend-extension")
                && text.contains("mount-extension")
                && text.contains("preserved")
        );
        assert_eq!(
            std::fs::read_to_string(path.with_extension("toml.pre-domain.bak")).unwrap(),
            source
        );
        load_or_create_vfs_manifest(&config).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    }

    #[test]
    fn build_vfs_materializes_default_manifest_on_first_launch() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = RuntimeConfig::default();
        config.data_dir = dir.path().join("data");
        config.state_dir = dir.path().join("state");
        let manifest_path = config.state_dir.join("vfs.toml");

        build_vfs(&config).unwrap();
        let source = std::fs::read_to_string(&manifest_path).unwrap();
        let manifest = VfsManifest::from_toml(&source).unwrap();
        assert_eq!(
            manifest.mount[0].source,
            config.data_dir.to_string_lossy().to_string()
        );
    }

    #[tokio::test]
    async fn browser_downloads_mount_into_vfs() {
        let state = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let mut config = RuntimeConfig::default();
        config.data_dir = data.path().to_path_buf();
        config.state_dir = state.path().to_path_buf();
        let root = browser_download_root(&config);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("result.csv"), b"a,b\n1,2\n").unwrap();
        let legacy_manifest =
            VfsManifest::local_root(config.data_dir.to_string_lossy().to_string());
        std::fs::create_dir_all(&config.state_dir).unwrap();
        std::fs::write(
            config.state_dir.join("vfs.toml"),
            toml::to_string_pretty(&legacy_manifest).unwrap(),
        )
        .unwrap();

        let store = Arc::new(build_vfs(&config).unwrap());
        let storage = vfs::OpendalFileStorage::with_mounts(&config.data_dir, store);
        let path = "/browser-downloads/result.csv";
        let bytes = storage
            .resolve(path)
            .read(&storage.resolve_path(path))
            .await
            .unwrap();

        assert_eq!(bytes.to_vec(), b"a,b\n1,2\n");
        let manifest = VfsManifest::from_toml(
            &std::fs::read_to_string(config.state_dir.join("vfs.toml")).unwrap(),
        )
        .unwrap();
        assert!(
            manifest
                .mount
                .iter()
                .any(|mount| mount.path == "/browser-downloads")
        );
    }

    #[test]
    fn generated_manifest_is_writable_and_parses_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("vfs.toml");
        let manifest =
            VfsManifest::local_root(dir.path().join("data").to_string_lossy().to_string());

        write_vfs_manifest(&path, &manifest).unwrap();

        let source = std::fs::read_to_string(&path).unwrap();
        let parsed = VfsManifest::from_toml(&source).unwrap();
        assert_eq!(parsed, manifest);
    }
}

#[cfg(test)]
mod literature_mount_tests {
    use super::*;
    use vfs::{BackendDefinition, MountDefinition, VfsManifest};

    fn base_manifest() -> VfsManifest {
        VfsManifest {
            backend: vec![BackendDefinition {
                id: "default".into(),
                config: vfs::BackendConfig::local("/"),
            }],
            mount: vec![MountDefinition {
                domain: None,
                path: "/".into(),
                backend: "default".into(),
                source: "/".into(),
                read_only: false,
                permissions: Default::default(),
            }],
        }
    }

    #[test]
    fn browser_download_mount_adds_or_retargets_dedicated_backend() {
        let state = tempfile::tempdir().unwrap();
        let custom = tempfile::tempdir().unwrap();
        let mut config = RuntimeConfig::default();
        config.state_dir = state.path().to_path_buf();
        config.browser_download_dir = Some(custom.path().to_path_buf());

        let mut manifest = base_manifest();
        assert!(ensure_browser_download_mount(&mut manifest, &config).unwrap());
        let mount = manifest
            .mount
            .iter()
            .find(|mount| mount.path == BROWSER_DOWNLOAD_VFS_PATH)
            .unwrap();
        assert_eq!(mount.source, "/");
        assert!(!mount.read_only);
        assert_eq!(mount.backend, "browser-downloads");
        let backend = manifest
            .backend
            .iter()
            .find(|backend| backend.id == "browser-downloads")
            .unwrap();
        assert_eq!(
            backend.config,
            vfs::BackendConfig::local(custom.path().to_string_lossy().to_string())
        );

        assert!(!ensure_browser_download_mount(&mut manifest, &config).unwrap());
        let moved = tempfile::tempdir().unwrap();
        config.browser_download_dir = Some(moved.path().to_path_buf());
        assert!(ensure_browser_download_mount(&mut manifest, &config).unwrap());
        assert_eq!(
            manifest
                .backend
                .iter()
                .find(|backend| backend.id == "browser-downloads")
                .unwrap()
                .config,
            vfs::BackendConfig::local(moved.path().to_string_lossy().to_string())
        );
    }

    #[test]
    fn wiki_attachments_mount_pins_state_dir_root() {
        let state = tempfile::tempdir().unwrap();
        let mut config = RuntimeConfig::default();
        config.state_dir = state.path().to_path_buf();

        let mut manifest = base_manifest();
        assert!(ensure_wiki_attachments_mount(&mut manifest, &config).unwrap());
        let expected_root = state.path().join("wiki-attachments");
        let mount = manifest
            .mount
            .iter()
            .find(|mount| mount.path == WIKI_ATTACHMENTS_VFS_PATH)
            .unwrap();
        assert_eq!(mount.source, "/");
        assert!(!mount.read_only);
        let backend = manifest
            .backend
            .iter()
            .find(|backend| backend.id == "wiki-attachments")
            .unwrap();
        assert_eq!(
            backend.config,
            vfs::BackendConfig::local(expected_root.to_string_lossy().to_string())
        );
        // Idempotent once pinned.
        assert!(!ensure_wiki_attachments_mount(&mut manifest, &config).unwrap());
    }

    #[tokio::test]
    async fn wiki_blob_prefix_resolves_onto_dedicated_mount() {
        // 端到端:VfsBlobStore 的 `wiki-attachments/<key>` 前缀经挂载表
        // 落到 state_dir 独立目录,不进根挂载工作区。
        let state = tempfile::tempdir().unwrap();
        let mut config = RuntimeConfig::default();
        config.state_dir = state.path().to_path_buf();
        config.data_dir = state.path().join("data");

        let mut manifest = default_vfs_manifest(&config);
        ensure_wiki_attachments_mount(&mut manifest, &config).unwrap();
        let mounts = Arc::new(MountedObjectStore::from_manifest(&manifest).unwrap());
        let storage = vfs::OpendalFileStorage::with_mounts(&config.data_dir, mounts);
        let blobs = wiki::storage::vfs_blob::VfsBlobStore::new(storage, "wiki-attachments");
        use wiki::storage::blob::BlobStore as _;

        blobs
            .put("attachments/e1/a1.png", b"png".to_vec())
            .await
            .unwrap();
        assert!(
            !config
                .data_dir
                .join("wiki-attachments/attachments/e1/a1.png")
                .exists()
        );
        let expected = state.path().join("wiki-attachments/attachments/e1/a1.png");
        assert!(expected.exists());
        assert_eq!(
            blobs.get("attachments/e1/a1.png").await.unwrap(),
            b"png".to_vec()
        );
        blobs.delete("attachments/e1/a1.png").await.unwrap();
        assert!(!expected.exists());
    }

    #[test]
    fn ensure_literature_mount_adds_default_backend() {
        let directory = tempfile::tempdir().unwrap();
        let config = crate::config::RuntimeConfigBuilder::default()
            .data_dir(directory.path().join("data"))
            .state_dir(directory.path().to_path_buf())
            .bib_db_path(directory.path().join("bib.db"))
            .agent_db(directory.path().join("agent.db"))
            .app_db_path(directory.path().join("app.db"))
            .build();
        let mut manifest = base_manifest();
        assert!(ensure_literature_mount(&mut manifest, &config));
        let literature_mount = manifest
            .mount
            .iter()
            .find(|mount| mount.path == "/literature")
            .expect("literature mount inserted");
        let backend = manifest
            .backend
            .iter()
            .find(|backend| backend.id == literature_mount.backend)
            .expect("literature backend inserted");
        match &backend.config {
            vfs::BackendConfig::Local { root } => {
                assert_eq!(
                    root,
                    &config
                        .state_dir
                        .join("literature")
                        .to_string_lossy()
                        .to_string()
                );
            }
            other => panic!("expected local backend, got {other:?}"),
        }
        assert!(!literature_mount.read_only);
    }

    #[test]
    fn ensure_literature_mount_is_idempotent() {
        let directory = tempfile::tempdir().unwrap();
        let config = crate::config::RuntimeConfigBuilder::default()
            .data_dir(directory.path().join("data"))
            .state_dir(directory.path().to_path_buf())
            .bib_db_path(directory.path().join("bib.db"))
            .agent_db(directory.path().join("agent.db"))
            .app_db_path(directory.path().join("app.db"))
            .build();
        let mut manifest = base_manifest();
        assert!(ensure_literature_mount(&mut manifest, &config));
        let mount_count = manifest.mount.len();
        let backend_count = manifest.backend.len();
        assert!(!ensure_literature_mount(&mut manifest, &config));
        assert_eq!(manifest.mount.len(), mount_count);
        assert_eq!(manifest.backend.len(), backend_count);
    }
}
