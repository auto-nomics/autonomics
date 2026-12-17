//! ACP workspaces: the directories harness sessions run in.
//!
//! A workspace is one directory plus the mounts a session there is given.
//! Three kinds exist:
//!
//! * `managed`: a research workspace under `<workspaces_dir>/<slug>/` with a
//!   standard layout (`inputs/`, `work/`, `outputs/` and a manifest). The
//!   directory is the daemon's data directory's `workspaces/`, so the built-in
//!   agent's `fs` tool reads a harness's `outputs/` without a copy.
//! * `local`: a directory on the host that the user registered. It is never
//!   deleted by Autonomics.
//! * `worktree`: a Git worktree derived from a local workspace, kept under
//!   `<state_dir>/worktrees/<parent id>/<branch slug>/`.
//!
//! Sessions keep the workspace's effect on them: its mounts are merged into
//! their additional directories, and the paths they may not edit without
//! asking are stored on the session row.

pub mod git;
mod outputs;

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use local_fs::{LocalFsError, workspace::WorkspaceFiles};
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, broadcast};

use crate::error::{AcpError, Result};
use crate::storage::{AcpStorage, StoredSessionRow};
use crate::types::{AcpGatewayEvent, McpAccessMode, PermissionMode};

pub use outputs::{ProducedOutput, WorkspaceOutput};

/// The read-only entry directory of a managed workspace.
pub const INPUTS_DIR: &str = "inputs";
/// The scratch directory of a managed workspace, cleared by `clean`.
pub const WORK_DIR: &str = "work";
/// Where a managed workspace's deliverables go.
pub const OUTPUTS_DIR: &str = "outputs";
/// The machine-readable description of a managed workspace.
pub const MANIFEST_FILE: &str = "AUTONOMICS_MANIFEST.json";

/// How a workspace's directory came to be.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub enum WorkspaceKind {
    #[default]
    Managed,
    Local,
    Worktree,
}

impl WorkspaceKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Managed => "managed",
            Self::Local => "local",
            Self::Worktree => "worktree",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw.trim() {
            "managed" => Self::Managed,
            "worktree" => Self::Worktree,
            _ => Self::Local,
        }
    }
}

/// Whether a harness session may change a mounted directory without asking.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub enum MountAccess {
    #[default]
    ReadOnly,
    ReadWrite,
}

/// Where a mounted directory comes from.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub enum MountSource {
    /// A directory on this machine.
    #[default]
    #[serde(rename = "external_dir")]
    ExternalDir,
    /// Another registered workspace.
    #[serde(rename = "linked_workspace")]
    LinkedWorkspace { workspace_id: String },
    /// A version of a dataset in the data pool. Reserved: none can be added
    /// until the data pool exists.
    #[serde(rename = "data_pool")]
    DataPool {
        dataset_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<String>,
    },
}

/// One directory a workspace's sessions are given.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct WorkspaceMount {
    /// Absolute host path, with symlinks resolved.
    pub path: String,
    /// Name under a managed workspace's `inputs/`. A read-only mount without
    /// one gets the directory's own name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    #[serde(default)]
    pub access: MountAccess,
    #[serde(default)]
    pub source: MountSource,
    /// Whether sessions scan the directory for skills.
    #[serde(default)]
    pub link_skills: bool,
    /// A line for the manifest and the session's prompt header.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// One row of `acp_workspaces`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct Workspace {
    pub id: String,
    pub name: String,
    pub slug: String,
    pub kind: WorkspaceKind,
    /// Absolute host path, with symlinks resolved.
    pub root_path: String,
    /// The local workspace a worktree was derived from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_workspace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_branch: Option<String>,
    #[serde(default)]
    pub mounts: Vec<WorkspaceMount>,
    /// What a new session in this workspace uses unless asked otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_harness_id: Option<String>,
    pub permission_mode: PermissionMode,
    pub mcp_access: McpAccessMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standing_instructions: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wiki_entry_id: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    pub pinned: bool,
    pub archived: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_by_agent: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl Workspace {
    /// Paths inside the workspace that its file operations never change.
    pub fn protected_paths(&self) -> Vec<String> {
        let mut paths = vec![".git".to_owned()];
        if self.kind == WorkspaceKind::Managed {
            paths.push(INPUTS_DIR.to_owned());
            paths.push(MANIFEST_FILE.to_owned());
        }
        paths
    }
}

/// A workspace to create.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct CreateWorkspaceInput {
    pub name: String,
    #[serde(default = "default_kind")]
    pub kind: WorkspaceKind,
    /// The directory to register. Required for a local workspace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_path: Option<String>,
    #[serde(default)]
    pub mounts: Vec<WorkspaceMount>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_harness_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<PermissionMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_access: Option<McpAccessMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standing_instructions: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wiki_entry_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_by_agent: Option<String>,
}

fn default_kind() -> WorkspaceKind {
    WorkspaceKind::Managed
}

