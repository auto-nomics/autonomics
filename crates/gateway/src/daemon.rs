//! The daemon entry point — `autonomics serve`.
//!
//! Startup order (each step before the next):
//!
//! 1. resolve config + bind address + token policy;
//! 2. open the model storage (app DB — single writer via the instance
//!    lock taken inside `RuntimeHost::open`) and spawn the model actor;
//! 3. open the RuntimeHost and install the default model slot;
//! 4. build the EventHub + session cache + shared gateway state;
//! 5. bind the HTTP server, and only then write the token/pid files
//!    (a frontend probing `/gateway/status` never sees a half-started
//!    daemon);
//! 6. run the driver loop until shutdown; then graceful-stop the server
//!    and all agents.

use std::sync::Arc;

use arc_swap::ArcSwapOption;
use runtime::model_bootstrap::{ConfigModelStorage, ModelStorage, ModelStorageError};
use runtime::{RuntimeConfig, RuntimeHost};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::driver::{self, ContextCache};
use crate::hub::EventHub;
use crate::hub::spawn_model_event_bridge;
use crate::server::{GatewayState, router_with_bib};

pub const GATEWAY_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Where `manager::read_token` looks for the daemon's bearer token.
pub const TOKEN_FILE: &str = "gateway.token";
/// Where the daemon's pid is recorded for diagnostics.
pub const PID_FILE: &str = "gateway.pid";
/// Bound HTTP address for local desktop clients.
const ADDRESS_FILE: &str = "gateway.addr";

