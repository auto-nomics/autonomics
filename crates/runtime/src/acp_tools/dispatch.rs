use std::sync::Arc;
use std::time::Duration;

use agentik_core::tools::{ExecutionMode, ProgressRecord, ToolContext, ToolFunction};
use agentik_proc::tool;
use agentik_sdk::types::ToolResult;
use async_trait::async_trait;
use serde_json::json;

use super::context_pack::{
    AcpContextSources, DispatchContextRefs, attach_session_to_wiki_canvas,
    build_research_context_header, packed_context_to_json,
};
use super::{sanitize_workspace_name, truncate_chars};

const DEFAULT_MAX_RESULT_CHARS: usize = 16_000;
const HARD_MAX_RESULT_CHARS: usize = 64_000;
const CANCEL_WAIT_GRACE: Duration = Duration::from_secs(10);

#[tool(
    name = "acp_dispatch",
    description = "Dispatch a coding, bioinformatics, statistical analysis, or shell/file \
                   execution task to an external ACP harness (e.g. Claude Code, Codex, \
                   Antigravity). Runs asynchronously in the background and returns a task \
                   number (#N) immediately — multiple external harnesses can run in parallel. \
                   Use `wait_task` to wait for completion, `view_task_status` to monitor live \
                   tool calls / plan progress / permission gates, or `view_task_results` once \
                   finished. Pass `session_id` to continue an existing ACP session with full \
                   context, or pass `harness` (id, name, or unique preset) to create a new \
                   session. Permission mode is strictly downgrade-only and can never exceed \
                   the harness policy configured by the user."
)]
pub(super) struct AcpDispatchInput {
    /// Complete, self-contained task brief for the external harness: research objective,
    /// concrete input file paths or citations, constraints, and expected output files/checks.
    task: String,
    /// Existing ACP session ID to continue. Omit to create a new session on `harness`.
    #[serde(default)]
    session_id: Option<String>,
    /// Harness ID, display name, or unique preset slug (required when `session_id` is omitted).
    #[serde(default)]
    harness: Option<String>,
    /// Optional human-readable title when creating a new ACP session.
    #[serde(default)]
    title: Option<String>,
    /// Optional explicit host working directory when creating a new session.
    #[serde(default)]
    cwd: Option<String>,
    /// ID of an existing workspace (see `acp_list_workspaces`) to create the
    /// new session in. The workspace's directory, mounts and standing
    /// instructions apply.
    #[serde(default)]
    workspace_id: Option<String>,
    /// Managed workspace to create the new session in, by name, created under
    /// `<data_dir>/workspaces/<name>` when it does not exist. It has read-only
    /// `inputs/`, scratch `work/`, and `outputs/` for deliverables, which the
    /// built-in `fs` tool can read directly.
    #[serde(default)]
    workspace_name: Option<String>,
    /// Optional additional host directories exposed to the harness (when supported).
    #[serde(default)]
    additional_dirs: Option<Vec<String>>,
    /// Optional skill directories linked into a new ACP session (injected natively
    /// when supported, or summarized via the bounded 12KB linked-skills index).
    #[serde(default)]
    extra_skill_roots: Option<Vec<String>>,
    /// Optional standing instructions delivered via the harness's native channel
    /// (or prepended as prompt context when the harness has no native channel).
    #[serde(default)]
    standing_instructions: Option<String>,
    /// Optional permission mode for a new session (`ask`, `auto_allow_workspace`, or
    /// `auto_allow_all`). Always clamped to at most the harness's configured policy.
    #[serde(default)]
    permission_mode: Option<String>,
    /// Optional Wiki entry UUID or exact title to link this session with for research provenance.
    #[serde(default)]
    wiki_entry_id: Option<String>,
    /// Optional structured research references (Wiki entries, local Bibliography citekeys,
    /// workspace file paths) automatically resolved and packed into a bounded Research Context header
    /// prepended to the external harness prompt.
    #[serde(default)]
    context_refs: Option<DispatchContextRefs>,
    /// When `wiki_entry_id` names an existing Wiki entry, automatically attach a live `acp`
    /// cell on that entry's 2D canvas (default: true when `wiki_entry_id` resolves; set
    /// `false` to skip canvas mounting).
    #[serde(default)]
    attach_to_wiki: Option<bool>,
    /// Optional visible anchor cell ID on the target Wiki entry so the new `acp` cell is
    /// placed beside it and connected by a labeled edge.
    #[serde(default)]
    near_cell_id: Option<String>,
    /// Optional edge label drawn from `near_cell_id` to the new `acp` cell (default: "ACP run").
    #[serde(default)]
    edge_label: Option<String>,
    /// Optional soft timeout in seconds for this turn; if exceeded, the turn is cancelled.
    #[serde(default)]
    timeout_seconds: Option<u64>,
    /// Optional maximum characters of assistant text returned in the digest (default: 16000, max: 64000).
    #[serde(default)]
    max_result_chars: Option<usize>,
}