/// Changes to a workspace. A field left out keeps its value; a field set to
/// `null` clears it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct UpdateWorkspaceInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mounts: Option<Vec<WorkspaceMount>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_harness_id: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<PermissionMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_access: Option<McpAccessMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standing_instructions: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wiki_entry_id: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived: Option<bool>,
}

/// A Git worktree to derive from a workspace that is in a repository.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct CreateWorktreeInput {
    /// The branch to create, or to check out when `reuse_branch` is set.
    pub branch: String,
    /// What the new branch starts from. `HEAD` when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_branch: Option<String>,
    #[serde(default)]
    pub reuse_branch: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// What deleting a workspace does to its directory.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct DeleteWorkspaceOptions {
    /// Remove a managed workspace's directory. A local workspace's directory
    /// is never removed.
    #[serde(default)]
    pub delete_files: bool,
    /// Remove a worktree although it has uncommitted changes.
    #[serde(default)]
    pub force: bool,
    /// Also delete a worktree's branch.
    #[serde(default)]
    pub delete_branch: bool,
}

/// What a workspace adds to a session opened in it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionScope {
    /// Directories the harness is given beyond its working directory.
    pub additional_dirs: Vec<String>,
    /// Directories a permission request may read but never change unasked.
    pub read_only_dirs: Vec<String>,
    /// Directories the harness scans for skills.
    pub skill_roots: Vec<String>,
    /// The session's standing instructions, behind the workspace's.
    pub standing_instructions: Option<String>,
}

/// Fold a workspace into a session's own settings.
pub fn session_scope(
    additional_dirs: &[String],
    linked_skill_roots: &[String],
    standing_instructions: Option<&str>,
    workspace: Option<&Workspace>,
) -> SessionScope {
    let mut scope = SessionScope {
        additional_dirs: additional_dirs.to_vec(),
        read_only_dirs: Vec::new(),
        skill_roots: linked_skill_roots.to_vec(),
        standing_instructions: None,
    };
    let Some(workspace) = workspace else {
        scope.standing_instructions = non_empty(standing_instructions).map(ToOwned::to_owned);
        return scope;
    };
    if workspace.kind == WorkspaceKind::Managed {
        scope
            .read_only_dirs
            .push(join(&workspace.root_path, INPUTS_DIR));
    }
    for mount in &workspace.mounts {
        push_unique(&mut scope.additional_dirs, &mount.path);
        if mount.access == MountAccess::ReadOnly {
            push_unique(&mut scope.read_only_dirs, &mount.path);
        }
        if mount.link_skills {
            push_unique(&mut scope.skill_roots, &mount.path);
        }
    }
    let workspace_standing = non_empty(workspace.standing_instructions.as_deref());
    let mut session_standing = non_empty(standing_instructions);
    // A session's stored instructions are this same merge, so the
    // workspace's part is not added twice when its mounts change.
    if let (Some(workspace_text), Some(session_text)) = (workspace_standing, session_standing)
        && let Some(rest) = session_text.strip_prefix(workspace_text)
    {
        session_standing = non_empty(Some(rest));
    }
    scope.standing_instructions = match (workspace_standing, session_standing) {
        (Some(a), Some(b)) => Some(format!("{a}\n\n{b}")),
        (Some(a), None) => Some(a.to_owned()),
        (None, b) => b.map(ToOwned::to_owned),
    };
    scope
}

/// A directory name for a managed workspace or a worktree branch.
pub fn slugify(raw: &str) -> String {
    let mut slug = String::new();
    for c in raw.trim().chars() {
        let c = if c.is_alphanumeric() || matches!(c, '.' | '_' | '-') {
            c
        } else {
            '-'
        };
        if c == '-' && slug.ends_with('-') {
            continue;
        }
        slug.push(c);
    }
    // Leading and trailing dots and dashes would make a hidden or odd name.
    let edge = |c: char| c == '-' || c == '.';
    let mut slug = slug.trim_matches(edge).to_owned();
    slug.truncate(
        slug.char_indices()
            .take(48)
            .last()
            .map_or(0, |(i, c)| i + c.len_utf8()),
    );
    let slug = slug.trim_matches(edge);
    if slug.is_empty() {
        "workspace".to_owned()
    } else {
        slug.to_owned()
    }
}

/// Why a name cannot be used under `inputs/`.
pub fn alias_problem(alias: &str) -> Option<&'static str> {
    if alias.is_empty() || alias.len() > 128 {
        return Some("is empty or longer than 128 bytes");
    }
    if matches!(alias, "." | "..") {
        return Some("is a relative path");
    }
    if alias
        .chars()
        .any(|c| c.is_control() || matches!(c, '/' | '\\' | ':'))
    {
        return Some("has a separator or a control character");
    }
    None
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default()
}

/// A workspace file operation's failure, as the ACP store reports it.
pub(crate) fn fs_error(error: LocalFsError) -> AcpError {
    AcpError::Storage(error.to_string())
}

