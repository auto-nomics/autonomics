use std::collections::HashMap;
use std::future::IntoFuture;
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path as RoutePath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use tokio::net::{UnixListener, unix::SocketAddr};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::acp_workspaces::{WorkspaceView, list_workspaces};
use super::state::GatewayState;

const PROTOCOL: u32 = 1;
const EXPECTED_BOOT: &str = "x-autonomics-boot";

#[derive(Clone, Deserialize, Serialize)]
struct Identity {
    runtime_id: Uuid,
    boot_id: Uuid,
    protocol: u32,
}

#[derive(Clone, Deserialize, Serialize)]
struct HostConfig {
    runtime_id: Uuid,
    label: String,
    ssh_alias: String,
    socket: PathBuf,
}

#[derive(Clone)]
pub(crate) struct RemoteHosts {
    file: PathBuf,
    hosts: Arc<Mutex<HashMap<Uuid, Host>>>,
}

struct Host {
    config: HostConfig,
    connection: Connection,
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

impl RemoteHosts {
    pub(crate) fn load(state_dir: &Path) -> io::Result<Self> {
        let file = state_dir.join("remote-hosts.json");
        let configs: Vec<HostConfig> = match std::fs::read(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error),
        };
        let hosts = configs
            .into_iter()
            .map(|config| {
                (
                    config.runtime_id,
                    Host {
                        config,
                        connection: Connection::Offline,
                    },
                )
            })
            .collect();
        Ok(Self {
            file,
            hosts: Arc::new(Mutex::new(hosts)),
        })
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
        .route("/hosts", get(list).post(register))
        .route("/hosts/{id}", axum::routing::delete(remove))
        .route("/hosts/{id}/connect", post(connect))
        .route("/hosts/{id}/disconnect", post(disconnect))
        .route("/hosts/{id}/acp/workspaces", get(workspaces))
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
    if hosts.contains_key(&config.runtime_id) {
        return Err(error(StatusCode::CONFLICT, "Runtime is already registered"));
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
    };
    let view = host.view();
    hosts.insert(host.config.runtime_id, host);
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
    let id = config.runtime_id;
    let mut failures = 0;
    loop {
        let opened = tokio::time::timeout(Duration::from_secs(10), open(config))
            .await
            .unwrap_or_else(|_| {
                Err(OpenError::Retry(
                    "SSH or remote gateway readiness timed out".into(),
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
                    _ = lost.cancelled() => "Remote gateway unavailable or restarted",
                    _ = monitor(&tunnel.client, tunnel.identity.boot_id) => "Remote gateway health check failed",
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

async fn monitor(client: &reqwest::Client, boot_id: Uuid) {
    loop {
        tokio::time::sleep(Duration::from_secs(5)).await;
        let identity = async {
            client
                .get("http://localhost/identity")
                .send()
                .await?
                .error_for_status()?
                .json::<Identity>()
                .await
        }
        .await;
        if !identity.is_ok_and(|identity| identity.boot_id == boot_id) {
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
    let local = directory.path().join("gateway.sock");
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
        if let Ok(response) = client.get("http://localhost/identity").send().await {
            let identity: Identity = response
                .error_for_status()
                .map_err(|e| e.to_string())?
                .json()
                .await
                .map_err(|_| OpenError::Blocked("Invalid remote gateway identity".into()))?;
            if identity.runtime_id != config.runtime_id || identity.protocol != PROTOCOL {
                return Err(OpenError::Blocked(
                    "Remote gateway identity or protocol does not match registration".into(),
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
) -> ApiResult<Vec<WorkspaceView>> {
    let (client, boot_id, attempt) = {
        let hosts = state.remote_hosts.hosts.lock().await;
        let host = hosts.get(&id).ok_or_else(missing)?;
        let Connection::Ready(tunnel) = &host.connection else {
            return Err(error(
                StatusCode::SERVICE_UNAVAILABLE,
                "Remote host is offline",
            ));
        };
        (tunnel.client.clone(), tunnel.boot_id, tunnel.attempt)
    };
    let result = async {
        client
            .get("http://localhost/acp/workspaces")
            .header(EXPECTED_BOOT, boot_id.to_string())
            .send()
            .await?
            .error_for_status()?
            .json()
            .await
    }
    .await;
    let hosts = state.remote_hosts.hosts.lock().await;
    let host = hosts.get(&id).ok_or_else(missing)?;
    let Connection::Ready(tunnel) = &host.connection else {
        return Err(error(StatusCode::CONFLICT, "Remote connection changed"));
    };
    if tunnel.attempt != attempt {
        return Err(error(StatusCode::CONFLICT, "Remote connection changed"));
    }
    match result {
        Ok(workspaces) => Ok(Json(workspaces)),
        Err(_) => {
            tunnel.lost.cancel();
            Err(error(
                StatusCode::BAD_GATEWAY,
                "Remote gateway unavailable or restarted",
            ))
        }
    }
}

struct OwnerListener(UnixListener);

impl axum::serve::Listener for OwnerListener {
    type Io = tokio::net::UnixStream;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            let (stream, addr) = axum::serve::Listener::accept(&mut self.0).await;
            if stream
                .peer_cred()
                .is_ok_and(|peer| peer.uid() == effective_uid())
            {
                return (stream, addr);
            }
        }
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.0.local_addr()
    }
}

fn effective_uid() -> u32 {
    // SAFETY: geteuid takes no pointers and has no preconditions.
    unsafe { libc::geteuid() }
}

pub(crate) fn export(
    state_dir: &Path,
    state: GatewayState,
) -> io::Result<tokio::task::JoinHandle<()>> {
    let directory = state_dir.join("remote");
    match std::fs::DirBuilder::new().mode(0o700).create(&directory) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let metadata = directory.symlink_metadata()?;
    if !metadata.is_dir() || metadata.uid() != effective_uid() || metadata.mode() & 0o077 != 0 {
        return Err(io::Error::other(
            "remote export directory must be private and owned by the gateway user",
        ));
    }
    let id_file = directory.join("runtime-id");
    let runtime_id = match std::fs::read_to_string(&id_file) {
        Ok(value) => value.trim().parse().map_err(io::Error::other)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            use std::io::Write;
            let id = Uuid::new_v4();
            let mut file = tempfile::NamedTempFile::new_in(&directory)?;
            writeln!(file, "{id}")?;
            file.as_file().sync_all()?;
            file.persist_noclobber(&id_file)?;
            id
        }
        Err(e) => return Err(e),
    };

    let path = directory.join("gateway.sock");
    match path.symlink_metadata() {
        Ok(metadata) => {
            use std::os::unix::fs::FileTypeExt;
            if !metadata.file_type().is_socket() {
                return Err(io::Error::other("remote export path is not a socket"));
            }
            std::fs::remove_file(&path)?;
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let listener = OwnerListener(UnixListener::bind(&path)?);
    let identity = Identity {
        runtime_id,
        boot_id: Uuid::new_v4(),
        protocol: PROTOCOL,
    };
    let boot = identity.boot_id.to_string();
    let shutdown = state.shutdown.clone();
    let app = Router::new()
        .route("/acp/workspaces", get(list_workspaces))
        .route_layer(middleware::from_fn(
            move |headers: HeaderMap, request: axum::extract::Request, next: Next| {
                let matches = headers
                    .get(EXPECTED_BOOT)
                    .is_some_and(|value| value == boot.as_str());
                async move {
                    if matches {
                        next.run(request).await
                    } else {
                        StatusCode::CONFLICT.into_response()
                    }
                }
            },
        ))
        .route("/identity", get(move || async move { Json(identity) }))
        .with_state(state);
    tracing::info!(%runtime_id, socket = %path.display(), "remote gateway export active");
    Ok(tokio::spawn(async move {
        tokio::select! {
            result = axum::serve(listener, app).into_future() => {
                if let Err(error) = result {
                    tracing::warn!(%error, "remote gateway export stopped");
                }
            }
            _ = shutdown.cancelled() => {}
        }
        let _ = std::fs::remove_file(path);
    }))
}