pub(super) struct AcpDispatchTool {
    pub(super) acp: Arc<acp::AcpManager>,
    pub(super) caller_path: String,
    pub(super) sources: AcpContextSources,
}

/// Cancels the in-flight ACP turn if the background task is aborted by the user
/// or parent agent before completion.
/// The lines a harness needs to use a managed workspace: where deliverables
/// go, and which directories it may read but not change without asking.
async fn workspace_layout_header(
    service: &acp::workspace::WorkspaceService,
    workspace_id: Option<&str>,
    cwd: &str,
) -> Option<String> {
    let workspace = match workspace_id {
        Some(id) => service.get(id).await.ok()?,
        None => acp::Workspace {
            name: String::new(),
            root_path: cwd.to_owned(),
            kind: acp::WorkspaceKind::Local,
            mounts: Vec::new(),
            ..Default::default()
        },
    };
    if workspace.mounts.is_empty() && workspace.kind != acp::WorkspaceKind::Managed {
        return None;
    }
    // The manifest is what another reader of the directory sees; keep it current.
    if workspace.kind == acp::WorkspaceKind::Managed {
        service.refresh_manifest(&workspace.id).await.ok();
    }
    let mut lines = Vec::new();
    if workspace.kind == acp::WorkspaceKind::Managed {
        lines.push(format!(
            "Workspace `{}` at `{}`: put final deliverables in `outputs/`, scratch files in              `work/`, and leave `inputs/` unchanged.",
            workspace.name, workspace.root_path
        ));
    }
    for mount in &workspace.mounts {
        let access = match mount.access {
            acp::MountAccess::ReadOnly => "read-only",
            acp::MountAccess::ReadWrite => "read-write",
        };
        let at = mount
            .alias
            .as_deref()
            .filter(|_| workspace.kind == acp::WorkspaceKind::Managed)
            .map(|alias| format!(", also at `inputs/{alias}`"))
            .unwrap_or_default();
        let note = mount
            .description
            .as_deref()
            .map(|d| format!(" — {d}"))
            .unwrap_or_default();
        lines.push(format!(
            "Mounted {access} directory `{}`{at}{note}.",
            mount.path
        ));
    }
    Some(format!(
        "<workspace>
{}
</workspace>

",
        lines.join(
            "
"
        )
    ))
}

struct TurnCancelGuard {
    acp: Arc<acp::AcpManager>,
    session_id: String,
    armed: bool,
}

impl TurnCancelGuard {
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for TurnCancelGuard {
    fn drop(&mut self) {
        if self.armed {
            let acp = Arc::clone(&self.acp);
            let session_id = self.session_id.clone();
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn(async move {
                    let _ = acp.cancel_turn(&session_id).await;
                });
            }
        }
    }
}

