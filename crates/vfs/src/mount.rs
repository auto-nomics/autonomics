//! Unix-style virtual filesystem mounts.
//!
//! A [`MountedObjectStore`] exposes several storage backends as one
//! namespace. Callers use ordinary paths such as `/data/ldscore/1000g_eur`;
//! the mount table rewrites them onto backend-specific keys before forwarding
//! the operation.
//!
//! Backends are declarative and can be loaded from TOML:
//!
//! ```toml
//! [[backend]]
//! id = "default"
//! type = "local"
//! root = "/data/autonomics"
//!
//! [[mount]]
//! path = "/"
//! backend = "default"
//!
//! [[mount]]
//! path = "/data/ldscore"
//! backend = "oss-prod"
//! source = "/ld_score"
//! read_only = true
//! ```

use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use futures::stream::BoxStream;
use futures::{StreamExt, TryStreamExt};
use object_store::path::Path;
use object_store::{
    CopyOptions, Error as ObjectStoreError, GetOptions, GetResult, ListResult, MultipartUpload,
    ObjectMeta, ObjectStore, ObjectStoreExt, PutMultipartOptions, PutOptions, PutPayload,
    PutResult, Result,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::OpendalFileStorage;

#[derive(Debug, Error)]
pub enum MountError {
    #[error("backend '{0}' is defined more than once")]
    DuplicateBackend(String),
    #[error("mount '{0}' is defined more than once")]
    DuplicateMount(String),
    #[error("mount '{path}' refers to unknown backend '{backend}'")]
    UnknownBackend { path: String, backend: String },
    #[error("invalid mount path '{0}': expected an absolute path")]
    InvalidMountPath(String),
    #[error("failed to build backend '{id}': {source}")]
    BuildBackend { id: String, source: opendal::Error },
    #[error("invalid configuration: {0}")]
    Config(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid TOML: {0}")]
    Toml(#[from] toml::de::Error),
}

/// Declarative connection information for one storage backend.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum BackendConfig {
    Local {
        root: String,
    },
    S3 {
        bucket: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        endpoint: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        region: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        access_key_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        secret_access_key: Option<String>,
    },
    Oss {
        bucket: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        endpoint: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        access_key_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        secret_access_key: Option<String>,
    },
    /// A backend kind this build no longer provides (retired SSH remotes).
    /// Accepted while parsing so an older manifest still loads; building or
    /// mounting one is an error.
    #[serde(untagged)]
    Unsupported {},
}

impl BackendConfig {
    pub fn local(root: impl Into<String>) -> Self {
        Self::Local { root: root.into() }
    }

    pub fn s3(
        bucket: impl Into<String>,
        region: impl Into<String>,
        access_key_id: impl Into<String>,
        secret_access_key: impl Into<String>,
    ) -> Self {
        Self::S3 {
            bucket: bucket.into(),
            endpoint: None,
            region: Some(region.into()),
            access_key_id: Some(access_key_id.into()),
            secret_access_key: Some(secret_access_key.into()),
        }
    }

    pub fn s3_compatible(
        bucket: impl Into<String>,
        endpoint: impl Into<String>,
        region: impl Into<String>,
        access_key_id: impl Into<String>,
        secret_access_key: impl Into<String>,
    ) -> Self {
        Self::S3 {
            bucket: bucket.into(),
            endpoint: Some(endpoint.into()),
            region: Some(region.into()),
            access_key_id: Some(access_key_id.into()),
            secret_access_key: Some(secret_access_key.into()),
        }
    }

    pub fn oss(
        bucket: impl Into<String>,
        endpoint: impl Into<String>,
        access_key_id: impl Into<String>,
        secret_access_key: impl Into<String>,
    ) -> Self {
        Self::Oss {
            bucket: bucket.into(),
            endpoint: Some(endpoint.into()),
            access_key_id: Some(access_key_id.into()),
            secret_access_key: Some(secret_access_key.into()),
        }
    }

    /// Build the object-store operator for this backend definition.
    ///
    /// This constructs the raw storage client only; it does not create VFS
    /// mounts or path mappings.
    pub fn build(&self) -> Result<opendal::Operator, opendal::Error> {
        match self {
            Self::Unsupported {} => Err(opendal::Error::new(
                opendal::ErrorKind::ConfigInvalid,
                "unsupported VFS backend type",
            )),
            Self::Local { root } => {
                opendal::Operator::new(opendal::services::Fs::default().root(root))
                    .map(|op| op.finish())
            }
            Self::S3 {
                bucket,
                endpoint,
                region,
                access_key_id,
                secret_access_key,
            } => {
                let mut builder = opendal::services::S3::default().bucket(bucket);
                if let Some(endpoint) = endpoint {
                    builder = builder.endpoint(endpoint);
                }
                if let Some(region) = region {
                    builder = builder.region(region);
                }
                if let (Some(ak), Some(sk)) = (access_key_id, secret_access_key) {
                    builder = builder.access_key_id(ak).secret_access_key(sk);
                }
                opendal::Operator::new(builder).map(|op| op.finish())
            }
            Self::Oss {
                bucket,
                endpoint,
                access_key_id,
                secret_access_key,
            } => {
                let mut builder = opendal::services::Oss::default().bucket(bucket);
                if let Some(endpoint) = endpoint {
                    builder = builder.endpoint(endpoint);
                }
                if let (Some(ak), Some(sk)) = (access_key_id, secret_access_key) {
                    builder = builder.access_key_id(ak).access_key_secret(sk);
                }
                opendal::Operator::new(builder).map(|op| op.finish())
            }
        }
    }
}

/// A backend entry in `vfs.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackendDefinition {
    pub id: String,
    #[serde(flatten)]
    pub config: BackendConfig,
}

/// A mount entry in `vfs.toml`, analogous to a Linux bind mount.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MountDefinition {
    /// Absolute virtual mount point, for example `/data/ldscore`.
    pub path: String,
    /// Backend id from `[backend]`.
    pub backend: String,
    /// Source path being mounted.
    ///
    /// For a local backend this can be an absolute host path or a path
    /// relative to the backend root. For object stores it is the prefix inside
    /// the configured bucket. `/` (or the legacy empty value) mounts the
    /// backend root.
    #[serde(alias = "remote")]
    pub source: String,
    /// Reject mutations through this mount.
    #[serde(default)]
    pub read_only: bool,
    /// Filesystem-domain name this mount partitions. When set, the
    /// address `"<domain>://rest"` resolves to `"<path>/rest"` through
    /// this mount — the domain is addressable by name, and the compute
    /// catalog's data domains validate their declared id against it.
    /// At most one mount may declare a given domain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
}