/// `path` as it is stored: absolute, with symlinks resolved when it exists.
fn shown(path: &Path) -> String {
    path.canonicalize()
        .unwrap_or_else(|_| path.to_path_buf())
        .display()
        .to_string()
}

fn non_empty(raw: Option<&str>) -> Option<&str> {
    raw.map(str::trim).filter(|s| !s.is_empty())
}

fn join(root: &str, name: &str) -> String {
    format!("{}/{name}", root.trim_end_matches('/'))
}

fn push_unique(list: &mut Vec<String>, item: &str) {
    if !list.iter().any(|entry| entry == item) {
        list.push(item.to_owned());
    }
}

fn canonical_dir(raw: &str, what: &str) -> Result<PathBuf> {
    let path = crate::presets::expand_tilde(raw.trim());
    let meta = std::fs::metadata(&path).map_err(|_| {
        AcpError::InvalidConfig(format!("{what} is not a directory: {}", path.display()))
    })?;
    if !meta.is_dir() {
        return Err(AcpError::InvalidConfig(format!(
            "{what} is not a directory: {}",
            path.display()
        )));
    }
    path.canonicalize()
        .map_err(|e| AcpError::InvalidConfig(format!("resolve {}: {e}", path.display())))
}

#[cfg(test)]
mod tests;

/// Workspaces of one ACP store.
pub struct WorkspaceService {
    storage: Arc<AcpStorage>,
    state_dir: PathBuf,
    workspaces_dir: PathBuf,
    events: broadcast::Sender<AcpGatewayEvent>,
    /// Held across directory changes, so two creates never pick one slug.
    dir_lock: Mutex<()>,
}

impl WorkspaceService {
    /// `workspaces_dir` is where managed workspaces live; `state_dir` holds
    /// the worktrees and the manager's other state.
    pub fn new(
        storage: Arc<AcpStorage>,
        state_dir: impl Into<PathBuf>,
        workspaces_dir: impl Into<PathBuf>,
        events: broadcast::Sender<AcpGatewayEvent>,
    ) -> Self {
        Self {
            storage,
            state_dir: state_dir.into(),
            workspaces_dir: workspaces_dir.into(),
            events,
            dir_lock: Mutex::new(()),
        }
    }

    fn announce(&self, workspace: &Workspace, files_changed: bool) {
        let _ = self.events.send(AcpGatewayEvent::WorkspaceUpdated {
            workspace: workspace.clone(),
            files_changed,
        });
    }

    /// Where managed workspaces live.
    pub fn workspaces_dir(&self) -> PathBuf {
        self.workspaces_dir.clone()
    }

    /// Tell listeners that files under a workspace changed, so a file panel
    /// reloads. A change made through [`Self::files`] calls this itself.
    pub fn announce_files_changed(&self, workspace: &Workspace) {
        self.announce(workspace, true);
    }

    /// Where worktrees live, one directory per parent workspace.
    pub fn worktrees_dir(&self) -> PathBuf {
        self.state_dir.join("worktrees")
    }

    pub async fn list(&self, include_archived: bool) -> Result<Vec<Workspace>> {
        self.storage.list_workspaces(include_archived).await
    }

    /// How many sessions each workspace has.
    pub async fn session_counts(&self) -> Result<BTreeMap<String, usize>> {
        self.storage.sessions_per_workspace().await
    }

    pub async fn get(&self, id: &str) -> Result<Workspace> {
        self.storage.get_workspace(id).await?.ok_or_else(|| {
            AcpError::NotFound(if id.is_empty() {
                "workspace not found".to_owned()
            } else {
                format!("workspace `{id}` not found")
            })
        })
    }