fn parse_requested_permission(raw: &str) -> Result<acp::PermissionMode, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "ask" => Ok(acp::PermissionMode::Ask),
        "auto_allow_workspace" => Ok(acp::PermissionMode::AutoAllowWorkspace),
        "auto_allow_all" => Ok(acp::PermissionMode::AutoAllowAll),
        other => Err(format!(
            "invalid permission_mode `{other}`; expected `ask`, `auto_allow_workspace`, or `auto_allow_all`"
        )),
    }
}

fn map_tool_status(raw: Option<&str>) -> &'static str {
    match raw.unwrap_or_default().to_ascii_lowercase().as_str() {
        "pending" => "pending",
        "in_progress" | "running" => "running",
        "completed" | "success" => "success",
        "failed" | "error" => "failed",
        "cancelled" | "canceled" => "cancelled",
        _ => "running",
    }
}

fn emit_turn_progress(ctx: &ToolContext, session_id: &str, item: acp::TurnProgress) {
    match item {
        acp::TurnProgress::ToolCall {
            title,
            tool_kind,
            status,
            ..
        } => {
            let mut rec = ProgressRecord::new("status")
                .label(title)
                .status(map_tool_status(status.as_deref()));
            if let Some(kind) = tool_kind {
                rec = rec.message(format!("kind={kind}"));
            }
            ctx.emit(rec);
        }
        acp::TurnProgress::PlanUpdated {
            total,
            completed,
            in_progress,
        } => {
            ctx.emit(
                ProgressRecord::new("progress")
                    .label("plan")
                    .current(completed as u64)
                    .total(total as u64)
                    .message(format!(
                        "{completed}/{total} completed ({in_progress} in progress)"
                    )),
            );
        }
        acp::TurnProgress::PermissionRequested { permission } => {
            let action = if permission.question.is_some() {
                "an answer"
            } else {
                "user approval"
            };
            ctx.emit(
                ProgressRecord::new("permission_gate")
                    .label(permission.title)
                    .status("waiting")
                    .message(format!(
                        "Waiting for {action} in ACP session {session_id} (request_id={})",
                        permission.request_id
                    )),
            );
        }
        acp::TurnProgress::PermissionResolved {
            request_id,
            auto_approved,
            outcome,
        } => {
            ctx.emit(
                ProgressRecord::new("permission_gate")
                    .status("running")
                    .message(format!(
                        "Input request {request_id} resolved ({outcome}, auto_approved={auto_approved})"
                    )),
            );
        }
    }
}

#[async_trait]
impl ToolFunction for AcpDispatchTool {
    type Input = AcpDispatchInput;

    fn execution_mode(&self) -> ExecutionMode {
        ExecutionMode::Async
    }

    /// 24-hour ceiling — external analyses and coding tasks may run long.
    fn timeout_seconds(&self) -> u64 {
        86400
    }

    async fn run(
        &self,
        input: AcpDispatchInput,
    ) -> Result<ToolResult, agentik_core::tools::ToolError> {
        self.execute_dispatch(input, &ToolContext::default()).await
    }

    async fn execute_with_context(
        &self,
        input: serde_json::Value,
        ctx: &ToolContext,
    ) -> Result<ToolResult, agentik_core::tools::ToolError> {
        let typed: AcpDispatchInput = serde_json::from_value(input)?;
        self.execute_dispatch(typed, ctx).await
    }
}

impl AcpDispatchTool {
    async fn execute_dispatch(
        &self,
        input: AcpDispatchInput,
        ctx: &ToolContext,
    ) -> Result<ToolResult, agentik_core::tools::ToolError> {
        let task = input.task.trim().to_string();
        if task.is_empty() {
            return Ok(ToolResult::error("`task` must not be empty."));
        }

        let max_result_chars = input
            .max_result_chars
            .unwrap_or(DEFAULT_MAX_RESULT_CHARS)
            .clamp(256, HARD_MAX_RESULT_CHARS);

        let requested_wiki_entry = input
            .wiki_entry_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);