/// Complete declarative mount manifest.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VfsManifest {
    #[serde(default)]
    pub backend: Vec<BackendDefinition>,
    #[serde(default)]
    pub mount: Vec<MountDefinition>,
}

impl VfsManifest {
    pub fn from_toml(source: &str) -> Result<Self, MountError> {
        Ok(toml::from_str(source)?)
    }

    /// Assign stable addresses to legacy unnamed remote partitions. Existing
    /// domains are preserved; local files share the coordinator namespace.
    /// Return whether the manifest needs persistence.
    pub fn migrate_domains(&mut self) -> bool {
        use sha2::{Digest, Sha256};
        let mut changed = false;
        let mut used = self
            .mount
            .iter()
            .filter_map(|m| m.domain.clone())
            .collect::<std::collections::HashSet<_>>();
        let original = self.mount.clone();
        for mount in &mut self.mount {
            if mount.domain.is_some() {
                continue;
            }
            let local = self
                .backend
                .iter()
                .find(|b| b.id == mount.backend)
                .is_some_and(|b| matches!(b.config, BackendConfig::Local { .. }));
            if local {
                if mount.path == "/" && used.insert("local".into()) {
                    mount.domain = Some("local".into());
                    changed = true;
                }
                continue;
            }
            // Unnamed submounts inherit their declared ancestor's domain.
            if original.iter().any(|parent| {
                parent.domain.is_some()
                    && parent.backend == mount.backend
                    && mount
                        .path
                        .strip_prefix(parent.path.trim_end_matches('/'))
                        .filter(|relative| relative.starts_with('/'))
                        .is_some_and(|relative| {
                            OpendalFileStorage::normalize_path(&format!(
                                "{}/{relative}",
                                parent.source.trim_end_matches('/')
                            )) == OpendalFileStorage::normalize_path(&mount.source)
                        })
            }) {
                continue;
            }
            let digest = format!(
                "{:x}",
                Sha256::digest(format!("{}:{}", mount.backend, mount.path))
            );
            let candidate = if crate::uri::valid_domain_name(&mount.backend)
                && mount.backend != "local"
                && !used.contains(&mount.backend)
                && original
                    .iter()
                    .filter(|m| m.backend == mount.backend)
                    .count()
                    == 1
            {
                mount.backend.clone()
            } else {
                format!("mount-{}", &digest[..16])
            };
            if used.insert(candidate.clone()) {
                mount.domain = Some(candidate);
                changed = true;
            }
        }
        changed
    }

    pub fn local_root(root: impl Into<String>) -> Self {
        let root = root.into();
        Self {
            // The backend is rooted at `root` itself so listing `/`
            // returns `root`'s contents rather than the entire
            // filesystem.
            backend: vec![BackendDefinition {
                id: "default".into(),
                config: BackendConfig::local(&root),
            }],
            mount: vec![MountDefinition {
                domain: None,
                path: "/".into(),
                backend: "default".into(),
                source: "/".into(),
                read_only: false,
            }],
        }
    }
}

