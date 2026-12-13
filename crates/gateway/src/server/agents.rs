//! Live agent control handlers.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use dag_core::dag::DagTuiSnapshot;
use runtime::control::AgentInfo;

use super::error::{GatewayError, GatewayResult};
use super::state::GatewayState;
use crate::proto::*;

// ── agents ───────────────────────────────────────────────────────────

#[utoipa::path(get, path = "/api/v1/agents", tag = "agents", responses((status = 200, body = Object)))]
pub(crate) async fn list_agents(State(state): State<GatewayState>) -> Json<Vec<AgentInfo>> {
    Json(
        state
            .control
            .get_status()
            .await
            .map(|s| s.agents)
            .unwrap_or_default(),
    )
}

#[utoipa::path(
    post,
    path = "/api/v1/agents",
    tag = "agents",
    request_body = SpawnAgentRequest,
    responses((status = 200, body = SpawnAgentResponse), (status = 409, description = "Agent name conflict or no model configured"))
)]
pub(crate) async fn spawn_agent(
    State(state): State<GatewayState>,
    Json(req): Json<SpawnAgentRequest>,
) -> GatewayResult<Json<SpawnAgentResponse>> {
    let parent_path: agentik_types::AgentPath = req
        .parent_path
        .parse()
        .map_err(|e| format!("invalid parent_path `{}`: {e}", req.parent_path))?;
    let kind = agentik_core::AgentKind::from_name(&req.profile).ok_or_else(|| {
        let roles = agentik_core::AgentKind::ALL
            .iter()
            .map(|k| k.name())
            .collect::<Vec<_>>()
            .join(", ");
        GatewayError::Status(
            StatusCode::BAD_REQUEST,
            format!("unknown agent kind `{}`; expected {roles}", req.profile),
        )
    })?;
    // Model override: a `provider:model` spec or a `group:<id>`
    // selection. Unresolvable specs degrade to the daemon default,
    // matching the TUI's spawn behavior today.
    let model_override = match req.model_spec.as_deref() {
        Some(spec) => Some(
            state
                .models
                .bind(spec)
                .await
                .map_err(GatewayError::Message)?,
        ),
        None => {
            // The host's model slot can be installed-but-empty (daemon
            // started with no active model configured). Rejecting here
            // surfaces a startup-class error at spawn instead of a turn
            // failure later.
            if state.model_slot.load_full().is_none() {
                return Err(GatewayError::Status(
                    StatusCode::CONFLICT,
                    "No model configured on host.".to_string(),
                ));
            }
            None
        }
    };
    // Carry the requested spec (and any resume-flow runtime overrides) into
    // the per-agent config so `agents.config_json` persists them for restarts.
    let mut config = agentik_core::AgentProfileConfig::new(kind);
    config.preferred_model = req.model_spec.clone();
    config.runtime = req.runtime.unwrap_or_default();
    let path = state
        .control
        .spawn_with_config(&req.name, &parent_path, config, model_override)
        .await
        .map_err(|e| GatewayError::Status(StatusCode::CONFLICT, e))?;
    Ok(Json(SpawnAgentResponse { path }))
}

/// Deliver a user message to an agent's next turn (the reply stream is the
/// SSE event channel, same contract the TUI drives today). The runtime
/// confirms enqueue before this returns: an unknown agent or an exited
/// agent loop is an error, not a silent 202.
#[utoipa::path(
    post,
    path = "/api/v1/agents/{name}/messages",
    tag = "agents",
    request_body = DeliverMessageRequest,
    responses(
        (status = 202, description = "Message accepted and enqueued on the agent's command channel"),
        (status = 404, description = "Agent is not in the live registry (re-spawn after restarts)"),
        (status = 503, description = "Agent loop has exited and cannot receive messages"),
        (status = 504, description = "Host runtime did not confirm delivery in time")
    )
)]
pub(crate) async fn deliver_message(
    State(state): State<GatewayState>,
    Path(name): Path<String>,
    Json(req): Json<DeliverMessageRequest>,
) -> GatewayResult<StatusCode> {
    match state.control.deliver_message_tracked(&name, req.text).await {
        Some(Ok(())) => Ok(StatusCode::ACCEPTED),
        Some(Err(message)) if message.contains("is not registered") => {
            Err(GatewayError::Status(StatusCode::NOT_FOUND, message))
        }
        Some(Err(message)) => Err(GatewayError::Status(
            StatusCode::SERVICE_UNAVAILABLE,
            message,
        )),
        None => Err(GatewayError::Status(
            StatusCode::GATEWAY_TIMEOUT,
            format!("host runtime did not confirm delivery to agent '{name}'"),
        )),
    }
}

