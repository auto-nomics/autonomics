use std::collections::HashMap;
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path as RoutePath, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use remote_execution_protocol::{
    EXPECTED_BOOT, EXPECTED_EXECUTOR, Identity, JobRequest, PROTOCOL, Workspace,
};
use serde::{Deserialize, Serialize};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::state::GatewayState;

mod tools;
pub(crate) use tools::register_mcp;

#[derive(Clone, Deserialize, Serialize)]
struct HostConfig {
    executor_id: Uuid,
    label: String,
    ssh_alias: String,
    socket: PathBuf,
}

#[derive(Clone)]
pub(crate) struct RemoteHosts {
    file: PathBuf,
    jobs: PathBuf,
    hosts: Arc<Mutex<HashMap<Uuid, Host>>>,
}

struct Host {
    config: HostConfig,
    connection: Connection,
    grants: HashMap<(String, String), CancellationToken>,
}

enum Connection {
    Offline,
    Connecting(CancellationToken),
    Reconnecting(CancellationToken, String),
    Ready(ReadyConnection),
    Failed(String),
}

struct ReadyConnection {
    attempt: Uuid,
    client: reqwest::Client,
    boot_id: Uuid,
    cancel: CancellationToken,
    lost: CancellationToken,
}

struct Tunnel {
    child: Child,
    client: reqwest::Client,
    identity: Identity,
    _directory: tempfile::TempDir,
}

#[derive(Serialize)]
struct HostView {
    #[serde(flatten)]
    config: HostConfig,
    state: &'static str,
    error: Option<String>,
}

type ApiError = (StatusCode, Json<serde_json::Value>);
type ApiResult<T> = Result<Json<T>, ApiError>;

fn error(status: StatusCode, message: impl Into<String>) -> ApiError {
    (status, Json(serde_json::json!({"error": message.into()})))
}

fn missing() -> ApiError {
    error(StatusCode::NOT_FOUND, "Remote host is not registered")
}

impl Host {
    fn view(&self) -> HostView {
        let (state, error) = match &self.connection {
            Connection::Offline => ("offline", None),
            Connection::Connecting(_) => ("connecting", None),
            Connection::Reconnecting(_, reason) => ("reconnecting", Some(reason.clone())),
            Connection::Ready(_) => ("ready", None),
            Connection::Failed(message) => ("failed", Some(message.clone())),
        };
        HostView {
            config: self.config.clone(),
            state,
            error,
        }
    }
}

// The flattened request also reads submissions recorded before ACP support.
#[derive(Deserialize, Serialize, PartialEq)]
struct JobIntent {
    #[serde(flatten)]
    request: JobRequest,
    #[serde(default)]
    session_id: Option<String>,
}

impl RemoteHosts {
    pub(crate) fn load(state_dir: &Path) -> io::Result<Self> {
        let file = state_dir.join("remote-executors.json");
        let configs: Vec<HostConfig> = match std::fs::read(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error),
        };
        let hosts = configs
            .into_iter()
            .map(|config| {
                (
                    config.executor_id,
                    Host {
                        config,
                        connection: Connection::Offline,
                        grants: HashMap::new(),
                    },
                )
            })
            .collect();
        Ok(Self {
            file,
            jobs: state_dir.join("remote-executor-jobs"),
            hosts: Arc::new(Mutex::new(hosts)),
        })
    }

    fn record_submission(
        &self,
        executor: Uuid,
        job: Uuid,
        input: &JobRequest,
        session_id: Option<&str>,
    ) -> io::Result<bool> {
        let intent = JobIntent {
            request: input.clone(),
            session_id: session_id.map(str::to_owned),
        };
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.jobs)?;
        let target = self.jobs.join(format!("{executor}-{job}.json"));
        let mut temp = tempfile::NamedTempFile::new_in(&self.jobs)?;
        serde_json::to_writer(&mut temp, &intent)?;
        temp.as_file().sync_all()?;
        match temp.persist_noclobber(&target) {
            Ok(_) => {
                std::fs::File::open(&self.jobs)?.sync_all()?;
                std::fs::File::open(self.jobs.parent().expect("local state directory"))?
                    .sync_all()?;
                Ok(true)
            }
            Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => {
                let prior: JobIntent = serde_json::from_slice(&std::fs::read(target)?)?;
                Ok(prior == intent)
            }
            Err(e) => Err(e.error),
        }
    }

    fn save<'a>(&self, configs: impl Iterator<Item = &'a HostConfig>) -> io::Result<()> {
        let mut file =
            tempfile::NamedTempFile::new_in(self.file.parent().expect("state directory"))?;
        serde_json::to_writer(&mut file, &configs.collect::<Vec<_>>())?;
        file.as_file().sync_all()?;
        file.persist(&self.file)?;
        Ok(())
    }
}