#[derive(Clone)]
struct Mount {
    /// VFS-side prefix owned by this mount, such as `/data/ldsc`.
    ///
    /// `find` matches incoming paths against mounts by longest prefix, so a
    /// deeper mount can override a broader `/` mount.
    virtual_prefix: Path,

    /// Backend-side prefix appended after the virtual suffix is removed.
    ///
    /// `/data/ldsc/foo.parquet` with `source_prefix = panels/ldsc` resolves to
    /// backend key `panels/ldsc/foo.parquet`.
    source_prefix: Path,

    /// The backend wrapped as a DataFusion `ObjectStore`.
    ///
    /// Used by `MountedObjectStore`'s `get/list/put/delete` implementation for
    /// DataFusion reads and writes routed through this mount.
    store: Arc<dyn ObjectStore>,

    /// Clone of the backend's OpenDAL operator. Used by callers that need
    /// raw opendal access (e.g. the agent-facing `OpendalFileStorage`
    /// wrapper, which exposes an OpenDAL-style surface). Wrapped in
    /// `Arc` so cloning the outer [`MountedObjectStore`] is cheap.
    backend_op: Arc<opendal::Operator>,

    /// Whether mutations through this mount are rejected. Read access remains
    /// allowed when true.
    read_only: bool,

    /// The original declarative entry from `vfs.toml`, retained for
    /// introspection APIs such as `mount_list` and mount-definition equality.
    definition: MountDefinition,
}

/// Handle returned by [`MountedObjectStore::handle_for`]. Exposes the
/// minimal information an external caller needs to dispatch a path
/// through the mount table: which mount owns it, the underlying backend
/// operator, and whether the mount is read-only.
#[derive(Clone)]
pub struct MountHandle {
    pub definition: MountDefinition,
    pub(crate) backend_op: Arc<opendal::Operator>,
    pub read_only: bool,
    /// Backend-relative key that `definition.source` maps to inside the
    /// backend operator. Mirrors `Mount::source_prefix`; callers that
    /// dispatch to `backend_op` must prepend this to the virtual suffix.
    pub source_prefix: Path,
}

impl MountHandle {
    /// Return the suffix of `path` relative to this mount point.
    pub fn relative_path(&self, path: &Path) -> String {
        let mount_path =
            Path::parse(self.definition.path.trim_end_matches('/')).unwrap_or(Path::ROOT);
        path.prefix_match(&mount_path)
            .map(|parts| {
                parts
                    .map(|part| part.as_ref().to_string())
                    .collect::<Vec<_>>()
                    .join("/")
            })
            .unwrap_or_else(|| path.as_ref().trim_matches('/').to_string())
    }
}

/// Resolve a mount's declarative source path to a backend key.
fn backend_source_key(config: &BackendConfig, source: &str) -> Result<String, String> {
    let trimmed = source.trim();
    if trimmed.is_empty() || trimmed == "/" {
        return Ok(String::new());
    }

    match config {
        BackendConfig::Local { root } => {
            let root = lexical_absolute(PathBuf::from(root));
            let source_path = PathBuf::from(trimmed);
            let source_abs = if source_path.is_absolute() {
                lexical_absolute(source_path)
            } else {
                lexical_absolute(root.join(source_path))
            };
            source_abs
                .strip_prefix(&root)
                .map(|relative| relative.to_string_lossy().to_string())
                .map_err(|_| {
                    format!(
                        "local source '{}' is outside backend root '{}'",
                        trimmed,
                        root.display()
                    )
                })
        }
        BackendConfig::Unsupported {} => Err("unsupported VFS backend type".into()),
        BackendConfig::S3 { .. } | BackendConfig::Oss { .. } => {
            Ok(trimmed.trim_start_matches('/').to_string())
        }
    }
}

/// Lexically normalize a path without resolving symlinks or requiring it to
/// exist. Mount validation must remain usable for paths created later.
fn lexical_absolute(path: PathBuf) -> PathBuf {
    let absolute = if path.is_absolute() {
        path
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            std::path::Component::ParentDir => {
                normalized.pop();
            }
            std::path::Component::CurDir => {}
            component => normalized.push(component.as_os_str()),
        }
    }
    normalized
}

fn permission_error(message: String) -> ObjectStoreError {
    ObjectStoreError::NotSupported {
        source: message.into(),
    }
}

/// A prefix-routed `ObjectStore`.
///
/// Paths are matched against the longest virtual prefix, rewritten to the
/// backend key, and forwarded to that backend's opendal-backed store. Reads
/// are open; only `read_only` mounts restrict writes.
#[derive(Clone, Default)]
pub struct MountedObjectStore {
    mounts: Arc<RwLock<Vec<Mount>>>,
}

