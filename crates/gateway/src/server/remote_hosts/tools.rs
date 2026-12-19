use std::sync::Arc;

use acp::AcpManager;
use acp::mcp::relay::{BUILTIN_REMOTE, BuiltinMcp};
use axum::extract::{Path as RoutePath, State};
use serde_json::{Value, json};

use super::*;

struct RemoteMcp {
    hosts: RemoteHosts,
    acp: std::sync::Weak<AcpManager>,
}

pub(crate) async fn register_mcp(acp: &Arc<AcpManager>, hosts: RemoteHosts) {
    acp.relay()
        .register_builtin(
            BUILTIN_REMOTE,
            Arc::new(RemoteMcp {
                hosts,
                acp: Arc::downgrade(acp),
            }),
        )
        .await;
}

#[derive(Deserialize, Serialize)]
struct Target {
    executor_id: Uuid,
    workspace_id: String,
}

#[derive(Deserialize)]
struct ChangeGrant {
    #[serde(flatten)]
    target: Target,
    enabled: bool,
}

pub(super) fn routes() -> Router<GatewayState> {
    Router::new().route(
        "/acp/sessions/{session}/remote-targets",
        get(list_grants).put(change_grant),
    )
}

async fn list_grants(
    State(state): State<GatewayState>,
    RoutePath(session): RoutePath<String>,
) -> ApiResult<Value> {
    session_exists(&state.acp, &session).await?;
    Ok(Json(visible_hosts(&state.remote_hosts, &session).await))
}

async fn session_exists(acp: &AcpManager, session: &str) -> Result<(), ApiError> {
    acp.session_has_mcp(session)
        .await
        .map_err(|_| error(StatusCode::NOT_FOUND, "ACP session not found"))?;
    Ok(())
}

