//! Tool: edit an environment workspace's `manifest.toml` in place.
//!
//! Mirrors the VFS `edit` op (exact old/new text replacement) but is the one
//! write path for `manifest.toml`, which the VFS deny rules lock. Every edit
//! is parsed and validated against the same gates as `environment_validate`
//! before it lands; a rejected edit leaves the file untouched.

use agentik_core::tools::{ToolError, ToolFunction, ToolResult};
use agentik_proc::tool;
use async_trait::async_trait;
use serde_json::json;

use environment_manager::{EnvironmentManifest, Error, apply_manifest_edit};

use super::EnvToolState;
use super::{environment_manifest_lock, resolve_target, tool_error};

#[tool(
    name = "environment_manifest_update",
    description = "Edit an environment workspace's manifest.toml via exact old_string/new_string text \
                   replacement. Read the current manifest.toml through the VFS first and copy its text \
                   exactly; extra context lines keep the match unambiguous. Host-owned fields \
                   (environment_id, status, lifecycle) must not change, and base.reference must stay \
                   digest-pinned. The edited manifest is validated (structure plus base policy) before \
                   it is written; a rejected edit leaves the file untouched."
)]
pub(super) struct EnvironmentManifestUpdateInput {
    /// Environment workspace path, such as `local://environments/dev/bioconductor-extra`.
    environment_path: String,
    /// Text to replace, copied verbatim from the current manifest.toml;
    /// include surrounding lines so exactly one location matches.
    old_string: String,
    /// Replacement text; empty deletes the matched lines.
    new_string: String,
    /// Replace every match instead of requiring exactly one; defaults to false.
    replace_all: Option<bool>,
}

pub(super) struct EnvironmentManifestUpdateTool {
    pub(super) state: EnvToolState,
}

#[async_trait]
impl ToolFunction for EnvironmentManifestUpdateTool {
    type Input = EnvironmentManifestUpdateInput;

    async fn run(&self, input: Self::Input) -> Result<ToolResult, ToolError> {
        let target = resolve_target(&self.state, &input.environment_path)
            .await
            .map_err(tool_error)?;
        let manifest_lock = environment_manifest_lock(&self.state.registry, &target.environment_id);
        let _guard = manifest_lock.lock().await;
        let (virtual_path, manifest) = tokio::task::spawn_blocking(
            move || -> std::result::Result<(String, EnvironmentManifest), ToolError> {
                let workspace = &target.workspace;
                let current_text = workspace.read_text("manifest.toml").map_err(tool_error)?;
                let current =
                    EnvironmentManifest::parse(&current_text).map_err(manifest_edit_error)?;
                current
                    .ensure_editable()
                    .map_err(|error| validation(error.to_string()))?;

                let replace_all = input.replace_all.unwrap_or(false);
                let edited_text = match apply_patch::fuzzy_edit(
                    &current_text,
                    &input.old_string,
                    &input.new_string,
                    replace_all,
                ) {
                    apply_patch::FuzzyEditOutcome::Replaced { new_content, .. } => new_content,
                    apply_patch::FuzzyEditOutcome::NotFound => {
                        return Err(validation(
                            "old_string not found in manifest.toml; read the file through the \
                             VFS and copy its exact text, adding context lines to disambiguate",
                        ));
                    }
                    apply_patch::FuzzyEditOutcome::Ambiguous { count } => {
                        return Err(validation(format!(
                            "old_string matches {count} locations in manifest.toml; include \
                             more surrounding lines or set replace_all=true"
                        )));
                    }
                };

                let manifest =
                    apply_manifest_edit(workspace, &target.environment_id, &current, &edited_text)
                        .map_err(manifest_edit_error)?;
                Ok((target.virtual_path, manifest))
            },
        )
        .await
        .map_err(|join| ToolError::ExecutionFailed {
            source: format!("environment manifest update task failed: {join}").into(),
        })??;

        Ok(ToolResult::success_json(json!({
            "environment_id": manifest.environment_id,
            "environment_vfs_path": virtual_path,
            "status": manifest.status,
            "interpreters": manifest.interpreters,
            "base_reference": manifest.base.reference,
            "test_count": manifest.tests.len(),
        })))
    }
}

fn validation(message: impl Into<String>) -> ToolError {
    ToolError::ValidationFailed {
        message: message.into(),
    }
}

fn manifest_edit_error(error: Error) -> ToolError {
    match error {
        Error::Validation(message) => validation(message),
        error => tool_error(error),
    }
}