/// Branch the conversation at one of its messages: a new child agent is
/// spawned whose context is a copy of this agent's, up to and including that
/// message. The agent's own conversation is not touched.
#[utoipa::path(
    post,
    path = "/api/v1/agents/{name}/branch",
    tag = "agents",
    request_body = BranchAgentRequest,
    responses(
        (status = 200, description = "The branch was created", body = BranchAgentResponse),
        (status = 400, description = "The message to branch at is not in the conversation"),
        (status = 404, description = "Agent not found"),
        (status = 409, description = "No model configured, or the conversation has not started"),
        (status = 503, description = "Host runtime did not answer in time")
    )
)]
pub(crate) async fn branch_agent(
    State(state): State<GatewayState>,
    Path(name): Path<String>,
    Json(req): Json<BranchAgentRequest>,
) -> GatewayResult<Json<BranchAgentResponse>> {
    // Resolve from the live registry first, falling back to storage so dormant
    // (persisted-only) agents can also be branched without waking them first.
    let live_path = state
        .control
        .get_agent_info(&name)
        .await
        .and_then(|info| info.path.parse::<agentik_types::AgentPath>().ok());
    let stored_record = match &live_path {
        Some(path) => state
            .infra
            .storage
            .get_agent_by_name(path.as_str())
            .await
            .map_err(|e| GatewayError::Message(e.to_string()))?,
        None => state
            .infra
            .storage
            .get_agent_by_name(&name)
            .await
            .map_err(|e| GatewayError::Message(e.to_string()))?,
    };
    let parent_path = match live_path {
        Some(path) => path,
        None => match &stored_record {
            Some(record) => record
                .name
                .parse::<agentik_types::AgentPath>()
                .map_err(|e| format!("invalid agent path `{}`: {e}", record.name))?,
            None => {
                return Err(GatewayError::Status(
                    StatusCode::NOT_FOUND,
                    format!("agent '{name}' not found"),
                ));
            }
        },
    };
    // The branch is of the same kind and preferences as its parent.
    let mut config = stored_record
        .map(|record| agentik_core::AgentProfileConfig::from_json(&record.config_json))
        .unwrap_or_else(|| {
            agentik_core::AgentProfileConfig::new(agentik_core::AgentKind::Researcher)
        });
    // The model override follows the spawn endpoint's rules.
    let model_override = match config.preferred_model.take() {
        Some(spec) if !spec.is_empty() => {
            config.preferred_model = Some(spec.clone());
            Some(
                state
                    .models
                    .bind(&spec)
                    .await
                    .map_err(GatewayError::Message)?,
            )
        }
        _ => {
            if state.model_slot.load_full().is_none() {
                return Err(GatewayError::Status(
                    StatusCode::CONFLICT,
                    "No model configured on host.".to_string(),
                ));
            }
            None
        }
    };
    let fork = runtime::control::ForkRequest {
        message_id: req.message_id,
        role: if req.role.as_deref() == Some("assistant") {
            runtime::control::ForkRole::Assistant
        } else {
            runtime::control::ForkRole::User
        },
        ordinal: req.ordinal.unwrap_or(1).max(1),
    };
    // The name is the caller's, or the first free one of the default series.
    let wanted = req.name.clone().unwrap_or_else(|| "branch".to_string());
    let mut last_error = String::new();
    for candidate in std::iter::once(wanted.clone()).chain((1..=50).map(|n| format!("branch_{n}")))
    {
        match state
            .control
            .branch_agent(
                &candidate,
                &parent_path,
                config.clone(),
                model_override.clone(),
                fork.clone(),
            )
            .await
        {
            Ok(path) => return Ok(Json(BranchAgentResponse { path })),
            Err(error) if error.contains(runtime::control::BRANCH_NAME_TAKEN) => {
                last_error = error;
                continue;
            }
            Err(error) => return Err(GatewayError::Status(StatusCode::CONFLICT, error)),
        }
    }
    Err(GatewayError::Status(StatusCode::CONFLICT, last_error))
}