        // 1. Resolve an existing session or create a fresh one on the requested harness.
        let (session_summary, permission_clamped) = if let Some(sid) = input
            .session_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            match self.acp.get_session(sid).await {
                Ok(detail) => (detail.summary, false),
                Err(err) => {
                    return Ok(ToolResult::error(format!(
                        "Could not open ACP session `{sid}`: {err}"
                    )));
                }
            }
        } else {
            let Some(harness_ref) = input
                .harness
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return Ok(ToolResult::error(
                    "Provide either `session_id` (to continue an existing session) or `harness` (id, name, or preset from `acp_list_harnesses`).",
                ));
            };

            let harness = match self.acp.find_harness(harness_ref).await {
                Ok(h) => h,
                Err(err) => {
                    return Ok(ToolResult::error(format!(
                        "{err}. Call `acp_list_harnesses` to see available harnesses."
                    )));
                }
            };
            if !harness.enabled {
                return Ok(ToolResult::error(format!(
                    "Harness `{}` ({}) is disabled.",
                    harness.name, harness.id
                )));
            }

            let requested_mode = match input.permission_mode.as_deref() {
                Some(raw) => match parse_requested_permission(raw) {
                    Ok(mode) => mode,
                    Err(msg) => return Ok(ToolResult::error(msg)),
                },
                None => harness.permission_mode,
            };
            let effective_mode = requested_mode.clamp_to_max(harness.permission_mode);
            let clamped = effective_mode != requested_mode;

            // A session runs in one directory: an explicit `cwd`, an existing
            // workspace, or a managed workspace named for this dispatch.
            let named = input
                .workspace_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let by_id = input
                .workspace_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let (resolved_cwd, workspace_id) = match (
                input
                    .cwd
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty()),
                by_id,
                named,
            ) {
                // The harness's own default directory decides.
                (None, None, None) => (None, None),
                (Some(explicit), None, None) => (Some(explicit.to_string()), None),
                (None, Some(_), None) | (None, None, Some(_)) => {
                    let workspace = match by_id {
                        Some(id) => self.acp.workspaces().get(id).await,
                        None => {
                            // A directory left by an earlier run of the same
                            // name is reused rather than duplicated.
                            let service = self.acp.workspaces();
                            let legacy = sanitize_workspace_name(named.unwrap_or_default())
                                .map(|slug| service.workspaces_dir().join(slug))
                                .filter(|dir| dir.exists())
                                .and_then(|dir| {
                                    dir.file_name().map(|n| n.to_string_lossy().into_owned())
                                })
                                .unwrap_or_else(|| {
                                    acp::workspace::slugify(named.unwrap_or_default())
                                });
                            service
                                .ensure_managed(
                                    named.unwrap_or_default(),
                                    &legacy,
                                    Some(&self.caller_path),
                                )
                                .await
                                .map(|(workspace, _)| workspace)
                        }
                    };
                    match workspace {
                        Ok(workspace) => (None, Some(workspace.id)),
                        Err(err) => {
                            return Ok(ToolResult::error(format!(
                                "Failed to open the workspace for this dispatch: {err}"
                            )));
                        }
                    }
                }
                _ => {
                    return Ok(ToolResult::error(
                        "Pass only one of `cwd`, `workspace_id` or `workspace_name`.".to_owned(),
                    ));
                }
            };

            let create_req = acp::CreateSessionRequest {
                workspace_id,
                harness_id: harness.id.clone(),
                title: input.title,
                cwd: resolved_cwd,
                additional_dirs: input.additional_dirs.unwrap_or_default(),
                permission_mode: Some(effective_mode),
                attach_mcp: Some(harness.attach_mcp),
                mcp_access: Some(harness.mcp_access),
                created_by_agent: Some(self.caller_path.clone()),
                wiki_entry_id: requested_wiki_entry.clone(),
                linked_skill_roots: input.extra_skill_roots.unwrap_or_default(),
                standing_instructions: input.standing_instructions,
                auto_start: false,
            };
            match self.acp.create_session(create_req).await {
                Ok(detail) => (detail.summary, clamped),
                Err(err) => {
                    return Ok(ToolResult::error(format!(
                        "Failed to create ACP session on `{}`: {err}",
                        harness.name
                    )));
                }
            }
        };

        let session_id = session_summary.id.clone();
        let effective_wiki_entry = requested_wiki_entry
            .as_deref()
            .or(session_summary.wiki_entry_id.as_deref());

        // 1b. Optionally mount the session as a live `acp` cell on the Wiki 2D canvas
        //     before starting the turn so researchers can watch progress immediately.
        let mut wiki_attach = None;
        let mut wiki_attach_warning = None;
        let should_attach = match input.attach_to_wiki {
            Some(flag) => flag,
            None => effective_wiki_entry.is_some(),
        };
        if should_attach
            && let (Some(wiki), Some(entry_ref)) = (&self.sources.wiki, effective_wiki_entry)
        {
            match attach_session_to_wiki_canvas(
                wiki,
                entry_ref,
                &session_summary,
                input.near_cell_id.as_deref(),
                input.edge_label.as_deref(),
            )
            .await
            {
                Ok(outcome) => wiki_attach = Some(outcome),
                Err(err) => {
                    if input.attach_to_wiki == Some(true) {
                        wiki_attach_warning = Some(err);
                    } else {
                        tracing::debug!(%err, %entry_ref, "acp_dispatch: best-effort wiki attach skipped");
                    }
                }
            }
        }

        // 1c. Package structured Research Context header (Wiki, Bib, VFS, MCP hint),
        //     behind the layout of the managed workspace the session runs in.
        let (context_header, packed_context) = build_research_context_header(
            &self.sources,
            self.acp.default_cwd(),
            input.context_refs.as_ref(),
            effective_wiki_entry,
            session_summary.attach_mcp,
        )
        .await;
        let layout_header = workspace_layout_header(
            self.acp.workspaces(),
            session_summary.workspace_id.as_deref(),
            &session_summary.cwd,
        )
        .await;
        let final_prompt = match (layout_header, context_header) {
            (Some(layout), Some(header)) => format!("{layout}{header}{task}"),
            (Some(layout), None) | (None, Some(layout)) => format!("{layout}{task}"),
            (None, None) => task,
        };

        // 2. Dispatch the tracked turn.
        let tracked = match self
            .acp
            .send_prompt_tracked(&session_id, final_prompt)
            .await
        {
            Ok(t) => t,
            Err(acp::AcpError::Busy(msg)) => {
                return Ok(ToolResult::error(format!(
                    "ACP session `{session_id}` is busy ({msg}). Inspect it with `acp_get_session`, wait for it to finish, cancel it via `acp_control_session`, or create a new session for parallel work."
                )));
            }
            Err(err) => {
                return Ok(ToolResult::error(format!(
                    "Failed to dispatch prompt to ACP session `{session_id}`: {err}"
                )));
            }
        };

        ctx.set_metadata(json!({
            "kind": "acp_dispatch",
            "session_id": session_id,
            "turn_id": tracked.turn_id,
            "harness_id": session_summary.harness_id,
            "harness_name": session_summary.harness_name,
            "cwd": session_summary.cwd,
            "wiki_entry_id": session_summary.wiki_entry_id,
            "wiki_cell_id": wiki_attach.as_ref().map(|a| a.cell_id.as_str()),
            "permission_mode": session_summary.permission_mode,
            "workspace_id": session_summary.workspace_id,
        }));
        ctx.emit(
            ProgressRecord::new("status")
                .label(&session_summary.harness_name)
                .status("running")
                .message(format!(
                    "session_id={session_id} turn_id={}",
                    tracked.turn_id
                )),
        );

        let mut cancel_guard = TurnCancelGuard {
            acp: Arc::clone(&self.acp),
            session_id: session_id.clone(),
            armed: true,
        };

        let acp::TrackedTurn {
            mut progress,
            mut outcome,
            turn_id,
            ..
        } = tracked;

        // 3. Pump live progress while awaiting the reliable terminal TurnOutcome.
        let mut timed_out = false;
        let deadline = input
            .timeout_seconds
            .filter(|&secs| secs > 0)
            .map(|secs| tokio::time::Instant::now() + Duration::from_secs(secs));

        let final_outcome = loop {
            tokio::select! {
                res = &mut outcome => {
                    break res.ok();
                }
                maybe_prog = progress.recv() => {
                    if let Some(item) = maybe_prog {
                        emit_turn_progress(ctx, &session_id, item);
                    }
                }
                _ = async {
                    if let Some(at) = deadline {
                        tokio::time::sleep_until(at).await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                } => {
                    timed_out = true;
                    ctx.emit(
                        ProgressRecord::new("status")
                            .label(&session_summary.harness_name)
                            .status("cancelled")
                            .message(format!(
                                "Soft timeout ({}s) reached; cancelling ACP turn",
                                input.timeout_seconds.unwrap_or_default()
                            )),
                    );
                    let _ = self.acp.cancel_turn(&session_id).await;
                    break tokio::time::timeout(CANCEL_WAIT_GRACE, &mut outcome)
                        .await
                        .ok()
                        .and_then(Result::ok);
                }
            }
        };

        // Drain any remaining progress items queued before completion.
        while let Ok(item) = progress.try_recv() {
            emit_turn_progress(ctx, &session_id, item);
        }
        cancel_guard.disarm();

        let Some(turn_outcome) = final_outcome else {
            return Ok(ToolResult::error(format!(
                "ACP session `{session_id}` turn `{turn_id}` ended without a terminal outcome (timed_out={timed_out}). Inspect with `acp_get_session`."
            )));
        };

        let (assistant_text, assistant_text_truncated) =
            truncate_chars(&turn_outcome.assistant_text, max_result_chars);

        let final_status = if turn_outcome.error.is_some() {
            "failed"
        } else if turn_outcome.stop_reason == "cancelled" || timed_out {
            "cancelled"
        } else {
            "success"
        };
        ctx.emit(
            ProgressRecord::new("finished")
                .label(&session_summary.harness_name)
                .status(final_status)
                .message(format!("stop_reason={}", turn_outcome.stop_reason)),
        );

        let refreshed_summary = self
            .acp
            .get_session(&session_id)
            .await
            .map(|d| d.summary)
            .unwrap_or(session_summary);

        // What the harness left in a managed workspace's `outputs/`.
        let produced_outputs = match refreshed_summary.workspace_id.as_deref() {
            Some(id) => self.acp.workspaces().outputs(id).await.ok(),
            None => None,
        };

        let payload = json!({
            "session_id": session_id,
            "turn_id": turn_id,
            "harness_id": refreshed_summary.harness_id,
            "harness_name": refreshed_summary.harness_name,
            "title": refreshed_summary.title,
            "cwd": refreshed_summary.cwd,
            "mcp_attached": refreshed_summary.mcp_attached,
            "permission_mode": refreshed_summary.permission_mode,
            "permission_clamped_to_harness_max": permission_clamped,
            "wiki_entry_id": refreshed_summary.wiki_entry_id,
            "wiki_attach": wiki_attach,
            "wiki_attach_warning": wiki_attach_warning,
            "workspace_id": refreshed_summary.workspace_id,
            "produced_outputs": produced_outputs,
            "context_packed": packed_context_to_json(&packed_context),
            "status": refreshed_summary.status,
            "stop_reason": turn_outcome.stop_reason,
            "timed_out": timed_out,
            "assistant_text": assistant_text,
            "assistant_text_truncated": assistant_text_truncated,
            "tool_calls": turn_outcome.tool_calls,
            "touched_paths": turn_outcome.touched_paths,
            "plan": turn_outcome.plan,
            "usage": turn_outcome.usage,
            "error": turn_outcome.error,
        });

        Ok(ToolResult::success_json(payload))
    }
}