async fn change_grant(
    State(state): State<GatewayState>,
    RoutePath(session): RoutePath<String>,
    Json(change): Json<ChangeGrant>,
) -> Result<StatusCode, ApiError> {
    session_exists(&state.acp, &session).await?;
    let id = change.target.executor_id;
    let workspace = change.target.workspace_id;
    let registry = &state.remote_hosts;
    let attempt = if change.enabled {
        let (attempt, _) = ready_target(registry, id).await?;
        let rows = workspaces(State(state.clone()), RoutePath(id)).await?.0;
        if !rows.iter().any(|row| row.id == workspace) {
            return Err(error(StatusCode::NOT_FOUND, "Remote workspace not found"));
        }
        Some(attempt)
    } else {
        None
    };
    let mut hosts = registry.hosts.lock().await;
    let host = hosts.get_mut(&id).ok_or_else(missing)?;
    let key = (session, workspace);
    if let Some(attempt) = attempt {
        if !matches!(&host.connection, Connection::Ready(tunnel) if tunnel.attempt == attempt) {
            return Err(error(StatusCode::CONFLICT, "Remote connection changed"));
        }
        host.grants.entry(key).or_default();
    } else if let Some(token) = host.grants.remove(&key) {
        token.cancel();
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn visible_hosts(registry: &RemoteHosts, session: &str) -> Value {
    let hosts = registry.hosts.lock().await;
    let mut visible = Vec::new();
    for host in hosts.values() {
        let mut workspace_ids: Vec<_> = host
            .grants
            .keys()
            .filter(|(sid, _)| sid == session)
            .map(|(_, workspace)| workspace)
            .collect();
        if !workspace_ids.is_empty() {
            workspace_ids.sort();
            visible.push(json!({
                "executor_id":host.config.executor_id,
                "label":host.config.label,
                "state":host.view().state,
                "workspace_ids":workspace_ids
            }));
        }
    }
    json!(visible)
}

async fn ready_target(registry: &RemoteHosts, id: Uuid) -> Result<(Uuid, String), ApiError> {
    let hosts = registry.hosts.lock().await;
    let host = hosts.get(&id).ok_or_else(missing)?;
    let Connection::Ready(tunnel) = &host.connection else {
        return Err(error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Remote host is offline",
        ));
    };
    Ok((tunnel.attempt, host.config.label.clone()))
}

#[derive(Deserialize)]
struct JobArgs {
    #[serde(flatten)]
    target: Target,
    job_id: Uuid,
}

#[derive(Deserialize)]
struct ExecArgs {
    #[serde(flatten)]
    target: Target,
    argv: Vec<String>,
    retry_job_id: Option<Uuid>,
}

#[derive(Deserialize)]
struct LogArgs {
    #[serde(flatten)]
    job: JobArgs,
    stream: String,
    #[serde(default)]
    offset: u64,
}

struct AuthorizedTarget {
    label: String,
    attempt: Uuid,
    grant: CancellationToken,
}

impl AuthorizedTarget {
    fn scope<'a>(&'a self, turn: Option<&'a CancellationToken>) -> Option<RequestScope<'a>> {
        Some(RequestScope {
            attempt: self.attempt,
            revoked: &self.grant,
            turn,
        })
    }
}

impl RemoteMcp {
    async fn authorize(
        &self,
        session: &str,
        target: &Target,
    ) -> Result<AuthorizedTarget, ApiError> {
        let hosts = self.hosts.hosts.lock().await;
        let host = hosts.get(&target.executor_id).ok_or_else(forbidden)?;
        let grant = host
            .grants
            .get(&(session.to_owned(), target.workspace_id.clone()))
            .cloned()
            .ok_or_else(forbidden)?;
        let Connection::Ready(tunnel) = &host.connection else {
            return Err(error(
                StatusCode::SERVICE_UNAVAILABLE,
                "Remote host is offline",
            ));
        };
        Ok(AuthorizedTarget {
            label: host.config.label.clone(),
            attempt: tunnel.attempt,
            grant,
        })
    }

    fn owned_job(&self, session: &str, args: &JobArgs) -> Result<JobIntent, ApiError> {
        let path = self
            .hosts
            .jobs
            .join(format!("{}-{}.json", args.target.executor_id, args.job_id));
        let bytes = std::fs::read(path).map_err(|_| forbidden())?;
        let intent: JobIntent = serde_json::from_slice(&bytes).map_err(|_| forbidden())?;
        if intent.session_id.as_deref() != Some(session)
            || intent.request.workspace_id != args.target.workspace_id
        {
            return Err(forbidden());
        }
        Ok(intent)
    }

    async fn workspace_root(
        &self,
        target: &Target,
        authorization: &AuthorizedTarget,
    ) -> Result<PathBuf, ApiError> {
        let Json(rows) = request_scoped(
            &self.hosts,
            target.executor_id,
            reqwest::Method::GET,
            "/workspaces",
            None,
            None,
            authorization.scope(None),
        )
        .await?;
        let rows: Vec<Workspace> = serde_json::from_value(rows)
            .map_err(|_| error(StatusCode::BAD_GATEWAY, "Invalid workspace response"))?;
        rows.into_iter()
            .find(|row| row.id == target.workspace_id)
            .map(|row| row.root_path)
            .ok_or_else(|| error(StatusCode::NOT_FOUND, "Remote workspace not found"))
    }

    async fn call(&self, session: &str, name: &str, args: Value) -> Result<Value, ApiError> {
        let acp = self.acp.upgrade().ok_or_else(forbidden)?;
        if !acp.session_has_mcp(session).await.unwrap_or(false) {
            return Err(forbidden());
        }
        match name {
            "remote_list_hosts" => Ok(visible_hosts(&self.hosts, session).await),
            "remote_list_workspaces" => {
                #[derive(Deserialize)]
                struct HostArg {
                    executor_id: Uuid,
                }
                let HostArg { executor_id } = parse(args)?;
                let grants = {
                    let hosts = self.hosts.hosts.lock().await;
                    let host = hosts.get(&executor_id).ok_or_else(forbidden)?;
                    host.grants
                        .iter()
                        .filter(|((sid, _), _)| sid == session)
                        .map(|((_, workspace), token)| (workspace.clone(), token.clone()))
                        .collect::<HashMap<_, _>>()
                };
                let grant = grants.values().next().ok_or_else(forbidden)?;
                let (attempt, _) = ready_target(&self.hosts, executor_id).await?;
                let Json(rows) = request_scoped(
                    &self.hosts,
                    executor_id,
                    reqwest::Method::GET,
                    "/workspaces",
                    None,
                    None,
                    Some(RequestScope {
                        attempt,
                        revoked: grant,
                        turn: None,
                    }),
                )
                .await?;
                let mut rows: Vec<Workspace> = serde_json::from_value(rows)
                    .map_err(|_| error(StatusCode::BAD_GATEWAY, "Invalid workspace response"))?;
                rows.retain(|row| {
                    grants
                        .get(&row.id)
                        .is_some_and(|grant| !grant.is_cancelled())
                });
                Ok(json!(rows))
            }
            "remote_exec" => self.execute(&acp, session, parse(args)?).await,
            "remote_job_status" | "remote_job_logs" | "remote_job_cancel" => {
                self.job_tool(&acp, session, name, args).await
            }
            _ => Err(error(StatusCode::BAD_REQUEST, "Unknown remote tool")),
        }
    }

    async fn execute(
        &self,
        acp: &Arc<AcpManager>,
        session: &str,
        args: ExecArgs,
    ) -> Result<Value, ApiError> {
        let authorization = self.authorize(session, &args.target).await?;
        let job_id = args.retry_job_id.unwrap_or_else(Uuid::new_v4);
        let job = JobArgs {
            target: args.target,
            job_id,
        };
        let input = JobRequest {
            workspace_id: job.target.workspace_id.clone(),
            argv: args.argv,
        };
        if input.argv.first().is_none_or(|program| program.is_empty())
            || input.argv.iter().any(|arg| arg.contains('\0'))
        {
            return Err(error(StatusCode::BAD_REQUEST, "Provide a valid argv"));
        }
        if args.retry_job_id.is_some() && self.owned_job(session, &job)?.request != input {
            return Err(error(
                StatusCode::CONFLICT,
                "Retry parameters differ from the original request",
            ));
        }
        let root = self.workspace_root(&job.target, &authorization).await?;
        let approved = acp.approve_remote_operation(session, format!("Run command on {}", authorization.label),
            json!({"executor_id":job.target.executor_id, "workspace_id":input.workspace_id, "cwd":root, "argv":input.argv, "job_id":job_id}),
            authorization.grant.clone(),
        ).await.map_err(|e| error(StatusCode::FORBIDDEN, e.to_string()))?;
        if !acp.session_has_mcp(session).await.unwrap_or(false) {
            return Err(forbidden());
        }
        let id = job.target.executor_id;
        if !self
            .hosts
            .record_submission(id, job_id, &input, Some(session))
            .map_err(|e| {
                tracing::warn!(%e, "Cannot record remote job");
                error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Cannot record remote job",
                )
            })?
        {
            return Err(error(StatusCode::CONFLICT, "Task ID already in use"));
        }
        let result = request_scoped(
            &self.hosts,
            id,
            reqwest::Method::PUT,
            &format!("/jobs/{job_id}"),
            None,
            Some(json!(input)),
            authorization.scope(Some(&approved)),
        )
        .await;
        result.map(|Json(value)| value).map_err(|(status, Json(body))| {
            (status, Json(json!({"job_id":job_id,"executor_id":id,"workspace_id":input.workspace_id,"detail":body})))
        })
    }

    async fn job_tool(
        &self,
        acp: &Arc<AcpManager>,
        session: &str,
        name: &str,
        args: Value,
    ) -> Result<Value, ApiError> {
        let (job, log) = if name == "remote_job_logs" {
            let LogArgs {
                job,
                stream,
                offset,
            } = parse(args)?;
            if !matches!(stream.as_str(), "stdout" | "stderr") {
                return Err(error(StatusCode::BAD_REQUEST, "Select stdout or stderr"));
            }
            (
                job,
                Some(format!("stream={stream}&offset={offset}&limit=8192")),
            )
        } else {
            (parse(args)?, None)
        };
        let authorization = self.authorize(session, &job.target).await?;
        let intent = self.owned_job(session, &job)?;
        let path = format!("/jobs/{}", job.job_id);
        let (method, path, approved) = match name {
            "remote_job_cancel" => {
                let root = self.workspace_root(&job.target, &authorization).await?;
                let approved = acp.approve_remote_operation(session, format!("Cancel task on {}", authorization.label),
                    json!({"executor_id":job.target.executor_id, "workspace_id":job.target.workspace_id, "cwd":root, "argv":intent.request.argv, "job_id":job.job_id}),
                    authorization.grant.clone(),
                ).await.map_err(|e| error(StatusCode::FORBIDDEN, e.to_string()))?;
                if !acp.session_has_mcp(session).await.unwrap_or(false) {
                    return Err(forbidden());
                }
                (
                    reqwest::Method::POST,
                    format!("{path}/cancel"),
                    Some(approved),
                )
            }
            "remote_job_logs" => (reqwest::Method::GET, format!("{path}/logs"), None),
            _ => (reqwest::Method::GET, path, None),
        };
        let Json(mut value) = request_scoped(
            &self.hosts,
            job.target.executor_id,
            method,
            &path,
            log.as_deref(),
            None,
            authorization.scope(approved.as_ref()),
        )
        .await?;
        if log.is_some()
            && let Some(bytes) = value.as_object_mut().and_then(|obj| obj.remove("bytes"))
        {
            let bytes: Vec<u8> = serde_json::from_value(bytes)
                .map_err(|_| error(StatusCode::BAD_GATEWAY, "Invalid log response"))?;
            value["text"] = json!(String::from_utf8_lossy(&bytes));
        }
        Ok(value)
    }
}

