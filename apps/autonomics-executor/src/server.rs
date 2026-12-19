use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::extract::{Path as RoutePath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use remote_execution_protocol::{
    EXPECTED_BOOT, EXPECTED_EXECUTOR, Identity, JobRequest, PROTOCOL, Workspace,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::net::{UnixListener, UnixStream, unix::SocketAddr};
use tokio::process::Command;
use tokio::sync::{Mutex, watch};
use uuid::Uuid;

#[derive(Deserialize)]
struct Config {
    state_dir: PathBuf,
    workspaces: Vec<Workspace>,
}

#[derive(Clone, Deserialize, Serialize)]
struct Job {
    id: Uuid,
    request: JobRequest,
    status: String,
    exit_code: Option<i32>,
}

struct Executor {
    directory: PathBuf,
    workspaces: Vec<Workspace>,
    executor_id: Uuid,
    boot_id: Uuid,
    stopping: AtomicBool,
    active: Mutex<HashMap<Uuid, watch::Sender<bool>>>,
}

type Error = (StatusCode, Json<Value>);
type Reply = Result<Json<Value>, Error>;

fn error(status: StatusCode, message: &str) -> Error {
    (status, Json(json!({"error":message})))
}

fn storage_error(e: io::Error) -> Error {
    eprintln!("Executor storage error: {e}");
    error(StatusCode::INTERNAL_SERVER_ERROR, "Executor storage error")
}

fn persist(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let parent = path.parent().expect("state file parent");
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(&mut temp, value)?;
    temp.flush()?;
    temp.as_file().sync_all()?;
    temp.persist(path)?;
    File::open(parent)?.sync_all()
}

impl Executor {
    fn job_path(&self, id: Uuid) -> PathBuf {
        self.directory.join("jobs").join(id.to_string())
    }

    fn read(&self, id: Uuid) -> Result<Job, Error> {
        let bytes = fs::read(self.job_path(id).join("job.json")).map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                error(StatusCode::NOT_FOUND, "Task not found")
            } else {
                storage_error(e)
            }
        })?;
        serde_json::from_slice(&bytes).map_err(|e| storage_error(e.into()))
    }
}

async fn submit(
    State(state): State<Arc<Executor>>,
    RoutePath(id): RoutePath<Uuid>,
    Json(request): Json<JobRequest>,
) -> Reply {
    let mut active = state.active.lock().await;
    if state.stopping.load(Ordering::Acquire) {
        return Err(error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Executor is stopping",
        ));
    }
    match state.read(id) {
        Ok(job) if job.request == request => return Ok(Json(json!(job))),
        Ok(_) => return Err(error(StatusCode::CONFLICT, "Task ID already in use")),
        Err((StatusCode::NOT_FOUND, _)) => {}
        Err(e) => return Err(e),
    }
    let workspace = state
        .workspaces
        .iter()
        .find(|w| w.id == request.workspace_id)
        .ok_or_else(|| error(StatusCode::NOT_FOUND, "Workspace not found"))?;
    if request
        .argv
        .first()
        .is_none_or(|program| program.is_empty())
        || request.argv.iter().any(|arg| arg.contains('\0'))
    {
        return Err(error(StatusCode::BAD_REQUEST, "Provide a valid argv"));
    }
    if active.len() >= 4 {
        return Err(error(StatusCode::TOO_MANY_REQUESTS, "Executor is busy"));
    }
    let cwd = workspace.root_path.clone();
    let path = state.job_path(id);
    fs::create_dir_all(&path).map_err(storage_error)?;
    File::open(path.parent().expect("jobs directory"))
        .and_then(|dir| dir.sync_all())
        .map_err(storage_error)?;
    let job = Job {
        id,
        request,
        status: "starting".into(),
        exit_code: None,
    };
    persist(&path.join("job.json"), &job).map_err(storage_error)?;
    let (cancel, receiver) = watch::channel(false);
    active.insert(id, cancel);
    drop(active);
    tokio::spawn(supervise(state, job.clone(), cwd, receiver));
    Ok(Json(json!(job)))
}