pub(super) fn routes() -> Router<GatewayState> {
    Router::new()
        .merge(tools::routes())
        .route("/hosts", get(list).post(register))
        .route("/hosts/{id}", axum::routing::delete(remove))
        .route("/hosts/{id}/connect", post(connect))
        .route("/hosts/{id}/disconnect", post(disconnect))
        .route("/hosts/{id}/workspaces", get(workspaces))
        .route("/hosts/{id}/jobs/{job}", put(submit_job).get(job_status))
        .route("/hosts/{id}/jobs/{job}/logs", get(job_logs))
        .route("/hosts/{id}/jobs/{job}/cancel", post(cancel_job))
}

async fn list(State(state): State<GatewayState>) -> Json<Vec<HostView>> {
    let hosts = state.remote_hosts.hosts.lock().await;
    let mut views: Vec<_> = hosts.values().map(Host::view).collect();
    views.sort_by(|a, b| a.config.label.cmp(&b.config.label));
    Json(views)
}

async fn register(
    State(state): State<GatewayState>,
    Json(config): Json<HostConfig>,
) -> ApiResult<HostView> {
    let alias = &config.ssh_alias;
    if config.label.trim().is_empty()
        || alias.is_empty()
        || alias.starts_with('-')
        || !alias
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        || !config.socket.is_absolute()
        || !config
            .socket
            .as_os_str()
            .as_encoded_bytes()
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || b"/._-".contains(c))
    {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "Provide a label, an OpenSSH alias and an absolute socket path without spaces",
        ));
    }
    let registry = &state.remote_hosts;
    let mut hosts = registry.hosts.lock().await;
    if hosts.contains_key(&config.executor_id) {
        return Err(error(
            StatusCode::CONFLICT,
            "Executor is already registered",
        ));
    }
    registry
        .save(hosts.values().map(|host| &host.config).chain([&config]))
        .map_err(|_| {
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Cannot persist remote hosts",
            )
        })?;
    let host = Host {
        config,
        connection: Connection::Offline,
        grants: HashMap::new(),
    };
    let view = host.view();
    hosts.insert(host.config.executor_id, host);
    Ok(Json(view))
}

async fn remove(
    State(state): State<GatewayState>,
    RoutePath(id): RoutePath<Uuid>,
) -> Result<StatusCode, ApiError> {
    let registry = &state.remote_hosts;
    let mut hosts = registry.hosts.lock().await;
    if !hosts.contains_key(&id) {
        return Err(missing());
    }
    registry
        .save(
            hosts
                .iter()
                .filter(|(key, _)| **key != id)
                .map(|(_, host)| &host.config),
        )
        .map_err(|_| {
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Cannot persist remote hosts",
            )
        })?;
    if let Some(host) = hosts.remove(&id) {
        for token in host.grants.into_values() {
            token.cancel();
        }
        drop_connection(host.connection);
    }
    Ok(StatusCode::NO_CONTENT)
}

fn drop_connection(connection: Connection) {
    match connection {
        Connection::Connecting(cancel) | Connection::Reconnecting(cancel, _) => cancel.cancel(),
        Connection::Ready(connection) => connection.cancel.cancel(),
        Connection::Offline | Connection::Failed(_) => {}
    }
}

async fn disconnect(
    State(state): State<GatewayState>,
    RoutePath(id): RoutePath<Uuid>,
) -> ApiResult<HostView> {
    let mut hosts = state.remote_hosts.hosts.lock().await;
    let host = hosts.get_mut(&id).ok_or_else(missing)?;
    drop_connection(std::mem::replace(&mut host.connection, Connection::Offline));
    Ok(Json(host.view()))
}