impl MountedObjectStore {
    pub fn from_manifest(manifest: &VfsManifest) -> Result<Self, MountError> {
        let mut backends = HashMap::new();
        for definition in &manifest.backend {
            if backends.insert(definition.id.clone(), definition).is_some() {
                return Err(MountError::DuplicateBackend(definition.id.clone()));
            }
        }

        let mut built_backends: HashMap<String, Arc<opendal::Operator>> = HashMap::new();
        for definition in &manifest.backend {
            // Retired backends are only an error once a mount needs them.
            if matches!(definition.config, BackendConfig::Unsupported {}) {
                continue;
            }
            let operator =
                definition
                    .config
                    .build()
                    .map_err(|source| MountError::BuildBackend {
                        id: definition.id.clone(),
                        source,
                    })?;
            built_backends.insert(definition.id.clone(), Arc::new(operator));
        }

        let mut mounts = Vec::new();
        let mut seen_mount_paths = HashMap::new();
        let mut seen_domains = HashMap::new();
        for definition in &manifest.mount {
            if !definition.path.starts_with('/') {
                return Err(MountError::InvalidMountPath(definition.path.clone()));
            }
            if let Some(domain) = &definition.domain {
                if !crate::uri::valid_domain_name(domain) {
                    return Err(MountError::Config(format!(
                        "mount '{}': invalid domain name '{domain}'",
                        definition.path
                    )));
                }
                if domain == "local"
                    && (definition.path != "/"
                        || !backends.get(&definition.backend).is_some_and(|backend| {
                            matches!(backend.config, BackendConfig::Local { .. })
                        }))
                {
                    return Err(MountError::Config(
                        "local domain is reserved for the coordinator's local root mount".into(),
                    ));
                }
                if seen_domains
                    .insert(domain.clone(), definition.path.clone())
                    .is_some()
                {
                    return Err(MountError::Config(format!(
                        "domain '{domain}' is declared by more than one mount"
                    )));
                }
            }
            let backend =
                backends
                    .get(&definition.backend)
                    .ok_or_else(|| MountError::UnknownBackend {
                        path: definition.path.clone(),
                        backend: definition.backend.clone(),
                    })?;
            // Writability is declared per mount: publishing and retained
            // namespaces opt into `read_only` explicitly.
            let operator = built_backends
                .get(&definition.backend)
                .cloned()
                .ok_or_else(|| MountError::BuildBackend {
                    id: definition.backend.clone(),
                    source: opendal::Error::new(
                        opendal::ErrorKind::ConfigInvalid,
                        "unsupported VFS backend type",
                    ),
                })?;
            // Share the same operator between the DataFusion-side
            // `store` (which already wraps it as an ObjectStore) and
            // the OpenDAL-side `backend_op` exposed via MountHandle.
            // Cloning the Operator is cheap (Arc inside).
            let store: Arc<dyn ObjectStore> =
                Arc::new(OpendalFileStorage::from_operator((*operator).clone()));
            if seen_mount_paths
                .insert(definition.path.clone(), mounts.len())
                .is_some()
            {
                return Err(MountError::DuplicateMount(definition.path.clone()));
            }
            let virtual_prefix = Path::parse(&definition.path).map_err(|e| {
                MountError::Config(format!("mount path '{}': {e}", definition.path))
            })?;
            let source_key = backend_source_key(&backend.config, &definition.source)
                .map_err(|e| MountError::Config(format!("mount '{}': {e}", definition.path)))?;
            let source_prefix = Path::parse(&source_key).map_err(|e| {
                MountError::Config(format!("mount source '{}': {e}", definition.source))
            })?;

            mounts.push(Mount {
                virtual_prefix,
                source_prefix,
                store,
                backend_op: operator,
                read_only: definition.read_only,
                definition: definition.clone(),
            });
        }

        // Longest prefix first. This makes nested mounts override a root mount.
        mounts.sort_by(|a, b| {
            b.virtual_prefix
                .as_ref()
                .len()
                .cmp(&a.virtual_prefix.as_ref().len())
                .then_with(|| a.virtual_prefix.as_ref().cmp(b.virtual_prefix.as_ref()))
        });
        Ok(Self {
            mounts: Arc::new(RwLock::new(mounts)),
        })
    }

    pub fn mount_paths(&self) -> Vec<String> {
        self.mounts
            .read()
            .expect("VFS mount lock poisoned")
            .iter()
            .map(|m| m.definition.path.clone())
            .collect()
    }

    /// The virtual mount prefix of the mount declaring `domain`. Addresses
    /// spelled `<domain>://rest` resolve against this prefix.
    pub fn domain_prefix(&self, domain: &str) -> Option<String> {
        self.mounts
            .read()
            .expect("VFS mount lock poisoned")
            .iter()
            .find(|m| m.definition.domain.as_deref() == Some(domain))
            .map(|m| m.definition.path.clone())
    }

    fn find(&self, path: &Path) -> Option<Mount> {
        self.mounts
            .read()
            .expect("VFS mount lock poisoned")
            .iter()
            .find(|mount| path.prefix_matches(&mount.virtual_prefix))
            .cloned()
    }