async fn supervise(
    state: Arc<Executor>,
    mut job: Job,
    cwd: PathBuf,
    mut cancel: watch::Receiver<bool>,
) {
    let path = state.job_path(job.id);
    let result = async {
        let stdout = File::create(path.join("stdout"))?;
        let stderr = File::create(path.join("stderr"))?;
        if *cancel.borrow() {
            job.status = "cancelled".into();
            return Ok::<(), io::Error>(());
        }
        let mut child = Command::new(&job.request.argv[0])
            .args(&job.request.argv[1..])
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(stdout)
            .stderr(stderr)
            .process_group(0)
            .kill_on_drop(true)
            .spawn()?;
        let group = child.id().expect("new child PID") as i32;
        job.status = "running".into();
        if let Err(e) = persist(&path.join("job.json"), &job) {
            // SAFETY: the group belongs to our unreaped child.
            unsafe { libc::kill(-group, libc::SIGKILL) };
            let _ = child.wait().await;
            return Err(e);
        }
        let exit = tokio::select! {
            biased;
            _ = cancel.changed() => {
                // SAFETY: the child has not been reaped by this supervisor.
                unsafe { libc::kill(-group, libc::SIGKILL) };
                job.status = "cancelled".into();
                child.wait().await?
            }
            result = child.wait() => {
                let exit = result?;
                job.status = if exit.success() { "succeeded" } else { "failed" }.into();
                exit
            }
        };
        job.exit_code = exit.code();
        Ok(())
    }
    .await;
    if let Err(e) = result {
        eprintln!("Task {} failed: {e}", job.id);
        job.status = "failed".into();
    }
    if let Err(e) = persist(&path.join("job.json"), &job) {
        eprintln!("Cannot record task {} outcome: {e}", job.id);
    }
    state.active.lock().await.remove(&job.id);
}

async fn status(State(state): State<Arc<Executor>>, RoutePath(id): RoutePath<Uuid>) -> Reply {
    Ok(Json(json!(state.read(id)?)))
}

async fn cancel(State(state): State<Arc<Executor>>, RoutePath(id): RoutePath<Uuid>) -> Reply {
    let active = state.active.lock().await;
    let job = state.read(id)?;
    if let Some(signal) = active.get(&id) {
        signal.send_replace(true);
    }
    Ok(Json(json!(job)))
}

#[derive(Deserialize)]
struct LogQuery {
    stream: String,
    #[serde(default)]
    offset: u64,
    limit: Option<usize>,
}

async fn logs(
    State(state): State<Arc<Executor>>,
    RoutePath(id): RoutePath<Uuid>,
    Query(query): Query<LogQuery>,
) -> Reply {
    if !matches!(query.stream.as_str(), "stdout" | "stderr") {
        return Err(error(StatusCode::BAD_REQUEST, "Invalid log stream"));
    }
    state.read(id)?;
    let mut bytes = Vec::new();
    match File::open(state.job_path(id).join(query.stream)) {
        Ok(mut file) => {
            file.seek(SeekFrom::Start(query.offset))
                .map_err(storage_error)?;
            file.take(query.limit.unwrap_or(16384).min(65536) as u64)
                .read_to_end(&mut bytes)
                .map_err(storage_error)?;
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(storage_error(e)),
    }
    Ok(Json(
        json!({"next_offset":query.offset.saturating_add(bytes.len() as u64), "bytes":bytes}),
    ))
}

struct OwnerListener(UnixListener);

impl axum::serve::Listener for OwnerListener {
    type Io = UnixStream;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            let (stream, addr) = axum::serve::Listener::accept(&mut self.0).await;
            // SAFETY: geteuid takes no arguments.
            if stream
                .peer_cred()
                .is_ok_and(|peer| peer.uid() == unsafe { libc::geteuid() })
            {
                return (stream, addr);
            }
        }
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.0.local_addr()
    }
}