async fn connect(
    State(state): State<GatewayState>,
    RoutePath(id): RoutePath<Uuid>,
) -> ApiResult<HostView> {
    let registry = state.remote_hosts;
    let mut hosts = registry.hosts.lock().await;
    let host = hosts.get_mut(&id).ok_or_else(missing)?;
    let view = host.view();
    if matches!(
        host.connection,
        Connection::Ready(_) | Connection::Connecting(_) | Connection::Reconnecting(_, _)
    ) {
        return Ok(Json(view));
    }
    let cancel = CancellationToken::new();
    host.connection = Connection::Connecting(cancel.clone());
    let config = host.config.clone();
    let view = host.view();
    drop(hosts);
    tokio::spawn(async move {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => {}
            _ = state.shutdown.cancelled() => {}
            _ = supervise(&registry, &config, &cancel) => {}
        }
    });
    Ok(Json(view))
}

const RETRY_DELAYS: [u64; 5] = [1, 2, 4, 8, 16];

enum OpenError {
    Retry(String),
    Blocked(String),
}

impl From<String> for OpenError {
    fn from(error: String) -> Self {
        Self::Retry(error)
    }
}

async fn publish(
    registry: &RemoteHosts,
    id: Uuid,
    cancel: &CancellationToken,
    connection: Connection,
) -> bool {
    let mut hosts = registry.hosts.lock().await;
    if let Some(host) = hosts.get_mut(&id)
        && !cancel.is_cancelled()
    {
        host.connection = connection;
        return true;
    }
    false
}

async fn supervise(registry: &RemoteHosts, config: &HostConfig, cancel: &CancellationToken) {
    let id = config.executor_id;
    let mut failures = 0;
    loop {
        let opened = tokio::time::timeout(Duration::from_secs(10), open(config))
            .await
            .unwrap_or_else(|_| {
                Err(OpenError::Retry(
                    "SSH or remote executor readiness timed out".into(),
                ))
            });
        let reason = match opened {
            Ok(mut tunnel) => {
                let started = tokio::time::Instant::now();
                let lost = CancellationToken::new();
                let connection = ReadyConnection {
                    attempt: Uuid::new_v4(),
                    client: tunnel.client.clone(),
                    boot_id: tunnel.identity.boot_id,
                    cancel: cancel.clone(),
                    lost: lost.clone(),
                };
                if !publish(registry, id, cancel, Connection::Ready(connection)).await {
                    return;
                }
                let reason = tokio::select! {
                    _ = tunnel.child.wait() => "SSH connection exited",
                    _ = lost.cancelled() => "Remote executor unavailable or restarted",
                    _ = monitor(&tunnel.client, &tunnel.identity) => "Remote executor health check failed",
                };
                if started.elapsed() >= Duration::from_secs(30) {
                    failures = 0;
                }
                reason.to_owned()
            }
            Err(OpenError::Retry(reason)) => reason,
            Err(OpenError::Blocked(reason)) => {
                publish(registry, id, cancel, Connection::Failed(reason)).await;
                return;
            }
        };
        let Some(delay) = RETRY_DELAYS.get(failures) else {
            publish(registry, id, cancel, Connection::Failed(reason)).await;
            return;
        };
        if !publish(
            registry,
            id,
            cancel,
            Connection::Reconnecting(cancel.clone(), reason),
        )
        .await
        {
            return;
        }
        let jitter = u64::from(Uuid::new_v4().as_bytes()[0]);
        tokio::time::sleep(Duration::from_secs(*delay) + Duration::from_millis(jitter)).await;
        failures += 1;
    }
}

async fn monitor(client: &reqwest::Client, expected: &Identity) {
    loop {
        tokio::time::sleep(Duration::from_secs(5)).await;
        let identity = async {
            client
                .get("http://localhost/v1/identity")
                .send()
                .await?
                .error_for_status()?
                .json::<Identity>()
                .await
        }
        .await;
        if !identity.is_ok_and(|identity| {
            identity.boot_id == expected.boot_id
                && identity.executor_id == expected.executor_id
                && identity.protocol == expected.protocol
        }) {
            return;
        }
    }
}