    /// Give every session that has none the workspace its working directory
    /// belongs to. A session under the managed directory joins that
    /// workspace; any other joins a local workspace for its directory.
    /// Returns how many sessions were assigned.
    pub async fn backfill_sessions(&self) -> Result<usize> {
        let _guard = self.dir_lock.lock().await;
        let managed_root = self
            .workspaces_dir()
            .canonicalize()
            .unwrap_or_else(|_| self.workspaces_dir());
        let mut assigned = 0;
        for (session_id, cwd) in self.storage.list_sessions_without_workspace().await? {
            let path = PathBuf::from(&cwd);
            // Session directories are stored with symlinks resolved, as are
            // workspace roots.
            let existing = self.storage.find_workspace_by_root(&cwd).await?;
            let workspace = match existing {
                Some(workspace) => workspace,
                None => {
                    let managed = path
                        .strip_prefix(&managed_root)
                        .ok()
                        .is_some_and(|rest| rest.components().count() == 1 && path.is_dir());
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| cwd.clone());
                    let slug = slugify(&name);
                    let workspace = Workspace {
                        id: uuid::Uuid::new_v4().to_string(),
                        name,
                        slug,
                        kind: if managed {
                            WorkspaceKind::Managed
                        } else {
                            WorkspaceKind::Local
                        },
                        root_path: cwd.clone(),
                        parent_workspace_id: None,
                        git_branch: None,
                        base_branch: None,
                        mounts: Vec::new(),
                        default_harness_id: None,
                        permission_mode: PermissionMode::AutoAllowWorkspace,
                        mcp_access: McpAccessMode::default(),
                        standing_instructions: None,
                        wiki_entry_id: None,
                        tags: Vec::new(),
                        pinned: false,
                        archived: false,
                        created_by_agent: None,
                        created_at: now_ms(),
                        updated_at: now_ms(),
                    };
                    self.storage.upsert_workspace(&workspace).await?;
                    workspace
                }
            };
            self.storage
                .set_session_workspace(&session_id, Some(&workspace.id))
                .await?;
            self.sync_session(&session_id, &workspace).await?;
            assigned += 1;
        }
        Ok(assigned)
    }

    /// Create a managed or a local workspace. Worktrees come from
    /// [`Self::create_worktree`].
    pub async fn create(&self, input: &CreateWorkspaceInput) -> Result<Workspace> {
        let _guard = self.dir_lock.lock().await;
        self.create_locked(input, None).await
    }

    /// The managed workspace named `name` at `<workspaces_dir>/<slug>`,
    /// created when it does not exist. A directory already there is adopted:
    /// its files are kept and only the standard layout's missing parts and
    /// the manifest are added. Returns whether the directory was created.
    pub async fn ensure_managed(
        &self,
        name: &str,
        slug: &str,
        created_by_agent: Option<&str>,
    ) -> Result<(Workspace, bool)> {
        if slugify(slug) != slug || alias_problem(slug).is_some() {
            return Err(AcpError::InvalidConfig(format!(
                "`{slug}` is not a usable workspace directory name"
            )));
        }
        let _guard = self.dir_lock.lock().await;
        let root = self.workspaces_dir().join(slug);
        if let Some(existing) = self.storage.find_workspace_by_root(&shown(&root)).await? {
            return Ok((existing, false));
        }
        if root.exists() {
            if !root.is_dir() {
                return Err(AcpError::Conflict(format!(
                    "{} is not a directory",
                    root.display()
                )));
            }
            self.managed_layout(&root)?;
            let workspace = Workspace {
                id: uuid::Uuid::new_v4().to_string(),
                name: name.trim().to_owned(),
                slug: slug.to_owned(),
                kind: WorkspaceKind::Managed,
                root_path: shown(&root),
                created_by_agent: non_empty(created_by_agent).map(ToOwned::to_owned),
                created_at: now_ms(),
                updated_at: now_ms(),
                ..Default::default()
            };
            self.storage.upsert_workspace(&workspace).await?;
            self.write_manifest(&workspace).await?;
            self.announce(&workspace, false);
            return Ok((workspace, false));
        }
        let input = CreateWorkspaceInput {
            name: name.to_owned(),
            created_by_agent: created_by_agent.map(ToOwned::to_owned),
            ..Default::default()
        };
        let workspace = self.create_locked(&input, Some(slug)).await?;
        Ok((workspace, true))
    }

    /// [`Self::create`] with `dir_lock` held. `slug` names the directory of
    /// a managed workspace outright instead of deriving a free one.
    async fn create_locked(
        &self,
        input: &CreateWorkspaceInput,
        slug: Option<&str>,
    ) -> Result<Workspace> {
        let name = input.name.trim();
        if name.is_empty() {
            return Err(AcpError::InvalidConfig(
                "workspace name is empty".to_owned(),
            ));
        }
        let now = now_ms();
        let mut workspace = Workspace {
            id: uuid::Uuid::new_v4().to_string(),
            name: name.to_owned(),
            slug: slug.map_or_else(|| slugify(name), ToOwned::to_owned),
            kind: input.kind,
            root_path: String::new(),
            parent_workspace_id: None,
            git_branch: None,
            base_branch: None,
            mounts: self.normalize_mounts(&input.mounts).await?,
            default_harness_id: non_empty(input.default_harness_id.as_deref())
                .map(ToOwned::to_owned),
            permission_mode: input
                .permission_mode
                .unwrap_or(PermissionMode::AutoAllowWorkspace),
            mcp_access: input.mcp_access.unwrap_or_default(),
            standing_instructions: non_empty(input.standing_instructions.as_deref())
                .map(ToOwned::to_owned),
            wiki_entry_id: non_empty(input.wiki_entry_id.as_deref()).map(ToOwned::to_owned),
            tags: input.tags.clone(),
            pinned: false,
            archived: false,
            created_by_agent: non_empty(input.created_by_agent.as_deref()).map(ToOwned::to_owned),
            created_at: now,
            updated_at: now,
        };
        match input.kind {
            WorkspaceKind::Worktree => {
                return Err(AcpError::InvalidConfig(
                    "a worktree is created from its parent workspace".to_owned(),
                ));
            }
            WorkspaceKind::Local => {
                let raw = input
                    .root_path
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let Some(raw) = raw else {
                    return Err(AcpError::InvalidConfig(
                        "a local workspace needs root_path".to_owned(),
                    ));
                };
                if !raw.starts_with('/') && !raw.starts_with('~') {
                    return Err(AcpError::InvalidConfig(format!(
                        "root_path must be absolute: {raw}"
                    )));
                }
                let root = canonical_dir(raw, "root_path")?;
                if let Some(existing) = self
                    .storage
                    .find_workspace_by_root(&root.display().to_string())
                    .await?
                {
                    return Err(AcpError::Conflict(format!(
                        "directory is already the workspace `{}`",
                        existing.name
                    )));
                }
                workspace.root_path = root.display().to_string();
            }
            WorkspaceKind::Managed => {
                let base = self.workspaces_dir();
                std::fs::create_dir_all(&base)
                    .map_err(|e| AcpError::Storage(format!("create {}: {e}", base.display())))?;
                let mut root = base.join(&workspace.slug);
                if slug.is_none() {
                    for n in 2..100 {
                        if !root.exists() {
                            break;
                        }
                        root = base.join(format!("{}-{n}", workspace.slug));
                    }
                }
                if root.exists() {
                    return Err(AcpError::Conflict(format!(
                        "no free name under {} for `{}`",
                        base.display(),
                        workspace.slug
                    )));
                }
                self.managed_layout(&root)?;
                workspace.root_path = shown(&root.canonicalize().unwrap_or(root));
            }
        }
        self.storage.upsert_workspace(&workspace).await?;
        self.materialize(&workspace).await?;
        self.write_manifest(&workspace).await?;
        self.announce(&workspace, false);
        Ok(workspace)
    }

    /// Apply changes, then bring a managed workspace's links, manifest and
    /// sessions in line with them.
    pub async fn update(&self, id: &str, input: &UpdateWorkspaceInput) -> Result<Workspace> {
        let _guard = self.dir_lock.lock().await;
        let mut workspace = self.get(id).await?;
        if let Some(name) = &input.name {
            if name.trim().is_empty() {
                return Err(AcpError::InvalidConfig(
                    "workspace name is empty".to_owned(),
                ));
            }
            workspace.name = name.trim().to_owned();
        }
        if let Some(mounts) = &input.mounts {
            workspace.mounts = self.normalize_mounts(mounts).await?;
        }
        if let Some(value) = &input.default_harness_id {
            workspace.default_harness_id = non_empty(value.as_deref()).map(ToOwned::to_owned);
        }
        if let Some(mode) = input.permission_mode {
            workspace.permission_mode = mode;
        }
        if let Some(mode) = input.mcp_access {
            workspace.mcp_access = mode;
        }
        if let Some(value) = &input.standing_instructions {
            workspace.standing_instructions = non_empty(value.as_deref()).map(ToOwned::to_owned);
        }
        if let Some(value) = &input.wiki_entry_id {
            workspace.wiki_entry_id = non_empty(value.as_deref()).map(ToOwned::to_owned);
        }
        if let Some(tags) = &input.tags {
            workspace.tags = tags
                .iter()
                .map(|tag| tag.trim().to_owned())
                .filter(|tag| !tag.is_empty())
                .collect();
        }
        if let Some(pinned) = input.pinned {
            workspace.pinned = pinned;
        }
        if let Some(archived) = input.archived {
            workspace.archived = archived;
        }
        workspace.updated_at = now_ms();
        self.storage.upsert_workspace(&workspace).await?;
        self.materialize(&workspace).await?;
        self.write_manifest(&workspace).await?;
        for session_id in self.session_ids(&workspace.id).await? {
            self.sync_session(&session_id, &workspace).await?;
        }
        self.announce(&workspace, input.mounts.is_some());
        Ok(workspace)
    }

    /// Delete a workspace. Sessions with a running harness process stop it:
    /// pass their ids in `active_session_ids`. Stopped sessions are kept and
    /// detached.
    pub async fn delete(
        &self,
        id: &str,
        options: &DeleteWorkspaceOptions,
        active_session_ids: &[String],
    ) -> Result<()> {
        let _guard = self.dir_lock.lock().await;
        let workspace = self.get(id).await?;
        let bound: HashSet<String> = self.session_ids(&workspace.id).await?.into_iter().collect();
        if let Some(active) = active_session_ids.iter().find(|id| bound.contains(*id)) {
            return Err(AcpError::Busy(format!(
                "stop session `{active}` before deleting this workspace"
            )));
        }
        let root = PathBuf::from(&workspace.root_path);
        match workspace.kind {
            WorkspaceKind::Local => {}
            WorkspaceKind::Managed if options.delete_files => {
                let base = self.workspaces_dir();
                let (root, base) = (canonical_dir(&workspace.root_path, "workspace")?, base);
                let base = base.canonicalize().unwrap_or(base);
                let inside = root
                    .strip_prefix(&base)
                    .ok()
                    .is_some_and(|rest| rest.components().count() == 1 && root != base);
                if !inside {
                    return Err(AcpError::InvalidConfig(format!(
                        "refusing to remove {}: not a managed workspace directory",
                        root.display()
                    )));
                }
                tokio::task::spawn_blocking(move || std::fs::remove_dir_all(root))
                    .await
                    .map_err(|e| AcpError::Storage(format!("remove workspace: {e}")))?
                    .map_err(|e| AcpError::Storage(format!("remove workspace: {e}")))?;
            }
            WorkspaceKind::Managed => {}
            WorkspaceKind::Worktree => {
                let Some(parent_id) = workspace.parent_workspace_id.as_deref() else {
                    return Err(AcpError::Storage(format!(
                        "worktree `{}` has no parent workspace",
                        workspace.name
                    )));
                };
                let parent = self.get(parent_id).await?;
                let repo = PathBuf::from(&parent.root_path);
                if root.exists() {
                    let dirty = git::inspect_git(&root)
                        .await?
                        .is_some_and(|info| info.dirty_count > 0);
                    if dirty && !options.force {
                        return Err(AcpError::Conflict(
                            "worktree has uncommitted changes; set force to discard them"
                                .to_owned(),
                        ));
                    }
                    git::remove_worktree(&repo, &root, options.force || dirty).await?;
                }
                if let Some(branch) = workspace.git_branch.as_deref()
                    && options.delete_branch
                {
                    git::delete_branch(&repo, branch).await?;
                }
                git::prune_worktrees(&repo).await.ok();
                if let Some(parent_dir) = root.parent()
                    && parent_dir.starts_with(self.worktrees_dir())
                {
                    let _ = std::fs::remove_dir(parent_dir);
                }
            }
        }
        self.storage.delete_workspace(&workspace.id).await?;
        let _ = self.events.send(AcpGatewayEvent::WorkspaceDeleted {
            workspace_id: workspace.id,
        });
        Ok(())
    }

    /// Empty a managed workspace's `work/`, leaving `inputs/` and `outputs/`.
    pub async fn clean_work(&self, id: &str) -> Result<()> {
        let workspace = self.get(id).await?;
        if workspace.kind != WorkspaceKind::Managed {
            return Err(AcpError::InvalidConfig(
                "only a managed workspace has a work directory".to_owned(),
            ));
        }
        let work = Path::new(&workspace.root_path).join(WORK_DIR);
        tokio::task::spawn_blocking(move || {
            let Ok(entries) = std::fs::read_dir(&work) else {
                return Ok(());
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let removed = match std::fs::symlink_metadata(&path) {
                    Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(&path),
                    Ok(_) => std::fs::remove_file(&path),
                    Err(_) => continue,
                };
                removed
                    .map_err(|e| AcpError::Storage(format!("remove {}: {e}", path.display())))?;
            }
            Ok(())
        })
        .await
        .map_err(|e| AcpError::Storage(format!("clean work directory: {e}")))?
    }

    /// Derive a Git worktree from the local workspace `parent_id`.
    pub async fn create_worktree(
        &self,
        parent_id: &str,
        input: &CreateWorktreeInput,
    ) -> Result<Workspace> {
        let _guard = self.dir_lock.lock().await;
        let branch = input.branch.trim();
        if branch.is_empty() || branch.starts_with('-') {
            return Err(AcpError::InvalidConfig(
                "branch is empty or starts with `-`".to_owned(),
            ));
        }
        let parent = self.get(parent_id).await?;
        if parent.archived {
            return Err(AcpError::Conflict(
                "unarchive the parent workspace first".to_owned(),
            ));
        }
        let repo = PathBuf::from(&parent.root_path);
        let info = git::inspect_git(&repo).await?.ok_or_else(|| {
            AcpError::InvalidConfig(format!("`{}` is not in a git repository", parent.name))
        })?;
        let repo = PathBuf::from(info.repo_root);
        let base_branch = non_empty(input.base_branch.as_deref())
            .map(ToOwned::to_owned)
            .or_else(|| info.branch.clone())
            .unwrap_or_else(|| "HEAD".to_owned());

        let slug = slugify(branch);
        let parent_dir = self.worktrees_dir().join(&parent.id);
        let mut root = parent_dir.join(&slug);
        for n in 2..100 {
            if !root.exists() {
                break;
            }
            root = parent_dir.join(format!("{slug}-{n}"));
        }
        if root.exists() {
            return Err(AcpError::Conflict(format!(
                "no free directory for branch `{branch}`"
            )));
        }
        std::fs::create_dir_all(&root)
            .map_err(|e| AcpError::Storage(format!("create {}: {e}", root.display())))?;
        // An empty directory of ours is what `git worktree add` expects.
        std::fs::remove_dir(&root).ok();
        if let Err(e) =
            git::create_worktree(&repo, &root, branch, &base_branch, input.reuse_branch).await
        {
            let _ = std::fs::remove_dir(&parent_dir);
            return Err(e);
        }
        let now = now_ms();
        let name = non_empty(input.name.as_deref())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format!("{} · {branch}", parent.name));
        let workspace = Workspace {
            id: uuid::Uuid::new_v4().to_string(),
            name,
            slug: root
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or(slug),
            kind: WorkspaceKind::Worktree,
            root_path: shown(&root),
            parent_workspace_id: Some(parent.id.clone()),
            git_branch: Some(branch.to_owned()),
            base_branch: Some(base_branch),
            mounts: parent.mounts.clone(),
            default_harness_id: parent.default_harness_id.clone(),
            permission_mode: parent.permission_mode,
            mcp_access: parent.mcp_access,
            standing_instructions: parent.standing_instructions.clone(),
            wiki_entry_id: None,
            tags: parent.tags.clone(),
            pinned: false,
            archived: false,
            created_by_agent: None,
            created_at: now,
            updated_at: now,
        };
        self.storage.upsert_workspace(&workspace).await?;
        self.announce(&workspace, false);
        Ok(workspace)
    }

    /// Git state of a workspace's directory, or `None` outside a repository.
    pub async fn git_info(&self, id: &str) -> Result<Option<git::GitInfo>> {
        let workspace = self.get(id).await?;
        git::inspect_git(Path::new(&workspace.root_path)).await
    }

    /// Rewrite a managed workspace's manifest from its row.
    pub async fn refresh_manifest(&self, id: &str) -> Result<()> {
        let workspace = self.get(id).await?;
        self.write_manifest(&workspace).await
    }

    /// What a managed workspace's `outputs/` holds, newest first.
    pub async fn outputs(&self, id: &str) -> Result<WorkspaceOutput> {
        let workspace = self.get(id).await?;
        if workspace.kind != WorkspaceKind::Managed {
            return Err(AcpError::InvalidConfig(
                "only a managed workspace has an outputs directory".to_owned(),
            ));
        }
        outputs::collect(&workspace).await
    }

    /// The workspace's file operations, with its protected paths.
    pub fn files(&self, workspace: &Workspace) -> Result<WorkspaceFiles> {
        WorkspaceFiles::new(&workspace.root_path, workspace.protected_paths())
            .map_err(|e| AcpError::InvalidConfig(e.to_string()))
    }

    async fn session_ids(&self, workspace_id: &str) -> Result<Vec<String>> {
        Ok(self
            .storage
            .list_sessions()
            .await?
            .into_iter()
            .filter(|row| row.workspace_id.as_deref() == Some(workspace_id))
            .map(|row| row.id)
            .collect())
    }

    /// Rewrite one session's directories from its workspace.
    async fn sync_session(&self, session_id: &str, workspace: &Workspace) -> Result<()> {
        let Some(row) = self.storage.get_session(session_id).await? else {
            return Ok(());
        };
        let scope = session_scope(
            &row.additional_dirs,
            &row.linked_skill_roots,
            row.standing_instructions.as_deref(),
            Some(workspace),
        );
        self.storage
            .update_session_dirs(
                session_id,
                &scope.additional_dirs,
                &scope.read_only_dirs,
                &scope.skill_roots,
                scope.standing_instructions.as_deref(),
            )
            .await?;
        Ok(())
    }

    /// Resolve paths and aliases, and refuse what cannot be mounted.
    async fn normalize_mounts(&self, mounts: &[WorkspaceMount]) -> Result<Vec<WorkspaceMount>> {
        let mut out: Vec<WorkspaceMount> = Vec::new();
        let mut paths: HashSet<String> = HashSet::new();
        for mount in mounts {
            let mut mount = mount.clone();
            match &mount.source {
                MountSource::DataPool { .. } => {
                    return Err(AcpError::InvalidConfig(
                        "data pool mounts are not available yet".to_owned(),
                    ));
                }
                MountSource::ExternalDir => {
                    if mount.path.trim().is_empty() {
                        return Err(AcpError::InvalidConfig("a mount needs a path".to_owned()));
                    }
                    mount.path = canonical_dir(&mount.path, "mount path")?
                        .display()
                        .to_string();
                }
                MountSource::LinkedWorkspace { workspace_id } => {
                    let linked = self.get(workspace_id).await?;
                    mount.path = linked.root_path.clone();
                }
            }
            let base = Path::new(&mount.path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| slugify(&mount.path));
            if mount.alias.is_none() && mount.access == MountAccess::ReadOnly {
                mount.alias = Some(slugify(&base));
            }
            if let Some(alias) = mount.alias.as_deref()
                && let Some(problem) = alias_problem(alias)
            {
                return Err(AcpError::InvalidConfig(format!(
                    "mount alias `{alias}` {problem}"
                )));
            }
            if !paths.insert(mount.path.clone()) {
                continue;
            }
            out.push(mount);
        }
        Ok(out)
    }

    fn managed_layout(&self, root: &Path) -> Result<()> {
        for dir in [INPUTS_DIR, WORK_DIR, OUTPUTS_DIR] {
            std::fs::create_dir_all(root.join(dir)).map_err(|e| {
                AcpError::Storage(format!("create {}: {e}", root.join(dir).display()))
            })?;
        }
        Ok(())
    }

    /// Bring a managed workspace's `inputs/` links in line with its
    /// read-only mounts. A link the mounts no longer name is removed. A
    /// regular file or directory that occupies a wanted name is left alone.
    async fn materialize(&self, workspace: &Workspace) -> Result<()> {
        if workspace.kind != WorkspaceKind::Managed {
            return Ok(());
        }
        let inputs = Path::new(&workspace.root_path).join(INPUTS_DIR);
        let mut aliases: HashSet<String> = HashSet::new();
        let mut wanted: Vec<(String, String)> = Vec::new();
        for mount in workspace
            .mounts
            .iter()
            .filter(|mount| mount.access == MountAccess::ReadOnly)
        {
            let base = mount.alias.clone().unwrap_or_else(|| {
                slugify(
                    Path::new(&mount.path)
                        .file_name()
                        .map(|name| name.to_string_lossy())
                        .unwrap_or_default()
                        .as_ref(),
                )
            });
            let mut alias = base.clone();
            let mut n = 2;
            while !aliases.insert(alias.clone()) {
                alias = format!("{base}-{n}");
                n += 1;
            }
            wanted.push((alias, mount.path.clone()));
        }
        let blocked = tokio::task::spawn_blocking(move || -> std::io::Result<Vec<String>> {
            std::fs::create_dir_all(&inputs)?;
            for entry in std::fs::read_dir(&inputs)?.flatten() {
                let stale = entry.file_type().is_ok_and(|kind| kind.is_symlink())
                    && !wanted
                        .iter()
                        .any(|(alias, _)| entry.file_name() == alias.as_str());
                if stale {
                    std::fs::remove_file(entry.path())?;
                }
            }
            let mut blocked = Vec::new();
            for (alias, target) in &wanted {
                let link = inputs.join(alias);
                // Nothing is written through a link: the link itself is
                // replaced, so a dangling or retargeted one cannot mislead.
                if std::fs::symlink_metadata(&link).is_ok_and(|meta| !meta.is_symlink()) {
                    blocked.push(alias.clone());
                    continue;
                }
                #[cfg(unix)]
                {
                    let _ = std::fs::remove_file(&link);
                    std::os::unix::fs::symlink(target, &link)?;
                }
            }
            Ok(blocked)
        })
        .await
        .map_err(|e| AcpError::Storage(format!("materialize inputs: {e}")))?
        .map_err(|e| AcpError::Storage(format!("materialize inputs: {e}")))?;
        for alias in blocked {
            tracing::warn!(
                target: "acp_workspace",
                "inputs/{alias} of workspace `{}` is not a link; left untouched",
                workspace.name
            );
        }
        Ok(())
    }

    /// Describe the workspace for agents and the GUI in its manifest. The
    /// file is replaced atomically, so a reader never sees a half-written one.
    async fn write_manifest(&self, workspace: &Workspace) -> Result<()> {
        if workspace.kind != WorkspaceKind::Managed {
            return Ok(());
        }
        let inputs: Vec<_> = workspace
            .mounts
            .iter()
            .filter(|mount| mount.access == MountAccess::ReadOnly)
            .map(|mount| {
                serde_json::json!({
                    "alias": mount.alias,
                    "path": mount.path,
                    "description": mount.description,
                })
            })
            .collect();
        let manifest = serde_json::json!({
            "version": 1,
            "workspace": {
                "id": workspace.id,
                "name": workspace.name,
                "kind": workspace.kind.as_str(),
                "root_path": workspace.root_path,
                "tags": workspace.tags,
                "wiki_entry_id": workspace.wiki_entry_id,
            },
            "inputs": inputs,
            "outputs_dir": OUTPUTS_DIR,
            "work_dir": WORK_DIR,
            "updated_at": workspace.updated_at,
        });
        let body = serde_json::to_string_pretty(&manifest)
            .map_err(|e| AcpError::Storage(format!("encode manifest: {e}")))?;
        let host = Path::new(&workspace.root_path).join(MANIFEST_FILE);
        let staged = host.with_file_name(format!("{MANIFEST_FILE}.tmp"));
        tokio::task::spawn_blocking(move || {
            std::fs::write(&staged, body).and_then(|()| std::fs::rename(&staged, &host))
        })
        .await
        .map_err(|e| AcpError::Storage(format!("write manifest: {e}")))?
        .map_err(|e| AcpError::Storage(format!("write manifest: {e}")))?;
        Ok(())
    }
}