pub async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [serve, flag, config] = args.as_slice() else {
        return Err("Usage: autonomics-executor serve --config <path>".into());
    };
    if serve != "serve" || flag != "--config" {
        return Err("Usage: autonomics-executor serve --config <path>".into());
    }
    let mut config: Config = toml::from_str(&fs::read_to_string(config)?)?;
    let mut ids = std::collections::HashSet::new();
    for workspace in &mut config.workspaces {
        if workspace.id.is_empty()
            || !ids.insert(workspace.id.clone())
            || !workspace.root_path.is_absolute()
        {
            return Err("Workspace IDs must be unique and roots must be absolute".into());
        }
        workspace.root_path = workspace.root_path.canonicalize()?;
        if !workspace.root_path.is_dir() {
            return Err("Workspace root must be a directory".into());
        }
    }
    let directory = config.state_dir;
    if !directory.is_absolute() {
        return Err("State directory must be absolute".into());
    }
    match fs::DirBuilder::new().mode(0o700).create(&directory) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }
    let meta = directory.symlink_metadata()?;
    // SAFETY: geteuid takes no arguments.
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err("State directory must be private and owned by the executor account".into());
    }
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(directory.join("lock"))?;
    // SAFETY: the descriptor is valid and retained for the lifetime of the listener.
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err("Executor state directory is already locked".into());
    }
    let id_path = directory.join("executor-id");
    let executor_id = match fs::read(&id_path) {
        Ok(content) => serde_json::from_slice(&content)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let id = Uuid::new_v4();
            persist(&id_path, &id)?;
            id
        }
        Err(e) => return Err(e.into()),
    };
    let jobs = directory.join("jobs");
    fs::create_dir_all(&jobs)?;
    for entry in fs::read_dir(jobs)? {
        let path = entry?.path().join("job.json");
        let content = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        };
        let mut job: Job = serde_json::from_slice(&content)?;
        if matches!(job.status.as_str(), "starting" | "running") {
            job.status = "unknown".into();
            persist(&path, &job)?;
        }
    }
    let socket = directory.join("executor.sock");
    match socket.symlink_metadata() {
        Ok(meta) if meta.file_type().is_socket() => fs::remove_file(&socket)?,
        Ok(_) => return Err("Executor socket path is occupied".into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let listener = OwnerListener(UnixListener::bind(&socket)?);
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o600))?;
    let state = Arc::new(Executor {
        directory,
        workspaces: config.workspaces,
        executor_id,
        boot_id: Uuid::new_v4(),
        stopping: AtomicBool::new(false),
        active: Mutex::new(HashMap::new()),
    });
    let boot = state.boot_id.to_string();
    let executor = state.executor_id.to_string();
    let identity = Identity {
        executor_id,
        boot_id: state.boot_id,
        protocol: PROTOCOL,
    };
    let router = Router::new()
        .route(
            "/v1/workspaces",
            get(|State(state): State<Arc<Executor>>| async move { Json(state.workspaces.clone()) }),
        )
        .route("/v1/jobs/{id}", put(submit).get(status))
        .route("/v1/jobs/{id}/logs", get(logs))
        .route("/v1/jobs/{id}/cancel", post(cancel))
        .route_layer(axum::middleware::from_fn(
            move |headers: HeaderMap,
                  request: axum::extract::Request,
                  next: axum::middleware::Next| {
                let matches = headers
                    .get(EXPECTED_BOOT)
                    .is_some_and(|value| value == boot.as_str())
                    && headers
                        .get(EXPECTED_EXECUTOR)
                        .is_some_and(|value| value == executor.as_str());
                async move {
                    if matches {
                        Ok(next.run(request).await)
                    } else {
                        Err(error(StatusCode::CONFLICT, "Executor boot changed"))
                    }
                }
            },
        ))
        .route("/v1/identity", get(move || async move { Json(identity) }))
        .with_state(state.clone());
    println!("{}", json!({"executor_id": executor_id, "socket":socket}));
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let shutdown = state.clone();
    let result = axum::serve(listener, router)
        .with_graceful_shutdown(async move {
            tokio::select! {
                _ = terminate.recv() => {}
                _ = tokio::signal::ctrl_c() => {}
            }
            shutdown.stopping.store(true, Ordering::Release);
            for signal in shutdown.active.lock().await.values() {
                signal.send_replace(true);
            }
        })
        .await;
    // Wait for supervisors to persist their final results.
    while !state.active.lock().await.is_empty() {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    fs::remove_file(socket)?;
    result?;
    Ok(())
}