    /// Public-facing mount lookup. Returns a [`MountHandle`] for the
    /// mount whose virtual prefix is the longest match against `path`,
    /// or `None` if no mount covers the path.
    ///
    /// Use this from wrappers that need raw OpenDAL access (e.g. the
    /// agent's `vfs` tool); for DataFusion SQL routing use the
    /// [`ObjectStore`] impl directly.
    pub fn handle_for(&self, path: &Path) -> Option<MountHandle> {
        self.find(path).map(|m| MountHandle {
            definition: m.definition.clone(),
            backend_op: m.backend_op.clone(),
            read_only: m.read_only,
            source_prefix: m.source_prefix.clone(),
        })
    }

    /// Returns a snapshot of every mount's declarative definition, in
    /// the same longest-prefix-first order used internally.
    pub fn mount_definitions(&self) -> Vec<MountDefinition> {
        self.mounts
            .read()
            .expect("VFS mount lock poisoned")
            .iter()
            .map(|m| m.definition.clone())
            .collect()
    }

    /// Add a storage namespace. Existing paths cannot be rebound or
    /// shadowed, including nested mounts.
    pub fn add_data_mount(&self, manifest: &VfsManifest) -> Result<(), MountError> {
        let additions = Self::from_manifest(manifest)?;
        let additions = additions
            .mounts
            .read()
            .map_err(|_| MountError::Config("VFS mount lock poisoned".into()))?;
        let mut mounts = self
            .mounts
            .write()
            .map_err(|_| MountError::Config("VFS mount lock poisoned".into()))?;
        for addition in additions.iter() {
            if let Some(domain) = &addition.definition.domain
                && mounts
                    .iter()
                    .any(|old| old.definition.domain.as_ref() == Some(domain))
            {
                return Err(MountError::Config(format!(
                    "domain '{domain}' is already mounted"
                )));
            }
            if addition.definition.path == "/"
                || mounts.iter().any(|old| {
                    old.definition.path == addition.definition.path
                        || old.virtual_prefix.prefix_matches(&addition.virtual_prefix)
                        || (addition.virtual_prefix.prefix_matches(&old.virtual_prefix)
                            && old.definition.path != "/")
                })
            {
                return Err(MountError::Config(
                    "data source would shadow an existing namespace".into(),
                ));
            }
        }
        mounts.extend(additions.iter().cloned());
        mounts.sort_by_key(|m| std::cmp::Reverse(m.virtual_prefix.as_ref().len()));
        Ok(())
    }

    /// Remove exact mount paths.
    pub fn remove_data_mounts(&self, paths: &[String]) -> Result<(), MountError> {
        let mut mounts = self
            .mounts
            .write()
            .map_err(|_| MountError::Config("VFS mount lock poisoned".into()))?;
        for path in paths {
            if path == "/" || !mounts.iter().any(|mount| mount.definition.path == *path) {
                return Err(MountError::Config(format!(
                    "cannot remove data mount '{path}'"
                )));
            }
        }
        mounts.retain(|mount| !paths.contains(&mount.definition.path));
        Ok(())
    }

    fn resolve(&self, path: &Path) -> Result<(Mount, Path), ObjectStoreError> {
        let mount = self.find(path).ok_or_else(|| not_mounted(path))?;
        let suffix = path
            .prefix_match(&mount.virtual_prefix)
            .map(|parts| {
                parts
                    .map(|part| part.as_ref().to_string())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let mut remote = mount.source_prefix.clone();
        for part in suffix {
            remote = remote.join(part);
        }
        Ok((mount, remote))
    }

    /// The only surviving access rule: read-only mounts reject writes.
    fn authorize(&self, path: &Path, write: bool) -> Result<(), ObjectStoreError> {
        let mount = self.find(path).ok_or_else(|| not_mounted(path))?;
        if mount.read_only && write {
            return Err(permission_error(format!(
                "mount '{}' is read-only",
                mount.definition.path
            )));
        }
        Ok(())
    }
}

impl fmt::Display for MountedObjectStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MountedObjectStore({} mounts)", self.mount_paths().len())
    }
}

impl fmt::Debug for MountedObjectStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MountedObjectStore")
            .field("mounts", &self.mount_paths())
            .finish()
    }
}

fn not_mounted(path: &Path) -> ObjectStoreError {
    ObjectStoreError::Generic {
        store: "vfs",
        source: format!("path '{}' is not covered by a VFS mount", path).into(),
    }
}

#[async_trait::async_trait]
impl ObjectStore for MountedObjectStore {
    async fn put_opts(
        &self,
        location: &Path,
        payload: PutPayload,
        opts: PutOptions,
    ) -> Result<PutResult> {
        self.authorize(location, true)?;
        let (mount, remote) = self.resolve(location).map_err(|_| not_mounted(location))?;
        mount.store.put_opts(&remote, payload, opts).await
    }