fn forbidden() -> ApiError {
    error(
        StatusCode::FORBIDDEN,
        "Remote target or task is not granted to this session",
    )
}

fn parse<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, ApiError> {
    serde_json::from_value(value).map_err(|e| error(StatusCode::BAD_REQUEST, e.to_string()))
}

fn tools_list() -> Value {
    let executor = json!({"type":"string","format":"uuid"});
    let workspace = json!({"type":"string"});
    let job = json!({"type":"string","format":"uuid"});
    let tool = |name, description, properties, required| {
        json!({
            "name":name,"description":description,
            "inputSchema":{"type":"object","properties":properties,"required":required}
        })
    };
    json!({"tools":[
        tool("remote_list_hosts", "List remote executors granted to this ACP session", json!({}), json!([])),
        tool("remote_list_workspaces", "List granted workspaces on a remote executor", json!({"executor_id":executor}), json!(["executor_id"])),
        tool("remote_exec", "Request one-time approval to execute a command on a granted remote workspace. Preserve the returned job ID. Use retry_job_id with the original arguments after checking an uncertain outcome.", json!({"executor_id":executor,"workspace_id":workspace,"argv":{"type":"array","minItems":1,"items":{"type":"string"}},"retry_job_id":job}), json!(["executor_id","workspace_id","argv"])),
        tool("remote_job_status", "Read a task created by this session", json!({"executor_id":executor,"workspace_id":workspace,"job_id":job}), json!(["executor_id","workspace_id","job_id"])),
        tool("remote_job_logs", "Read an incremental stdout or stderr chunk and its next byte offset", json!({"executor_id":executor,"workspace_id":workspace,"job_id":job,"stream":{"enum":["stdout","stderr"],"type":"string"},"offset":{"type":"integer","minimum":0}}), json!(["executor_id","workspace_id","job_id","stream"])),
        tool("remote_job_cancel", "Request one-time approval to cancel a task created by this session", json!({"executor_id":executor,"workspace_id":workspace,"job_id":job}), json!(["executor_id","workspace_id","job_id"])),
    ]})
}