async fn open(config: &HostConfig) -> Result<Tunnel, OpenError> {
    let directory = tempfile::Builder::new()
        .prefix("autonomics-ssh-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .map_err(|e| e.to_string())?;
    let local = directory.path().join("executor.sock");
    let forward = format!("{}:{}", local.display(), config.socket.display());
    let mut child = Command::new("ssh")
        .args([
            "-NT",
            "-S",
            "none",
            "-o",
            "ForkAfterAuthentication=no",
            "-o",
            "BatchMode=yes",
            "-o",
            "StrictHostKeyChecking=yes",
            "-o",
            "ForwardAgent=no",
            "-o",
            "ForwardX11=no",
            "-o",
            "ExitOnForwardFailure=yes",
            "-o",
            "ServerAliveInterval=15",
            "-o",
            "ServerAliveCountMax=2",
            "-L",
            &forward,
            "--",
            &config.ssh_alias,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("Cannot start OpenSSH: {e}"))?;
    let client = reqwest::Client::builder()
        .unix_socket(local)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(3))
        .build()
        .map_err(|e| e.to_string())?;
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            return Err(OpenError::Retry(format!(
                "OpenSSH exited before readiness ({status})"
            )));
        }
        if let Ok(response) = client.get("http://localhost/v1/identity").send().await {
            if response.status() == StatusCode::NOT_FOUND {
                return Err(OpenError::Blocked(
                    "Endpoint does not support the executor protocol".into(),
                ));
            }
            let identity: Identity = response
                .error_for_status()
                .map_err(|e| e.to_string())?
                .json()
                .await
                .map_err(|_| OpenError::Blocked("Invalid remote executor identity".into()))?;
            if identity.executor_id != config.executor_id || identity.protocol != PROTOCOL {
                return Err(OpenError::Blocked(
                    "Remote executor identity or protocol does not match registration".into(),
                ));
            }
            return Ok(Tunnel {
                child,
                client,
                identity,
                _directory: directory,
            });
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

async fn workspaces(
    State(state): State<GatewayState>,
    RoutePath(id): RoutePath<Uuid>,
) -> ApiResult<Vec<Workspace>> {
    let Json(value) = request(
        &state.remote_hosts,
        id,
        reqwest::Method::GET,
        "/workspaces",
        None,
        None,
    )
    .await?;
    serde_json::from_value(value)
        .map(Json)
        .map_err(|_| error(StatusCode::BAD_GATEWAY, "Invalid workspace response"))
}

async fn submit_job(
    State(state): State<GatewayState>,
    RoutePath((id, job)): RoutePath<(Uuid, Uuid)>,
    Json(input): Json<JobRequest>,
) -> ApiResult<serde_json::Value> {
    {
        let hosts = state.remote_hosts.hosts.lock().await;
        let host = hosts.get(&id).ok_or_else(missing)?;
        if !matches!(host.connection, Connection::Ready(_)) {
            return Err(error(
                StatusCode::SERVICE_UNAVAILABLE,
                "Remote host is offline",
            ));
        }
        if !state
            .remote_hosts
            .record_submission(id, job, &input, None)
            .map_err(|err| {
                tracing::warn!(%err, "Cannot record remote job");
                error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Cannot record remote job",
                )
            })?
        {
            return Err(error(StatusCode::CONFLICT, "Task ID already in use"));
        }
    }
    request(
        &state.remote_hosts,
        id,
        reqwest::Method::PUT,
        &format!("/jobs/{job}"),
        None,
        Some(serde_json::json!(input)),
    )
    .await
}

async fn job_status(
    State(state): State<GatewayState>,
    RoutePath((id, job)): RoutePath<(Uuid, Uuid)>,
) -> ApiResult<serde_json::Value> {
    request(
        &state.remote_hosts,
        id,
        reqwest::Method::GET,
        &format!("/jobs/{job}"),
        None,
        None,
    )
    .await
}

async fn job_logs(
    State(state): State<GatewayState>,
    RoutePath((id, job)): RoutePath<(Uuid, Uuid)>,
    RawQuery(query): RawQuery,
) -> ApiResult<serde_json::Value> {
    request(
        &state.remote_hosts,
        id,
        reqwest::Method::GET,
        &format!("/jobs/{job}/logs"),
        query.as_deref(),
        None,
    )
    .await
}

async fn cancel_job(
    State(state): State<GatewayState>,
    RoutePath((id, job)): RoutePath<(Uuid, Uuid)>,
) -> ApiResult<serde_json::Value> {
    request(
        &state.remote_hosts,
        id,
        reqwest::Method::POST,
        &format!("/jobs/{job}/cancel"),
        None,
        None,
    )
    .await
}

async fn request(
    registry: &RemoteHosts,
    id: Uuid,
    method: reqwest::Method,
    path: &str,
    query: Option<&str>,
    input: Option<serde_json::Value>,
) -> ApiResult<serde_json::Value> {
    request_scoped(registry, id, method, path, query, input, None).await
}

struct RequestScope<'a> {
    attempt: Uuid,
    revoked: &'a CancellationToken,
    turn: Option<&'a CancellationToken>,
}