#[utoipa::path(post, path = "/api/v1/agents/{name}/cancel", tag = "agents", responses((status = 202, description = "Cancel requested")))]
pub(crate) async fn cancel_agent(
    State(state): State<GatewayState>,
    Path(name): Path<String>,
) -> StatusCode {
    state.control.cancel_agent(&name);
    StatusCode::ACCEPTED
}

#[utoipa::path(post, path = "/api/v1/agents/{name}/compact", tag = "agents", responses((status = 202, description = "Compaction requested")))]
pub(crate) async fn compact_agent(
    State(state): State<GatewayState>,
    Path(name): Path<String>,
) -> StatusCode {
    state.control.compact_agent(&name);
    StatusCode::ACCEPTED
}

#[utoipa::path(post, path = "/api/v1/agents/{name}/shutdown", tag = "agents", responses((status = 202, description = "Shutdown requested")))]
pub(crate) async fn shutdown_agent(
    State(state): State<GatewayState>,
    Path(name): Path<String>,
) -> StatusCode {
    state.control.shutdown_agent(&name);
    StatusCode::ACCEPTED
}

#[utoipa::path(get, path = "/api/v1/agents/{name}/model", tag = "agents", responses((status = 200, body = AgentModelInfoView), (status = 404, description = "Agent not found")))]
pub(crate) async fn get_agent_model(
    State(state): State<GatewayState>,
    Path(name): Path<String>,
) -> GatewayResult<Json<AgentModelInfoView>> {
    let info = if let Some(info) = state.control.agent_model_info(&name).await {
        info
    } else {
        // Not live: report what the stored selection would run on. A
        // group has no current member before its first turn, so only the
        // group's name is known and the stand-in model fills the rest.
        let record = state
            .infra
            .storage
            .get_agent_by_name(&name)
            .await
            .map_err(|e| e.to_string())?
            .ok_or_else(|| {
                GatewayError::Status(StatusCode::NOT_FOUND, format!("agent `{name}` not found"))
            })?;
        let config = agentik_core::AgentProfileConfig::from_json(&record.config_json);
        let (model, group) = match config.preferred_model.as_deref() {
            Some(spec) => {
                let binding = state
                    .models
                    .bind(spec)
                    .await
                    .map_err(GatewayError::Message)?;
                let group = match &binding {
                    runtime::model_actor::ModelBinding::Group { group_name, .. } => {
                        Some(group_name.clone())
                    }
                    runtime::model_actor::ModelBinding::Model(_) => None,
                };
                (binding.placeholder(), group)
            }
            None => (
                state
                    .model_slot
                    .load_full()
                    .ok_or_else(|| GatewayError::Message("No model configured on host.".into()))?
                    .as_ref()
                    .clone(),
                None,
            ),
        };
        let info = &model.model_info;
        let effort = if info.supports_thinking {
            Some(
                config
                    .runtime
                    .reasoning_effort
                    .or(state.infra.memory.runtime_config().reasoning_effort)
                    .unwrap_or_else(|| {
                        if info.thinking_required && !info.thinking_enabled {
                            agentik_types::ReasoningEffort::Low
                        } else {
                            agentik_types::ReasoningEffort::default()
                        }
                    }),
            )
        } else {
            None
        };
        runtime::control::AgentModelInfo {
            spec: model.model_spec(),
            context_length: info.context_length,
            reasoning_effort: effort,
            group,
            switch_reason: None,
        }
    };
    Ok(Json(AgentModelInfoView {
        model: info.spec,
        context_length: info.context_length,
        reasoning_effort: info.reasoning_effort.map(|e| e.as_str().to_string()),
        group: info.group,
        switch_reason: info.switch_reason,
    }))
}