#[async_trait::async_trait]
impl BuiltinMcp for RemoteMcp {
    async fn dispatch(&self, session_id: Option<&str>, request: &Value) -> Option<Value> {
        let id = request.get("id")?;
        let params = &request["params"];
        let result = match request["method"].as_str() {
            Some("initialize") => json!({
                "protocolVersion":params["protocolVersion"].as_str().filter(|v| matches!(*v,"2024-11-05"|"2025-03-26"|"2025-06-18"|"2025-11-25")).unwrap_or("2025-03-26"),
                "serverInfo":{"name":BUILTIN_REMOTE,"version":env!("CARGO_PKG_VERSION")},
                "capabilities":{"tools":{"listChanged":false}},
            }),
            Some("ping") => json!({}),
            Some("tools/list") => tools_list(),
            Some("tools/call") => {
                let result = match (session_id, params["name"].as_str()) {
                    (Some(session), Some(name)) if !session.starts_with("probe:") => {
                        self.call(session, name, params["arguments"].clone()).await
                    }
                    _ => Err(forbidden()),
                };
                let (value, is_error) = match result {
                    Ok(value) => (value, false),
                    Err((status, Json(body))) => {
                        (json!({"status":status.as_u16(),"detail":body}), true)
                    }
                };
                json!({"content":[{"type":"text","text":value.to_string()}],"isError":is_error})
            }
            _ => {
                return Some(
                    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}}),
                );
            }
        };
        Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
    }
}
