use std::sync::Arc;

use agentik_core::tools::ToolFunction;
use agentik_proc::tool;
use agentik_sdk::types::ToolResult;
use async_trait::async_trait;
use serde_json::{Value, json};

/// One directory to mount, as `add_mount` takes it.
#[derive(serde::Deserialize)]
struct MountInput {
    /// Absolute host directory.
    path: String,
    /// Name under a managed workspace's `inputs/`; defaults to the directory's name.
    #[serde(default)]
    alias: Option<String>,
    /// `read_only` (default) or `read_write`.
    #[serde(default)]
    access: Option<String>,
    /// Whether harness sessions scan the directory for skills.
    #[serde(default)]
    link_skills: bool,
    #[serde(default)]
    description: Option<String>,
}

#[tool(
    name = "acp_manage_workspace",
    description = "Create and manage ACP workspaces (the host directories external harness \
                   sessions run in) in one call. `action` picks what to do: `create_managed` \
                   (an empty research workspace with read-only `inputs/`, scratch `work/`, and \
                   `outputs/` for deliverables), `register_local` (adopt an existing host \
                   directory), `create_worktree` (an isolated Git branch of a registered \
                   repository), `add_mount`, `remove_mount`, `inspect_outputs`, `clean_work`, \
                   `archive`, `unarchive`. Workspaces are passed to `acp_dispatch` by `workspace_id`."
)]
pub(super) struct AcpManageWorkspaceInput {
    /// One of: create_managed, register_local, create_worktree, add_mount, remove_mount,
    /// inspect_outputs, clean_work, archive, unarchive.
    action: String,
    /// Workspace ID (or its exact root path) for every action but `create_managed`.
    #[serde(default)]
    workspace: Option<String>,
    /// Name of a new workspace (`create_managed`), or of the worktree.
    #[serde(default)]
    name: Option<String>,
    /// Absolute host directory to register (`register_local`).
    #[serde(default)]
    root_path: Option<String>,
    /// Branch to create for the worktree from `base_branch`.
    #[serde(default)]
    branch: Option<String>,
    /// What a new worktree branch starts from (default: the repository's current branch).
    #[serde(default)]
    base_branch: Option<String>,
    /// Check out a branch that already exists instead of failing.
    #[serde(default)]
    reuse_branch: Option<bool>,
    /// The directory to mount (`add_mount`): {path, alias?, access?: read_only|read_write,
    /// link_skills?, description?}. Read-only mounts of a managed workspace appear under
    /// `inputs/<alias>` and are never edited by a harness without asking.
    #[serde(default)]
    mount: Option<Value>,
    /// The mount to remove (`remove_mount`): its alias, or its path.
    #[serde(default)]
    mount_alias_or_path: Option<String>,
}

pub(super) struct AcpManageWorkspaceTool {
    pub(super) acp: Arc<acp::AcpManager>,
    pub(super) caller_path: String,
}