async fn request_scoped(
    registry: &RemoteHosts,
    id: Uuid,
    method: reqwest::Method,
    path: &str,
    query: Option<&str>,
    input: Option<serde_json::Value>,
    scope: Option<RequestScope<'_>>,
) -> ApiResult<serde_json::Value> {
    let (client, boot_id, attempt, connection_cancel, lost) = {
        let hosts = registry.hosts.lock().await;
        let host = hosts.get(&id).ok_or_else(missing)?;
        let Connection::Ready(tunnel) = &host.connection else {
            return Err(error(
                StatusCode::SERVICE_UNAVAILABLE,
                "Remote host is offline",
            ));
        };
        if scope
            .as_ref()
            .is_some_and(|scope| scope.attempt != tunnel.attempt)
        {
            return Err(error(StatusCode::CONFLICT, "Remote connection changed"));
        }
        (
            tunnel.client.clone(),
            tunnel.boot_id,
            tunnel.attempt,
            tunnel.cancel.clone(),
            tunnel.lost.clone(),
        )
    };
    let mut url =
        reqwest::Url::parse(&format!("http://localhost/v1{path}")).expect("fixed executor URL");
    url.set_query(query);
    let mut builder = client
        .request(method, url)
        .header(EXPECTED_BOOT, boot_id.to_string())
        .header(EXPECTED_EXECUTOR, id.to_string());
    if let Some(input) = input {
        builder = builder.json(&input);
    }
    let send = async {
        let response = builder.send().await?;
        let status = response.status();
        let body = if status.is_success() {
            response.json::<serde_json::Value>().await?
        } else {
            let bytes = response.bytes().await?;
            serde_json::from_slice(&bytes).unwrap_or_else(
                |_| serde_json::json!({"error": "Remote executor rejected the request"}),
            )
        };
        Ok::<_, reqwest::Error>((status, body))
    };
    let result = if let Some(scope) = scope {
        tokio::select! {
            biased;
            _ = connection_cancel.cancelled() => return Err(error(StatusCode::CONFLICT, "Remote connection ended")),
            _ = lost.cancelled() => return Err(error(StatusCode::CONFLICT, "Remote connection lost")),
            _ = scope.revoked.cancelled() => return Err(error(StatusCode::FORBIDDEN, "Remote workspace grant was revoked")),
            _ = async {
                if let Some(turn) = scope.turn {
                    turn.cancelled().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => return Err(error(StatusCode::CONFLICT, "Agent turn ended")),
            result = send => result,
        }
    } else {
        send.await
    };
    let hosts = registry.hosts.lock().await;
    let host = hosts.get(&id).ok_or_else(missing)?;
    let Connection::Ready(tunnel) = &host.connection else {
        return Err(error(StatusCode::CONFLICT, "Remote connection changed"));
    };
    if tunnel.attempt != attempt {
        return Err(error(StatusCode::CONFLICT, "Remote connection changed"));
    }
    match result {
        Ok((status, body)) if status.is_success() => Ok(Json(body)),
        Ok((status, body)) => Err((status, Json(body))),
        Err(_) => {
            tunnel.lost.cancel();
            Err(error(
                StatusCode::BAD_GATEWAY,
                "Remote executor unavailable or restarted",
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn legacy_gateway_registrations_are_retired() {
        let state = tempfile::tempdir().unwrap();
        std::fs::write(
            state.path().join("remote-hosts.json"),
            serde_json::to_vec(&serde_json::json!([{
                "runtime_id": Uuid::new_v4(),
                "label": "Old gateway",
                "ssh_alias": "old-host",
                "socket": "/home/research/.autonomics/remote/gateway.sock"
            }]))
            .unwrap(),
        )
        .unwrap();
        let registry = RemoteHosts::load(state.path()).unwrap();
        assert!(registry.hosts.lock().await.is_empty());
        assert!(state.path().join("remote-hosts.json").is_file());
    }
}