    async fn put_multipart_opts(
        &self,
        location: &Path,
        opts: PutMultipartOptions,
    ) -> Result<Box<dyn MultipartUpload>> {
        self.authorize(location, true)?;
        self.authorize(location, false)?;
        let (mount, remote) = self.resolve(location).map_err(|_| not_mounted(location))?;
        mount.store.put_multipart_opts(&remote, opts).await
    }

    async fn get_opts(&self, location: &Path, options: GetOptions) -> Result<GetResult> {
        self.authorize(location, false)?;
        let (mount, remote) = self.resolve(location).map_err(|_| not_mounted(location))?;
        let result = mount.store.get_opts(&remote, options).await?;
        let GetResult {
            payload,
            mut meta,
            range,
            attributes,
        } = result;
        meta.location = location.clone();
        Ok(GetResult {
            payload,
            meta,
            range,
            attributes,
        })
    }

    fn list(
        &self,
        prefix: Option<&Path>,
    ) -> BoxStream<'static, Result<ObjectMeta, ObjectStoreError>> {
        let Some(prefix) = prefix else {
            return futures::stream::iter([Err(not_mounted(&Path::ROOT))]).boxed();
        };
        if let Err(error) = self.authorize(prefix, false) {
            return futures::stream::iter([Err(error)]).boxed();
        }
        let Ok((mount, remote)) = self.resolve(prefix) else {
            return futures::stream::iter([Err(not_mounted(prefix))]).boxed();
        };
        let mount_prefix = mount.virtual_prefix.clone();
        let source_prefix = mount.source_prefix.clone();
        let authorization = self.clone();

        mount
            .store
            .list(Some(&remote))
            .filter_map(move |meta| {
                let authorized = match meta {
                    Err(error) => Some(Err(error)),
                    Ok(mut meta) => {
                        match remap_location(&meta.location, &source_prefix, &mount_prefix) {
                            Err(error) => Some(Err(error)),
                            Ok(location) => {
                                meta.location = location;
                                authorization
                                    .authorize(&meta.location, false)
                                    .is_ok()
                                    .then_some(Ok(meta))
                            }
                        }
                    }
                };
                futures::future::ready(authorized)
            })
            .boxed()
    }

    async fn list_with_delimiter(&self, prefix: Option<&Path>) -> Result<ListResult> {
        let Some(prefix) = prefix else {
            return Err(not_mounted(&Path::ROOT));
        };
        self.authorize(prefix, false)
            .map_err(|_| not_mounted(prefix))?;
        let (mount, remote) = self.resolve(prefix).map_err(|_| not_mounted(prefix))?;
        let result = mount.store.list_with_delimiter(Some(&remote)).await?;
        let mount_prefix = mount.virtual_prefix.clone();
        let source_prefix = mount.source_prefix.clone();

        let objects = result
            .objects
            .into_iter()
            .filter_map(|mut meta| {
                match remap_location(&meta.location, &source_prefix, &mount_prefix) {
                    Err(error) => Some(Err(error)),
                    Ok(location) => {
                        meta.location = location;
                        self.authorize(&meta.location, false)
                            .is_ok()
                            .then_some(Ok(meta))
                    }
                }
            })
            .collect::<Result<Vec<_>, ObjectStoreError>>()?;
        let common_prefixes = result
            .common_prefixes
            .into_iter()
            .filter_map(
                |location| match remap_location(&location, &source_prefix, &mount_prefix) {
                    Err(error) => Some(Err(error)),
                    Ok(location) => self
                        .authorize(&location, false)
                        .is_ok()
                        .then_some(Ok(location)),
                },
            )
            .collect::<Result<Vec<_>, ObjectStoreError>>()?;

        Ok(ListResult {
            objects,
            common_prefixes,
        })
    }

    fn delete_stream(
        &self,
        locations: BoxStream<'static, Result<Path, ObjectStoreError>>,
    ) -> BoxStream<'static, Result<Path, ObjectStoreError>> {
        let this = self.clone();
        locations
            .and_then(move |location| {
                let this = this.clone();
                async move {
                    this.authorize(&location, true)?;
                    let (mount, remote) = this
                        .resolve(&location)
                        .map_err(|_| not_mounted(&location))?;
                    mount.store.delete(&remote).await?;
                    Ok(location)
                }
            })
            .boxed()
    }

    async fn copy_opts(&self, from: &Path, to: &Path, options: CopyOptions) -> Result<()> {
        self.authorize(to, true)?;
        self.authorize(from, false)?;
        let (from_mount, from_remote) = self.resolve(from).map_err(|_| not_mounted(from))?;
        let (to_mount, to_remote) = self.resolve(to).map_err(|_| not_mounted(to))?;
        if !Arc::ptr_eq(&from_mount.store, &to_mount.store) {
            return Err(ObjectStoreError::NotSupported {
                source: "cross-mount copy is not implemented".into(),
            });
        }
        from_mount
            .store
            .copy_opts(&from_remote, &to_remote, options)
            .await
    }
}