/// Errors from running the daemon.
#[derive(Debug, thiserror::Error)]
pub enum DaemonError {
    #[error(
        "another instance holds the single-writer lock: {path} — is a gateway already running? (`autonomics serve stop` to stop it)"
    )]
    InstanceLockHeld { path: std::path::PathBuf },
    #[error("failed to open runtime host: {0}")]
    HostOpen(#[from] runtime::Error),
    #[error("model store error: {0}")]
    ModelStore(#[from] ModelStorageError),
    #[error("configuration store: {0}")]
    Config(#[from] autonomics_config::ConfigError),
    #[error("failed to bind HTTP server on {addr}: {source}")]
    Bind {
        addr: String,
        source: std::io::Error,
    },
    #[error("{0}")]
    Message(String),
}

/// Options for [`run_daemon`].
pub struct DaemonOptions {
    pub config: RuntimeConfig,
    /// Bind address (default `127.0.0.1:8765`, `AUTONOMICS_HTTP_API_ADDR`).
    pub addr: String,
    /// Explicit bearer token (from `AUTONOMICS_HTTP_API_TOKEN`); when
    /// absent a fresh token is generated per start and written to
    /// `<state_dir>/gateway.token`.
    pub env_token: Option<String>,
    /// Detach stdin/stdout/stderr once the server is bound. Startup
    /// diagnostics remain visible to the spawning frontend, while later
    /// daemon output cannot corrupt a terminal owned by a TUI.
    pub detach_stdio_on_ready: bool,
}

/// Resolve the bind address and token policy from the environment
/// (shared by the daemon and the manager so they always agree).
pub fn env_addr() -> String {
    // `AUTONOMICS_HTTP_API_ADDR`, else the stored `runtime.gateway.bind_addr`,
    // else the default — the same resolution the daemon binds with.
    RuntimeConfig::default().gateway.bind_addr
}

pub fn env_token() -> Option<String> {
    std::env::var("AUTONOMICS_HTTP_API_TOKEN")
        .ok()
        .filter(|value| !value.trim().is_empty())
}

pub fn token_path(config: &RuntimeConfig) -> std::path::PathBuf {
    config.state_dir.join(TOKEN_FILE)
}

/// Run the daemon until the shutdown token fires (SIGTERM — the
/// `autonomics serve stop` path — or, for foreground mode, the caller
/// cancels it).
pub async fn run_daemon(
    opts: DaemonOptions,
    shutdown: CancellationToken,
) -> Result<(), DaemonError> {
    // SIGTERM is the operator's stop channel: cancel the same token the
    // removed HTTP shutdown endpoint used to fire, so the graceful path
    // below (server drain, agent grace, pid-file removal) runs
    // unchanged. Installed before anything slow, so a stop request
    // during startup is never missed; a daemon too wedged to service
    // the signal still dies via SIGTERM's default disposition.
    let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .map_err(|e| DaemonError::Message(format!("install SIGTERM handler: {e}")))?;
    let shutdown_on_signal = shutdown.clone();
    tokio::spawn(async move {
        if sigterm.recv().await.is_some() {
            tracing::info!("SIGTERM received; shutting down");
            shutdown_on_signal.cancel();
        }
    });

    let DaemonOptions {
        mut config,
        addr,
        env_token,
        detach_stdio_on_ready,
    } = opts;

    // ── Model worker + default model ─────────────────────────────────
    // The worker lives in the runtime crate; this is only the wiring:
    // storage in, model events bridged onto the hub.
    let models_storage = Arc::new(ConfigModelStorage::open(&config.app_db_path)?);
    // Every manuscript compile (API and agent tool alike) uses the
    // resolved `runtime.tectonic` section from here on.
    runtime::manuscript_tools::install_engine_config(&config);
    runtime::config::install_oauth_settings(&config.oauth);
    if let Ok(Some(json)) = models_storage
        .get_setting(runtime::model_actor::EMBEDDING_CONFIG_KEY)
        .await
    {
        match serde_json::from_str::<text_embedding::EmbeddingConfig>(&json) {
            Ok(embedding) => config.embedding = embedding,
            Err(error) => {
                tracing::warn!(%error, "invalid persisted embedding config; using startup default")
            }
        }
    }
    let hub = EventHub::new();

    // ── RuntimeHost (takes the instance lock) ────────────────────────
    let mut host = match RuntimeHost::open(&config).await {
        Ok(host) => host,
        Err(runtime::Error::InstanceLockHeld { path }) => {
            return Err(DaemonError::InstanceLockHeld { path });
        }
        Err(e) => return Err(e.into()),
    };

    let (model_events, model_event_rx) = mpsc::unbounded_channel();
    let models = runtime::model_actor::start(models_storage, model_events);
    spawn_model_event_bridge(model_event_rx, hub.clone());
    let model_slot = models.model_slot();
    host.set_model(model_slot.clone());
    // Virtual-actor activation resolves per-agent `preferred_model`
    // specs (a model or a strategy group) through the model actor.
    host.set_model_resolver(models.clone());
    // Agents without their own selection share the default's router slot,
    // so making a strategy group the default reaches all of them.
    host.set_default_router(models.router_slot());
    // Install the startup default model before any agent activates —
    // preference-less identities inherit this slot.
    models.activate_default().await;

    // Startup proactive ChatGPT token refresh (8-day/24h rule).
    let _ = models.ensure_fresh();

    // ── Gateway state + server ───────────────────────────────────────
    let contexts = ContextCache::new();
    // The bound address is only known after `start()` — bind resolves
    // after the router is built — so handlers read it through this cell,
    // installed once the server owns its socket (before the token file
    // is published, so no authenticated client can observe it empty).
    let gateway_token = match env_token.as_deref() {
        Some(token) => token.to_string(),
        None => generate_token(),
    };
    let addr_slot: Arc<ArcSwapOption<String>> = Arc::new(ArcSwapOption::default());
    let acp_storage = acp::AcpStorage::open(&config.acp_db_path)
        .await
        .map_err(|error| DaemonError::Message(format!("open ACP storage: {error}")))?;
    let acp_manager = acp::AcpManager::with_state_dir(
        acp_storage,
        config.data_dir.clone(),
        config.data_dir.join("acp-state"),
        Some(acp::McpEndpointConfig {
            addr: addr_slot.clone(),
            bearer_token: gateway_token.clone(),
        }),
    )
    .await
    .map_err(|error| DaemonError::Message(format!("init ACP manager: {error}")))?;
    acp_manager
        .workspaces()
        .set_datalake(host.infra().datalake.clone());
    let config_store = Arc::new(autonomics_config::ConfigStore::open(&config.app_db_path)?);
    let initial_mcp_config = config_store
        .section_typed::<autonomics_config::RuntimeMcpConfig>()
        .unwrap_or_default();
    let mcp_server = crate::server::mcp::McpServer::from_infra(
        &host.infra(),
        initial_mcp_config,
        GATEWAY_VERSION,
    );
    acp_manager
        .relay()
        .register_builtin(
            acp::mcp::relay::BUILTIN_RESEARCH,
            Arc::new(crate::server::mcp_relay::BuiltinResearchMcp {
                mcp: mcp_server.clone(),
                acp: acp_manager.clone(),
            }),
        )
        .await;
    host.set_acp(acp_manager.clone());
    crate::hub::spawn_acp_event_bridge(hub.clone(), acp_manager.clone());
    // Poll external harness account quotas until the daemon stops.
    acp_manager.start_usage_monitor(shutdown.clone());
    let state = GatewayState {
        hub: hub.clone(),
        contexts: contexts.clone(),
        control: host.control(),
        infra: host.infra(),
        acp: acp_manager.clone(),
        mcp: mcp_server,
        models: models.clone(),
        config: config_store,
        model_slot: model_slot.clone(),
        addr: addr_slot.clone(),
        started: std::time::Instant::now(),
        shutdown: shutdown.clone(),
        version: GATEWAY_VERSION,
    };
    let bib_shared = state.infra.bib.as_ref().clone();
    // Clone for the extraction sweep before the move into the router.
    let sweep_shared = bib_shared.clone();
    let wiki_shared = state.infra.wiki.clone();
    start_wiki_task_workers(&state);
    crate::hub::attach_acp_to_wiki(wiki_shared.clone(), acp_manager.clone()).await;
    crate::hub::spawn_wiki_event_bridge(state.hub.clone(), (*wiki_shared).clone());
    let router = router_with_bib(
        state,
        gateway_token.clone(),
        bib_shared,
        wiki_shared,
        env_token.clone(),
    );

    let server = api_server::server::start(router, &addr)
        .await
        .map_err(|source| DaemonError::Bind {
            addr: addr.clone(),
            source,
        })?;

    if detach_stdio_on_ready {
        detach_stdio().map_err(|source| DaemonError::Message(format!("detach stdio: {source}")))?;
    }

    // Server is up — publish the bound address to the handlers, then the
    // token + pid files. Permissions are owner-only: the token is a
    // filesystem permission gate for local processes.
    let bound_address = server.addr().to_string();
    addr_slot.store(Some(Arc::new(bound_address.clone())));
    if env_token.is_none() {
        let token_path = token_path(&config);
        write_private_file(&token_path, &gateway_token);
    }
    write_private_file(
        &config.state_dir.join(PID_FILE),
        &std::process::id().to_string(),
    );

    write_private_file(&config.state_dir.join(ADDRESS_FILE), &bound_address);

    tracing::info!(
        addr = %server.addr(),
        "gateway daemon listening (agents keep running after frontends disconnect)"
    );

    // Resume unfinished full-text extractions (rows left pending/running
    // by a previous session), previously kicked off by the TUI's HTTP
    // server startup. Fire-and-forget: the semaphore inside
    // BibShared caps the concurrency.
    agentik_core::supervise::spawn_safe(
        &tokio::runtime::Handle::current(),
        "bib-extraction-sweep",
        async move {
            bib_base::sweep_pending(&sweep_shared).await;
        },
    );

    // ── Driver loop (sole consumer of the host) ──────────────────────
    let mut host = driver::run(host, hub, contexts, shutdown.clone()).await;

    // ── Graceful shutdown ────────────────────────────────────────────
    if let Err(error) = server.shutdown().await {
        tracing::warn!(error = %error, "failed to shut down HTTP server");
    }
    acp_manager.shutdown_all().await;
    if tokio::time::timeout(
        std::time::Duration::from_secs(30),
        host.shutdown_all_agents_and_wait(),
    )
    .await
    .is_err()
    {
        tracing::warn!("agents did not shut down within grace; dropping host");
    }
    let _ = std::fs::remove_file(config.state_dir.join(ADDRESS_FILE));
    let _ = std::fs::remove_file(config.state_dir.join(PID_FILE));
    tracing::info!("gateway daemon stopped");
    Ok(())
}

fn generate_token() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

#[cfg(unix)]
fn detach_stdio() -> std::io::Result<()> {
    use std::os::fd::AsRawFd;

    let null = std::fs::File::open("/dev/null")?;
    let null_fd = null.as_raw_fd();
    for target in [libc::STDIN_FILENO, libc::STDOUT_FILENO, libc::STDERR_FILENO] {
        // SAFETY: duplicating an open file descriptor over the process's
        // standard descriptors; no borrowed Rust resources are invalidated.
        if unsafe { libc::dup2(null_fd, target) } == -1 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(not(unix))]
fn detach_stdio() -> std::io::Result<()> {
    Ok(())
}

/// Write a file with owner-only permissions (best-effort on non-unix).
fn write_private_file(path: &std::path::Path, contents: &str) {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;

    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let result = std::fs::OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(0o600)
        .open(path)
        .and_then(|mut file| file.write_all(contents.as_bytes()));
    if let Err(error) = result {
        tracing::warn!(path = %path.display(), error = %error, "failed to write gateway file");
    }
}

fn start_wiki_task_workers(state: &GatewayState) {
    let Some(board) = state.infra.wiki.task_board().cloned() else {
        return;
    };
    for name in wiki::task_board::WORKER_NAMES {
        let board = board.clone();
        let control = state.control.clone();
        let model = state.model_slot.clone();
        let shutdown = state.shutdown.clone();
        tokio::spawn(async move {
            let root = agentik_types::AgentPath::root();
            let path = format!("/root/{name}");
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(5));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    _ = shutdown.cancelled() => break,
                    _ = interval.tick() => {}
                }
                if model.load().is_none() || !board.has_pending(&path).await.unwrap_or(false) {
                    continue;
                }
                let Some(agent) = control.get_agent_info(&path).await else {
                    if let Err(error) = control
                        .spawn_with_config(name, &root, agentik_core::AgentConfig::default(), None)
                        .await
                    {
                        tracing::warn!(%path, %error, "could not start Wiki task worker");
                    }
                    continue;
                };
                if agent.status.is_active()
                    || agent.status == agentik_types::AgentLifecycleStatus::Waiting
                {
                    continue;
                }
                let delivery = control.deliver_message_tracked(&path,
                    "Call wiki_task_claim to pull one task. If none is available, stop. For a claimed task, read the referenced Wiki entry, use the quoted passage and its recorded revision, and perform the requested work. Finish by calling wiki_task_complete with the task ID, claim token and a grounded, concise result. If the task carries cell_id and step_id, use the matching cell from wiki_get and the step title; plan_steps also lists the plan at claim time. If the entry changed or you could only complete part of the task, report that explicitly.");
                tokio::select! {
                    _ = shutdown.cancelled() => break,
                    response = delivery => {
                        if !matches!(response, Some(Ok(()))) {
                            tracing::warn!(%path, ?response, "Wiki task worker wakeup failed");
                        }
                    }
                }
            }
        });
    }
}