/// Hot-swap an agent's model and persist the preference in its stored
/// record (mirrors the TUI's `set_agent_model` + `persist_agent_model`).
#[utoipa::path(put, path = "/api/v1/agents/{name}/model", tag = "agents", request_body = SetAgentModelRequest, responses((status = 202, description = "Model updated"), (status = 400, description = "Model could not be resolved")))]
pub(crate) async fn set_agent_model(
    State(state): State<GatewayState>,
    Path(name): Path<String>,
    Json(req): Json<SetAgentModelRequest>,
) -> GatewayResult<StatusCode> {
    // The binding's models carry the token-rotation callback; the actor
    // persists refreshed tokens when it fires. `spec` is `provider:model`
    // or `group:<id>`.
    let binding = state
        .models
        .bind(&req.spec)
        .await
        .map_err(GatewayError::Message)?;
    let storage = &state.infra.storage;
    let mut record = storage
        .get_agent_by_name(&name)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| {
            GatewayError::Status(StatusCode::NOT_FOUND, format!("agent `{name}` not found"))
        })?;
    let mut config = agentik_core::AgentProfileConfig::from_json(&record.config_json);
    config.preferred_model = Some(req.spec);
    record.config_json = config.to_json();
    record.last_active = chrono::Utc::now().timestamp_millis();
    storage
        .upsert_agent(record)
        .await
        .map_err(|e| e.to_string())?;
    state.control.set_agent_binding(&name, binding);
    Ok(StatusCode::ACCEPTED)
}

#[utoipa::path(get, path = "/api/v1/agents/{name}/flow", tag = "agents", responses((status = 200, body = Object), (status = 500, description = "Flow view failed")))]
pub(crate) async fn get_agent_flow(
    State(state): State<GatewayState>,
    Path(name): Path<String>,
) -> GatewayResult<Json<data_engine::flow::FlowView>> {
    let client = state.infra.engine_manager.client_for_agent(&name);
    let view = client
        .get_flow_view()
        .await
        .map_err(|e| GatewayError::Status(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(view))
}

/// Live browser monitor snapshot for an agent. Returns 200 with
/// `live: false` when no session is up (non-browser agent, or the session
/// dropped) — polling clients prefer that over 404 churn.
#[utoipa::path(
    get,
    path = "/api/v1/agents/{name}/browser",
    tag = "agents",
    responses((status = 200, body = BrowserMonitorView))
)]
pub(crate) async fn get_agent_browser(
    State(state): State<GatewayState>,
    Path(name): Path<String>,
) -> GatewayResult<Json<BrowserMonitorView>> {
    use base64::Engine as _;

    let Some(session) = state.infra.live_browser_session(&name).await else {
        return Ok(Json(BrowserMonitorView {
            live: false,
            active_index: 0,
            tabs: Vec::new(),
            screenshot: None,
        }));
    };
    let tabs = session
        .list_tabs()
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|tab| BrowserTabView {
            url: tab.url,
            title: tab.title,
        })
        .collect();
    let active_index = session.active_index().await;
    // Best-effort capture: a tab navigating or closing mid-capture just
    // yields a frame-less snapshot rather than an error.
    let screenshot = match session.tab(None).await {
        Ok(tab) => tab
            .screenshot()
            .await
            .ok()
            .map(|png| base64::engine::general_purpose::STANDARD.encode(png)),
        Err(_) => None,
    };
    Ok(Json(BrowserMonitorView {
        live: true,
        active_index,
        tabs,
        screenshot,
    }))
}