fn remap_location(
    source: &Path,
    source_prefix: &Path,
    virtual_prefix: &Path,
) -> Result<Path, ObjectStoreError> {
    let suffix = source
        .prefix_match(source_prefix)
        .map(|parts| {
            parts
                .map(|part| part.as_ref().to_string())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let mut path = virtual_prefix.clone();
    for part in suffix {
        path = path.join(part);
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use object_store::ObjectStoreExt;

    #[test]
    fn dynamic_domain_collision_does_not_publish_any_mount() {
        let mut base = VfsManifest::local_root("/tmp");
        base.mount[0].domain = Some("shared".into());
        let store = MountedObjectStore::from_manifest(&base).unwrap();
        let mut addition = VfsManifest::local_root("/tmp");
        addition.mount[0].path = "/added".into();
        addition.mount[0].domain = Some("shared".into());
        assert!(store.add_data_mount(&addition).is_err());
        assert_eq!(store.mount_paths(), vec!["/"]);
        addition.mount[0].domain = Some("new-domain".into());
        store.add_data_mount(&addition).unwrap();
        assert_eq!(store.domain_prefix("new-domain").as_deref(), Some("/added"));
    }

    #[test]
    fn legacy_domain_assignment_is_stable_and_idempotent() {
        let source = "[[backend]]\nid='local-root'\ntype='local'\nroot='/tmp'\n[[backend]]\nid='shared'\ntype='s3'\nbucket='fixture'\nregion='us-east-1'\naccess_key_id='dummy'\nsecret_access_key='dummy'\n[[mount]]\npath='/'\nbackend='local-root'\nsource='/'\n[[mount]]\npath='/a'\nbackend='shared'\nsource='a'\n[[mount]]\npath='/b'\nbackend='shared'\nsource='b'\n";
        let mut manifest = VfsManifest::from_toml(source).unwrap();
        let mut reversed = manifest.clone();
        reversed.mount.reverse();
        assert!(manifest.migrate_domains());
        assert!(reversed.migrate_domains());
        assert!(!manifest.migrate_domains());
        for mount in &manifest.mount {
            assert_eq!(
                mount.domain,
                reversed
                    .mount
                    .iter()
                    .find(|m| m.path == mount.path)
                    .unwrap()
                    .domain
            );
            assert!(crate::uri::valid_domain_name(
                mount.domain.as_deref().unwrap()
            ));
        }
        assert_eq!(manifest.mount[0].domain.as_deref(), Some("local"));
        assert_ne!(manifest.mount[1].domain, manifest.mount[2].domain);
    }

    fn nested_manifest(root: &std::path::Path, nested: &std::path::Path) -> VfsManifest {
        VfsManifest {
            backend: vec![
                BackendDefinition {
                    id: "default".into(),
                    config: BackendConfig::local("/"),
                },
                BackendDefinition {
                    id: "nested".into(),
                    config: BackendConfig::local("/"),
                },
            ],
            mount: vec![
                MountDefinition {
                    domain: None,
                    path: "/".into(),
                    backend: "default".into(),
                    source: root.to_string_lossy().to_string(),
                    read_only: false,
                },
                MountDefinition {
                    domain: None,
                    path: "/data/panels".into(),
                    backend: "nested".into(),
                    source: nested.join("remote-prefix").to_string_lossy().to_string(),
                    read_only: true,
                },
            ],
        }
    }

    #[tokio::test]
    async fn longest_mount_rewrites_paths_and_lists_virtual_locations() {
        let root = tempfile::tempdir().unwrap();
        let nested = tempfile::tempdir().unwrap();
        let manifest = nested_manifest(root.path(), nested.path());
        let vfs = MountedObjectStore::from_manifest(&manifest).unwrap();

        // Physical backend key includes the mounted source; VFS callers do not.
        OpendalFileStorage::new(nested.path())
            .resolve("/remote-prefix/panel.parquet")
            .write("remote-prefix/panel.parquet", b"panel".to_vec())
            .await
            .unwrap();

        let location = Path::parse("/data/panels/panel.parquet").unwrap();
        let bytes = vfs.get(&location).await.unwrap().bytes().await.unwrap();
        assert_eq!(bytes.as_ref(), b"panel");

        let prefix = Path::parse("/data/panels/").unwrap();
        let metas: Vec<_> = vfs.list(Some(&prefix)).collect().await;
        assert_eq!(metas.len(), 1);
        assert_eq!(
            metas[0].as_ref().unwrap().location.as_ref(),
            "data/panels/panel.parquet"
        );

        let listed = vfs.list_with_delimiter(Some(&prefix)).await.unwrap();
        assert_eq!(listed.objects.len(), 1);
        assert_eq!(
            listed.objects[0].location.as_ref(),
            "data/panels/panel.parquet"
        );
    }

    #[tokio::test]
    async fn root_mount_reads_and_nested_mount_rejects_writes() {
        let root = tempfile::tempdir().unwrap();
        let nested = tempfile::tempdir().unwrap();
        let manifest = nested_manifest(root.path(), nested.path());
        let vfs = MountedObjectStore::from_manifest(&manifest).unwrap();

        let root_file = Path::parse("/scratch.txt").unwrap();
        vfs.put(&root_file, b"root".to_vec().into()).await.unwrap();
        assert_eq!(
            vfs.get(&root_file)
                .await
                .unwrap()
                .bytes()
                .await
                .unwrap()
                .as_ref(),
            b"root"
        );

        let nested_file = Path::parse("/data/panels/new.parquet").unwrap();
        assert!(
            vfs.put(&nested_file, b"forbidden".to_vec().into())
                .await
                .is_err()
        );
    }

    #[test]
    fn local_source_outside_backend_root_is_rejected() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let manifest = VfsManifest {
            backend: vec![BackendDefinition {
                id: "local".into(),
                config: BackendConfig::local(root.path().to_string_lossy().to_string()),
            }],
            mount: vec![MountDefinition {
                domain: None,
                path: "/outside".into(),
                backend: "local".into(),
                source: outside.path().to_string_lossy().to_string(),
                read_only: true,
            }],
        };
        assert!(matches!(
            MountedObjectStore::from_manifest(&manifest),
            Err(MountError::Config(_))
        ));
    }

    #[test]
    fn duplicate_mounts_are_rejected() {
        let root = tempfile::tempdir().unwrap();
        let backend = BackendDefinition {
            id: "default".into(),
            config: BackendConfig::local(root.path().to_string_lossy().to_string()),
        };
        let mount = MountDefinition {
            domain: None,
            path: "/data".into(),
            backend: "default".into(),
            source: "/".into(),
            read_only: false,
        };
        let manifest = VfsManifest {
            backend: vec![backend],
            mount: vec![mount.clone(), mount],
        };
        assert!(matches!(
            MountedObjectStore::from_manifest(&manifest),
            Err(MountError::DuplicateMount(_))
        ));
    }
}

#[cfg(test)]
mod single_file_tests {
    use super::*;
    use object_store::ObjectStoreExt;

    #[tokio::test]
    async fn single_local_file_can_be_mounted_at_virtual_path() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("panel.parquet");
        std::fs::write(&source, b"single").unwrap();

        let manifest = VfsManifest {
            backend: vec![BackendDefinition {
                id: "local".into(),
                config: BackendConfig::local("/"),
            }],
            mount: vec![MountDefinition {
                domain: None,
                path: "/data/panel.parquet".into(),
                backend: "local".into(),
                source: source.to_string_lossy().to_string(),
                read_only: true,
            }],
        };
        let vfs = MountedObjectStore::from_manifest(&manifest).unwrap();
        let path = Path::parse("/data/panel.parquet").unwrap();

        assert_eq!(
            vfs.get(&path)
                .await
                .unwrap()
                .bytes()
                .await
                .unwrap()
                .as_ref(),
            b"single"
        );
        assert!(vfs.put(&path, b"new".to_vec().into()).await.is_err());
    }
}

#[cfg(test)]
mod unsupported_backend_tests {
    use super::*;

    #[test]
    fn retired_backend_types_parse_but_cannot_be_built_or_mounted() {
        let parsed = VfsManifest::from_toml(
            "[[backend]]\nid='old'\ntype='ssh'\nalias='fixture'\nroot='/share'\n",
        )
        .unwrap();
        assert_eq!(parsed.backend[0].config, BackendConfig::Unsupported {});
        assert!(parsed.backend[0].config.build().is_err());

        // Listing the retired backend without mounting it keeps the manifest usable;
        // only a mount that needs it is refused.
        let mut local = VfsManifest::local_root("/tmp");
        local.backend.push(BackendDefinition {
            id: "old".into(),
            config: BackendConfig::Unsupported {},
        });
        assert_eq!(
            MountedObjectStore::from_manifest(&local)
                .unwrap()
                .mount_paths(),
            vec!["/"]
        );

        let mounted = VfsManifest {
            backend: vec![BackendDefinition {
                id: "old".into(),
                config: BackendConfig::Unsupported {},
            }],
            mount: vec![MountDefinition {
                domain: None,
                path: "/old".into(),
                backend: "old".into(),
                source: "/".into(),
                read_only: true,
            }],
        };
        assert!(matches!(
            MountedObjectStore::from_manifest(&mounted),
            Err(MountError::BuildBackend { .. })
        ));
    }
}