/// `value` without surrounding whitespace, or `None` when nothing is left.
fn text_or_empty(value: &Option<String>) -> Option<&str> {
    value.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

/// A mount input with defaults filled in and its wording checked.
fn parse_mount(raw: Value) -> Result<acp::WorkspaceMount, String> {
    let mount: MountInput =
        serde_json::from_value(raw).map_err(|e| format!("Invalid `mount`: {e}"))?;
    let path = mount.path.trim().to_owned();
    if path.is_empty() {
        return Err("`mount.path` is empty".to_owned());
    }
    let access = match mount.access.as_deref().map(str::trim) {
        None | Some("read_only") | Some("readonly") | Some("") => acp::MountAccess::ReadOnly,
        Some("read_write") | Some("readwrite") => acp::MountAccess::ReadWrite,
        Some(other) => return Err(format!("Unknown `mount.access` `{other}`")),
    };
    Ok(acp::WorkspaceMount {
        path,
        alias: mount.alias.filter(|a| !a.trim().is_empty()),
        access,
        source: acp::MountSource::ExternalDir,
        link_skills: mount.link_skills,
        description: mount
            .description
            .map(|d| d.trim().to_owned())
            .filter(|d| !d.is_empty()),
        data_pool: None,
    })
}

impl AcpManageWorkspaceTool {
    /// The workspace `input.workspace` names: by id, or by its root path.
    async fn resolve(&self, reference: &str) -> Result<acp::Workspace, String> {
        let service = self.acp.workspaces();
        let reference = reference.trim();
        if reference.starts_with('/') || reference.starts_with('~') {
            let root = acp::presets::expand_tilde(reference);
            let root = root.canonicalize().unwrap_or(root);
            return service
                .list(true)
                .await
                .ok()
                .and_then(|list| {
                    list.into_iter()
                        .find(|ws| ws.root_path == root.display().to_string())
                })
                .ok_or_else(|| format!("No workspace has the root path `{reference}`"));
        }
        service.get(reference).await.map_err(|err| err.to_string())
    }
}

#[async_trait]
impl ToolFunction for AcpManageWorkspaceTool {
    type Input = AcpManageWorkspaceInput;

    async fn run(
        &self,
        input: AcpManageWorkspaceInput,
    ) -> Result<ToolResult, agentik_core::tools::ToolError> {
        let service = self.acp.workspaces();
        let action = input.action.trim().to_ascii_lowercase();
        let result: Result<Value, String> = async {
            match action.as_str() {
                "create_managed" => {
                    let name = text_or_empty(&input.name).ok_or("`name` is required")?;
                    let ws = service
                        .create(&acp::CreateWorkspaceInput {
                            name: name.to_owned(),
                            kind: acp::WorkspaceKind::Managed,
                            created_by_agent: Some(self.caller_path.clone()),
                            ..Default::default()
                        })
                        .await
                        .map_err(|e| e.to_string())?;
                    Ok(json!({ "action": action, "created": true, "workspace": ws }))
                }
                "register_local" => {
                    let root = text_or_empty(&input.root_path).ok_or("`root_path` is required")?;
                    let name = text_or_empty(&input.name)
                        .map(ToOwned::to_owned)
                        .or_else(|| {
                            std::path::Path::new(root)
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                        })
                        .ok_or("`root_path` has no directory name")?;
                    let ws = service
                        .create(&acp::CreateWorkspaceInput {
                            name,
                            kind: acp::WorkspaceKind::Local,
                            root_path: Some(root.to_owned()),
                            created_by_agent: Some(self.caller_path.clone()),
                            ..Default::default()
                        })
                        .await
                        .map_err(|e| e.to_string())?;
                    Ok(json!({ "action": action, "created": true, "workspace": ws }))
                }
                "create_worktree" => {
                    let parent = self
                        .resolve(text_or_empty(&input.workspace).ok_or("`workspace` is required")?)
                        .await?;
                    let ws = service
                        .create_worktree(
                            &parent.id,
                            &acp::CreateWorktreeInput {
                                branch: text_or_empty(&input.branch)
                                    .ok_or("`branch` is required")?
                                    .to_owned(),
                                base_branch: text_or_empty(&input.base_branch)
                                    .map(ToOwned::to_owned),
                                reuse_branch: input.reuse_branch.unwrap_or(false),
                                name: text_or_empty(&input.name).map(ToOwned::to_owned),
                            },
                        )
                        .await
                        .map_err(|e| e.to_string())?;
                    Ok(json!({ "action": action, "created": true, "workspace": ws }))
                }
                "add_mount" | "remove_mount" => {
                    let ws = self
                        .resolve(text_or_empty(&input.workspace).ok_or("`workspace` is required")?)
                        .await?;
                    let mounts = if action == "add_mount" {
                        let mount = parse_mount(input.mount.clone().ok_or("`mount` is required")?)?;
                        let mut mounts = ws.mounts.clone();
                        // One directory is mounted once: a mount of the same
                        // path, or under the same name, replaces the earlier one.
                        mounts.retain(|existing| {
                            existing.path != mount.path && existing.alias != mount.alias
                        });
                        mounts.push(mount);
                        mounts
                    } else {
                        let target = text_or_empty(&input.mount_alias_or_path)
                            .or_else(|| {
                                input
                                    .mount
                                    .as_ref()
                                    .and_then(|m| m.get("path"))
                                    .and_then(Value::as_str)
                            })
                            .ok_or("`mount_alias_or_path` is required")?;
                        let before = ws.mounts.len();
                        let mounts: Vec<_> = ws
                            .mounts
                            .iter()
                            .filter(|m| {
                                m.alias.as_deref() != Some(target)
                                    && m.path != target
                                    && !m.path.ends_with(&format!("/{target}"))
                            })
                            .cloned()
                            .collect();
                        if mounts.len() == before {
                            return Err(format!("Workspace `{}` has no mount `{target}`", ws.name));
                        }
                        mounts
                    };
                    let ws = service
                        .update(
                            &ws.id,
                            &acp::UpdateWorkspaceInput {
                                mounts: Some(mounts),
                                ..Default::default()
                            },
                        )
                        .await
                        .map_err(|e| e.to_string())?;
                    Ok(json!({ "action": action, "workspace": ws }))
                }
                "inspect_outputs" => {
                    let ws = self
                        .resolve(text_or_empty(&input.workspace).ok_or("`workspace` is required")?)
                        .await?;
                    let outputs = service.outputs(&ws.id).await.map_err(|e| e.to_string())?;
                    Ok(json!({ "action": action, "workspace_id": ws.id, "outputs": outputs }))
                }
                "clean_work" => {
                    let ws = self
                        .resolve(text_or_empty(&input.workspace).ok_or("`workspace` is required")?)
                        .await?;
                    service
                        .clean_work(&ws.id)
                        .await
                        .map_err(|e| e.to_string())?;
                    Ok(json!({ "action": action, "workspace_id": ws.id, "cleaned": "work" }))
                }
                "archive" | "unarchive" => {
                    let ws = self
                        .resolve(text_or_empty(&input.workspace).ok_or("`workspace` is required")?)
                        .await?;
                    let ws = service
                        .update(
                            &ws.id,
                            &acp::UpdateWorkspaceInput {
                                archived: Some(action == "archive"),
                                ..Default::default()
                            },
                        )
                        .await
                        .map_err(|e| e.to_string())?;
                    Ok(json!({ "action": action, "workspace": ws }))
                }
                other => Err(format!(
                    "Unknown `action` `{other}`. Use create_managed, register_local, \
                     create_worktree, add_mount, remove_mount, inspect_outputs, clean_work, \
                     archive, or unarchive."
                )),
            }
        }
        .await;

        Ok(match result {
            Ok(value) => ToolResult::success_json(value),
            Err(message) => ToolResult::error(format!("acp_manage_workspace failed: {message}")),
        })
    }
}