#[utoipa::path(get, path = "/api/v1/agents/{name}/dag", tag = "agents", responses((status = 200, body = Object), (status = 500, description = "DAG snapshot failed")))]
pub(crate) async fn get_agent_dag(
    State(state): State<GatewayState>,
    Path(name): Path<String>,
) -> GatewayResult<Json<DagTuiSnapshot>> {
    // Pure SharedInfra operation — no host lock involved.
    let client = state.infra.engine_manager.client_for_agent(&name);
    let snapshot = client
        .dag_tui_snapshot()
        .await
        .map_err(|e| GatewayError::Status(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(snapshot))
}

#[utoipa::path(get, path = "/api/v1/agents/{name}/config", tag = "agents", responses((status = 200, body = AgentRuntimeConfigView), (status = 404, description = "Agent not found")))]
pub(crate) async fn get_agent_config(
    State(state): State<GatewayState>,
    Path(name): Path<String>,
) -> GatewayResult<Json<AgentRuntimeConfigView>> {
    let record = state
        .infra
        .storage
        .get_agent_by_name(&name)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| {
            GatewayError::Status(StatusCode::NOT_FOUND, format!("agent `{name}` not found"))
        })?;
    let config = agentik_core::AgentProfileConfig::from_json(&record.config_json);
    let mut effective = state.infra.memory.runtime_config();
    if let Some(enabled) = config.runtime.use_memory {
        effective.use_memory = enabled;
    }
    if let Some(enabled) = config.runtime.generate_memory {
        effective.generate_memory = enabled;
    }
    if let Some(effort) = config.runtime.reasoning_effort {
        effective.reasoning_effort = Some(effort);
    }
    Ok(Json(AgentRuntimeConfigView {
        runtime: config.runtime,
        effective,
    }))
}

#[utoipa::path(put, path = "/api/v1/agents/{name}/config", tag = "agents", request_body = SetAgentRuntimeConfigRequest, responses((status = 200, body = AgentRuntimeConfigView), (status = 400, description = "Invalid agent configuration")))]
pub(crate) async fn set_agent_config(
    State(state): State<GatewayState>,
    Path(name): Path<String>,
    Json(req): Json<SetAgentRuntimeConfigRequest>,
) -> GatewayResult<Json<AgentRuntimeConfigView>> {
    let mut record = state
        .infra
        .storage
        .get_agent_by_name(&name)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| {
            GatewayError::Status(StatusCode::NOT_FOUND, format!("agent `{name}` not found"))
        })?;
    let runtime = req.runtime;
    // Round-trip through the tolerant parse so legacy full-profile rows are
    // canonicalized to the new shape on write; kind and preferred_model
    // survive.
    let mut config = agentik_core::AgentProfileConfig::from_json(&record.config_json);
    config.runtime = runtime.clone();
    record.config_json = config.to_json();
    record.last_active = chrono::Utc::now().timestamp_millis();
    state
        .infra
        .storage
        .upsert_agent(record)
        .await
        .map_err(|e| e.to_string())?;

    let effective = state
        .control
        .set_agent_runtime_config(&name, runtime.clone())
        .await;
    let effective = match effective {
        Ok(effective) => effective,
        Err(error) => {
            let status = state
                .control
                .get_status()
                .await
                .ok_or_else(|| GatewayError::Message("Host unavailable".to_string()))?;
            if status
                .agents
                .iter()
                .any(|agent| agent.path.as_str() == name)
            {
                return Err(GatewayError::Message(error.to_string()));
            }
            let mut effective = state.infra.memory.runtime_config();
            if let Some(value) = runtime.use_memory {
                effective.use_memory = value;
            }
            if let Some(value) = runtime.generate_memory {
                effective.generate_memory = value;
            }
            if let Some(value) = runtime.reasoning_effort {
                effective.reasoning_effort = Some(value);
            }
            effective
        }
    };
    Ok(Json(AgentRuntimeConfigView { runtime, effective }))
}
