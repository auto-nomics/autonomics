//! Process-level shared infrastructure ([`SharedInfra`]): every heavy
//! resource opened once per process and reused by all agents, plus the
//! per-agent spawn path and tool assembly.

use local_fs::LocalStore;
use std::collections::HashMap;
use std::sync::{Arc, Weak};

use agentik_core::Agent;
use agentik_core::TursoAgentStorage;
use agentik_core::agent_config::{AGENT_IDENTITY, AgentConfig};
use agentik_core::memory::{
    Error as MemoryError, MemoryBackend, MemoryConfig, MemoryStore, TursoMemoryStorage,
};
use agentik_core::storage::AgentStorage;
use arc_swap::{ArcSwap, ArcSwapOption};
use browser_use::{BrowserOptions, BrowserSession};
use rcsb::RcsbClient;
use resource_downloader::DownloadManager;
use wiki::service::WikiHandle;

use crate::config::RuntimeConfig;
use crate::error::{Error, Result};

use super::storage_dirs::{
    BROWSER_DOWNLOAD_WORKSPACE_PATH, browser_download_root, ensure_runtime_dirs, literature_root,
    wiki_attachments_root, workspace_root,
};
/// Cache of per-agent [`BrowserSession`]s.
///
/// Each agent owns a strong `Arc<BrowserSession>` through the browser tool
/// registrations it carries; the underlying Chromium process starts lazily on
/// the first `browser_*` tool call. The pool holds only a `Weak` so the strong
/// count going to zero is what actually closes the browser (via the inner
/// `Browser`'s `kill_on_drop`). A re-spawn of the same agent path finds the
/// dangling `Weak` (after the previous run ended), upgrades to `None`, and
/// allocates a fresh deferred session.
#[derive(Default)]
pub(super) struct BrowserPool {
    by_path: HashMap<String, Weak<BrowserSession>>,
}

impl BrowserPool {
    /// Drop any `Weak` entries whose strong Arc has been freed (i.e. the
    /// previous browser agent at that path has exited and its session
    /// dropped). Cheap; only called when we are about to allocate.
    fn prune_dead(&mut self) {
        self.by_path.retain(|_, weak| weak.strong_count() > 0);
    }

    /// Whether the agent at `path` still holds a live session.
    /// Test-only: used by the session-lifecycle test to observe the
    /// Weak-dangling transition after agent shutdown.
    #[cfg(test)]
    pub(super) fn session_alive(&self, path: &str) -> bool {
        self.by_path.get(path).is_some_and(|w| w.strong_count() > 0)
    }
}
/// Process-level shared infrastructure created once and reused by all agents.
///
/// Cloning is cheap — every field is `Arc`-backed.
#[derive(Clone)]
pub struct SharedInfra {
    /// The agent workspace as a plain directory: downloads, manuscripts, and ACP workspaces.
    pub workspace: Arc<LocalStore>,
    /// Files downloaded by browser agents (`state_dir/browser-downloads`).
    pub browser_downloads: Arc<LocalStore>,
    /// The bibliography's stored original files and their derived files.
    pub literature_files: Arc<bib_base::LiteratureFiles>,
    pub storage: Arc<dyn AgentStorage>,
    /// Process-wide RCSB PDB HTTP client shared by every enabled agent.
    pub rcsb: Arc<RcsbClient>,
    /// Process-wide OpenGWAS HTTP client shared by every enabled agent; its
    /// Bearer token and cache directory reload live from `external.resources`.
    pub opengwas: Arc<opengwas::OpengwasClient>,
    /// Central, policy-gated downloader shared by every enabled agent.
    pub resource_downloader: Arc<DownloadManager>,
    /// Bibliography storage + literature gateway, opened **once** per
    /// process and shared by every spawned agent.
    pub bib: Arc<bib_base::BibShared>,
    /// Base persistent-memory backend. Each agent gets a clone with its own
    /// resolved runtime overrides while sharing the store and grounding sink.
    pub memory: Arc<MemoryBackend>,
    /// Wiki 知识库的 worker 控制句柄(附件 blob 落在
    /// `file_storage` 的 `wiki-attachments` 虚拟目录)。无条件启用:
    /// 每个 agent 挂读组工具,REST 端点始终可用。
    pub wiki: Arc<WikiHandle>,
    /// Process-wide cross-machine data lake (`state_dir/datalake.db`).
    pub datalake: Arc<data_lake::DataLake>,
    /// Optional external ACP harness & session manager, installed by the
    /// daemon (or test harness) via [`RuntimeHost::set_acp`]. Stored in an
    /// `ArcSwapOption` so clones of `SharedInfra` observe late installation
    /// immediately without locking.
    pub acp: Arc<ArcSwapOption<acp::AcpManager>>,
    /// The tokio runtime handle (for spawning agent tasks).
    pub runtime_handle: tokio::runtime::Handle,
    /// Optional host control for agent tools. Set by RuntimeHost when
    /// available. When `Some`, spawned agents receive host management tools
    /// (spawn_agent, delegate_to, etc.).
    pub host_control: Option<crate::control::HostControl>,
    /// Router of the daemon-wide default selection, when it is a strategy
    /// group. Agents spawned without their own selection share whatever
    /// slot is current here.
    pub default_router: Arc<ArcSwap<agentik_core::model_router::RouterSlot>>,
    /// Per-agent Chromium session cache. `Weak` entries so the agent's
    /// tool list owns the strong Arc and browser process dies with the
    /// agent — see [`BrowserPool`].
    pub(super) browsers: Arc<tokio::sync::Mutex<BrowserPool>>,
    /// Effective Chromium launch template, derived from the global
    /// `RuntimeConfig` at `open` time. Each agent clones this template into
    /// its deferred browser session (per-agent overrides belong on
    /// `AgentConfig` once we have a use case).
    pub(super) browser_options_template: BrowserOptions,
    /// The resolved configuration's state directory.
    pub state_dir: std::path::PathBuf,
}

impl SharedInfra {
    /// Open all shared resources from a global [`RuntimeConfig`].
    ///
    /// The config's `data_dir`, `state_dir`, `agent_db` are consumed here.
    /// Per-agent settings (identity, prompts, tool flags) are **not** read —
    /// those are passed to [`RuntimeHost::spawn_agent`](super::RuntimeHost::spawn_agent)
    /// instead.
    pub async fn open(config: &RuntimeConfig) -> Result<Self> {
        tracing::info!("SharedInfra::open: starting");

        ensure_runtime_dirs(config)?;

        let workspace = Arc::new(LocalStore::new(workspace_root(config)));
        let browser_downloads = Arc::new(LocalStore::new(browser_download_root(config)));
        let literature_files = Arc::new(
            bib_base::LiteratureFiles::new(literature_root(config))
                .with_workspace(workspace_root(config)),
        );

        let turso_store = open_agent_storage(config).await?;
        let storage: Arc<dyn AgentStorage> = turso_store.clone();
        let rcsb = Arc::new(RcsbClient::new());
        let opengwas = Arc::new(
            opengwas::OpengwasClient::with_dynamic_auth(
                config.opengwas_token.as_deref(),
                config.opengwas_cache_dir.clone(),
            )
            .unwrap_or_else(|error| {
                tracing::warn!(%error, "invalid OpenGWAS token; starting without auth");
                opengwas::OpengwasClient::with_dynamic_auth(None, config.opengwas_cache_dir.clone())
                    .expect("default OpenGWAS client")
            }),
        );
        let memory = open_memory(config).await?;
        let bib = open_bibliography(config, &workspace, &literature_files).await?;
        bib.apply_external_credentials(&bib_external_credentials(&config.external_resources));
        let wiki = open_wiki(config, storage.clone()).await?;
        spawn_wiki_agent_sync(&turso_store, &wiki);
        let datalake = Arc::new(
            data_lake::DataLake::open(config.state_dir.join("datalake.db"))
                .await
                .map_err(|error| Error::Other(format!("open data lake: {error}")))?,
        );

        tracing::info!("SharedInfra::open: all infrastructure ready");

        let mut browser_options = BrowserOptions::default();
        browser_options.headless = config.browser_headless;
        browser_options.no_sandbox = config.browser_no_sandbox;
        browser_options.download_dir = Some(browser_download_root(config));
        browser_options.download_vfs_path = Some(BROWSER_DOWNLOAD_WORKSPACE_PATH.to_string());
        let downloader_config = resource_downloader::runtime::load(&config.state_dir)
            .map_err(|error| Error::Other(format!("load resource downloader config: {error}")))?
            .unwrap_or_else(|| config.downloader.clone());
        let resource_downloader = Arc::new(
            DownloadManager::new(downloader_config, workspace.clone())
                .map_err(|error| Error::Other(format!("open resource downloader: {error}")))?,
        );

        Ok(Self {
            workspace,
            browser_downloads,
            literature_files,
            storage,
            rcsb,
            opengwas,
            resource_downloader,
            bib,
            memory,
            wiki,
            datalake,
            acp: Arc::new(ArcSwapOption::empty()),
            runtime_handle: tokio::runtime::Handle::current(),
            host_control: None,
            default_router: Arc::new(ArcSwap::from_pointee(ArcSwapOption::empty())),
            browsers: Arc::new(tokio::sync::Mutex::new(BrowserPool::default())),
            browser_options_template: browser_options,
            state_dir: config.state_dir.clone(),
        })
    }

    /// Apply updated `external.resources` credentials live across every shared
    /// literature client, and the OpenGWAS client.
    pub fn apply_external_resources(&self, ext: &autonomics_config::ExternalResourcesConfig) {
        self.bib
            .apply_external_credentials(&bib_external_credentials(ext));
        let cache_dir = ext
            .opengwas_cache_dir
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(std::path::PathBuf::from);
        if let Err(error) = self
            .opengwas
            .update_credentials(ext.opengwas_token.as_deref(), cache_dir)
        {
            tracing::warn!(%error, "failed to update OpenGWAS credentials");
        }
    }

    /// Spawn a new agent from an [`AgentConfig`].
    ///
    /// This method only needs [`SharedInfra`] — it does not touch the
    /// topology network or agent registry. Callers can clone `SharedInfra`
    /// (cheap, all `Arc`) into async tasks.
    pub async fn spawn_agent(
        &self,
        agent_path: &agentik_types::AgentPath,
        config: &AgentConfig,
        global_model: Arc<ArcSwapOption<agentik_sdk::model::Model>>,
        model_override: Option<crate::model_actor::ModelBinding>,
    ) -> Result<super::AgentHandle> {
        let (event_tx, event_rx) = tokio::sync::mpsc::unbounded_channel();
        let cancel_token = tokio_util::sync::CancellationToken::new();

        // Every agent gets a private model slot. The router slot is
        // private for an explicit selection and the shared default slot
        // otherwise, so retargeting the default reaches those agents.
        let group = model_override
            .as_ref()
            .and_then(|binding| binding.group_name().map(str::to_string));
        let (model, router) = match model_override {
            Some(crate::model_actor::ModelBinding::Model(model)) => {
                let router = Arc::new(ArcSwapOption::empty());
                (Some(model), router)
            }
            Some(binding @ crate::model_actor::ModelBinding::Group { .. }) => {
                let router = Arc::new(ArcSwapOption::empty());
                agentik_core::model_router::set_router(&router, binding.router());
                (Some(binding.placeholder()), router)
            }
            None => (
                global_model.load_full().as_deref().cloned(),
                Arc::clone(&self.default_router.load_full()),
            ),
        };
        let model = Arc::new(ArcSwapOption::from_pointee(model));

        let tool_list = self.agent_tools(agent_path).await?;

        let config_json = config.to_json();
        let storage = self.storage.clone();
        let defaults = self.memory.runtime_config();
        let runtime_config = agentik_core::AgentRuntimeConfig::new(
            config.runtime.use_memory.unwrap_or(defaults.use_memory),
            config
                .runtime
                .generate_memory
                .unwrap_or(defaults.generate_memory),
        );
        let memory = Arc::new(MemoryBackend::clone(&self.memory));
        memory.set_runtime_config(runtime_config);

        let mut builder = Agent::builder()
            .with_model(model.clone())
            .with_router(router)
            .with_agent_event_tx(event_tx)
            .with_path(agent_path.clone())
            .with_config_json(config_json)
            .with_system_prompt_identity(AGENT_IDENTITY)
            .with_storage(storage.clone());
        builder = builder.with_memory_backend(Arc::clone(&memory));

        let prompt = if self.acp_manager().is_some() {
            crate::config::system_prompt_with_acp()
        } else {
            crate::config::system_prompt()
        };
        builder = builder.with_system_prompt_section(prompt);
        builder = builder
            .with_tools(tool_list)
            .with_cancel_token(cancel_token.clone());

        if let Ok(Some(record)) = storage.get_agent_by_name(agent_path.as_str()).await {
            tracing::info!(
                agent = %agent_path,
                agent_id = %record.id,
                "restoring agent from storage"
            );
            builder = builder.with_id(record.id);
            // Session state is restored from storage in Agent::run() bootstrap
            // via per-session snapshot + WAL replay. No builder-level restore needed.
        }

        let mut agent = builder.build().await?;
        let agent_id = agent.id();
        let internal_tx = agent.internal_event_tx();
        let model_handle = agent.model_handle().clone();
        let router_handle = agent.router_handle().clone();
        let route_cell = agent.route_cell();

        // Wrap `agent.run()` in catch_unwind so a panic inside the agent
        // loop (e.g. a bug in compact, tool execution, or message handling)
        // is logged with a backtrace instead of silently killing the task.
        let agent_path_str = agent_path.as_str().to_string();
        let agent_task = agentik_core::supervise::spawn_safe(
            &self.runtime_handle,
            &format!("agent::{agent_path_str}"),
            async move {
                agent.run().await;
            },
        );

        Ok(super::AgentHandle {
            agent_id,
            path: agent_path.clone(),
            internal_tx,
            event_rx,
            agent_task,
            cancel_token,
            model: model_handle,
            router: router_handle,
            route: route_cell,
            group,
            memory,
        })
    }
    /// Return the installed [`acp::AcpManager`], if wired by the gateway/host.
    pub fn acp_manager(&self) -> Option<Arc<acp::AcpManager>> {
        self.acp.load_full()
    }

    /// Look up or create the per-agent deferred [`BrowserSession`].
    ///
    /// Returns the strong `Arc`; the agent's tool list owns it for the
    /// agent's lifetime, and the pool only retains a `Weak` so the Chromium
    /// process exits when the agent does. Chromium is not launched here — it
    /// starts lazily on the first `browser_*` tool call.
    pub(super) async fn browser_session_for(
        &self,
        agent_path: &str,
        options: BrowserOptions,
    ) -> Arc<BrowserSession> {
        let mut pool = self.browsers.lock().await;
        pool.prune_dead();
        if let Some(existing) = pool.by_path.get(agent_path).and_then(Weak::upgrade) {
            return existing;
        }
        let session = BrowserSession::deferred(options);
        pool.by_path
            .insert(agent_path.to_string(), Arc::downgrade(&session));
        session
    }

    /// Borrow the live browser session owned by the agent at `agent_path`,
    /// if Chromium has actually been started — read-only monitoring access
    /// (gateway browser monitor). Never launches a browser: an agent whose
    /// browser session has not been used yet, or whose session has dropped,
    /// yields `None`.
    pub async fn live_browser_session(&self, agent_path: &str) -> Option<Arc<BrowserSession>> {
        let pool = self.browsers.lock().await;
        pool.by_path
            .get(agent_path)
            .and_then(Weak::upgrade)
            .filter(|session| session.is_started())
    }

    /// Assemble the full unified tool set for an agent.
    pub(super) async fn agent_tools(
        &self,
        agent_path: &agentik_types::AgentPath,
    ) -> Result<Vec<agentik_core::tools::ToolRegistration>> {
        use crate::tools::*;
        use agentik_core::tools::ToolRegistration;

        let mut tools = vec![agentik_shell::tools::registration()];
        tools.extend(resource_downloader::tools::registrations(Arc::clone(
            &self.resource_downloader,
        )));

        // Every agent gets a deferred per-agent BrowserSession; Chromium only
        // launches on the first browser_* call. The session Arc is cloned into
        // every browser_* tool, while the pool retains a Weak.
        let session = self
            .browser_session_for(agent_path.as_str(), self.browser_options_template.clone())
            .await;
        tools.extend(browser_use::tools::registrations(session.clone()));
        tools.push(
            super::desktop_browser::DesktopBrowserTool {
                state_dir: self.state_dir.clone(),
                agent: agent_path.as_str().to_owned(),
            }
            .into(),
        );
        // Browser-backed manual literature import can also archive the active
        // tab's HTML when `archive_current_page=true`.
        tools.push(ToolRegistration::from(
            bib_base::library_tools::LiteratureImportManualTool {
                shared: self.bib.clone(),
                page: Some(std::sync::Arc::new(BrowserPageSource { session })),
            },
        ));

        tools.extend(crate::fs_tools::fs_registrations(
            Arc::clone(&self.workspace),
            Some(Arc::clone(&self.browser_downloads)),
        ));

        tools.extend(opengwas::opengwas_registrations(
            Arc::clone(&self.opengwas),
            Arc::clone(&self.workspace),
        ));

        tools.extend(opentargets_tools());
        tools.extend(gwascatalog_tools(Arc::clone(&self.workspace)));
        tools.extend(chembl_tools());
        tools.extend(rcsb_tools_with_client(self.rcsb.clone()));
        tools.extend(string_tools());
        tools.extend(kegg_tools());

        let bib_shared = self.bib.clone();
        // Highlight anchoring reads/generates the SDT structure through
        // BibShared, which must therefore carry the mounted VFS.
        let bib_shared = match bib_shared.file_storage.clone() {
            Some(_) => bib_shared,
            None => {
                let mut shared = (*bib_shared).clone();
                shared.file_storage = Some(Arc::clone(&self.literature_files));
                Arc::new(shared)
            }
        };
        let mut bib_tools = bib_base::bib_all_registrations(bib_shared.clone());
        // Keep the browser-backed `literature_import_manual` registered above.
        bib_tools.retain(|tool| tool.definition.name != "literature_import_manual");
        tools.extend(bib_tools);

        // Unified retrieval: one query across the local library and
        // the external discovery session engine, merged and ranked —
        // plus candidate import back into the library. These share
        // BibShared's clients, session engine and rate-limit windows.
        tools.extend(bib_base::unified_registrations(bib_shared.clone()));

        tools.extend(crate::manuscript_tools::registrations(
            self.bib.manuscripts.clone(),
            self.bib.bib.clone(),
            agent_path.as_str(),
        ));

        tools.extend(wiki::tools::wiki_read_registrations(self.wiki.clone()));
        tools.push(
            super::wiki_demo_preview::PreviewDemoTool {
                wiki: self.wiki.clone(),
                options: self.browser_options_template.clone(),
            }
            .into(),
        );
        tools.extend(wiki::tools::wiki_write_registrations(self.wiki.clone()));

        if agent_path.parent().is_some_and(|parent| parent.is_root())
            && wiki::task_board::WORKER_NAMES.contains(&agent_path.name())
            && let Some(board) = self.wiki.task_board()
        {
            tools.extend(wiki::tools::task_registrations(board, agent_path.as_str()));
        }

        // External ACP harness orchestration tools (acp_list_harnesses,
        // External ACP harness orchestration tools (acp_list_harnesses,
        // acp_list_sessions, acp_dispatch, acp_get_session, acp_control_session),
        // wired to Wiki, Bibliography, and VFS for research context packaging
        // and automatic Wiki 2D canvas `acp` cell mounting.
        tools.extend(crate::acp_tools::acp_tools_with_context(
            self.acp_manager(),
            agent_path,
            crate::acp_tools::AcpContextSources {
                wiki: Some(self.wiki.clone()),
                bib: Some(self.bib.clone()),
                workspace: Some(self.workspace.clone()),
                browser_downloads: Some(self.browser_downloads.clone()),
            },
        ));

        tools.extend(crate::datalake_tools::datalake_tool_registrations(
            self.datalake.clone(),
            Some(self.wiki.clone()),
            self.acp_manager(),
        ));

        // Host control tools (spawn_agent, delegate_to, list_agents, etc.)
        // Pass the agent's own path to scope visibility and child paths.
        tools.extend(crate::host_tools::host_tools(
            self.host_control.clone(),
            agent_path,
        ));

        Ok(tools)
    }
}

// ── SharedInfra::open, one section per function ─────────────────────
// The call order below is the construction order: VFS first, heavy
// stores last. Each function owns its section's inline commentary.

/// Open the shared agent storage — the one connection later upcast to
/// both the `AgentStorage` and `MemoryStore` trait objects.
///
/// Resolve DB paths from the catalog (allows provider overrides and
/// persistence-backed path changes; falls back to RuntimeConfig).
async fn open_agent_storage(config: &RuntimeConfig) -> Result<Arc<TursoAgentStorage>> {
    let agent_db = config.agent_db.clone();
    tracing::info!(
        "SharedInfra::open: opening agent storage at {}",
        agent_db.display()
    );
    let store = match TursoAgentStorage::open(&agent_db).await {
        Ok(s) => {
            tracing::info!(path = %agent_db.display(), "agent storage opened");
            s
        }
        Err(e) => {
            return Err(Error::Storage(e));
        }
    };
    Ok(Arc::new(store))
}

/// Open the wiki knowledge db + attachment blob backend and start the
/// wiki worker. Unconditional — the feature has no gate: the db lives at
/// `config.wiki_db_path`, blobs under the `/wiki-attachments` VFS mount
/// (rooted at `state_dir/wiki-attachments`, ensured by `vfs_setup`), every
/// agent gets the read tool group.
async fn open_wiki(
    config: &RuntimeConfig,
    agent_storage: Arc<dyn AgentStorage>,
) -> Result<Arc<WikiHandle>> {
    let wiki_db = config.wiki_db_path.clone();
    tracing::info!(
        path = %wiki_db.display(),
        "SharedInfra::open: opening wiki knowledge db"
    );
    let blobs = wiki::storage::local_blob::LocalBlobStore::new(wiki_attachments_root(config));
    let storage =
        wiki::storage::turso_wiki_storage::TursoWikiStorage::open(&wiki_db.to_string_lossy())
            .await
            .map_err(|error| Error::Other(format!("open wiki storage: {error}")))?
            .with_blob_store(blobs);
    let board = storage
        .task_board()
        .await
        .map_err(|error| Error::Other(format!("open Wiki task board: {error}")))?;
    Ok(Arc::new(
        wiki::service::start_with_agent_storage(Arc::new(storage), agent_storage)
            .with_task_board(board),
    ))
}

/// Forward durable user/assistant text commits in `agent.db` into any wiki
/// `agent` cells referencing that agent so wiki search stays up to date.
fn spawn_wiki_agent_sync(agent_store: &Arc<TursoAgentStorage>, wiki: &Arc<WikiHandle>) {
    let mut rx = agent_store.subscribe_transcript_updates();
    let store = Arc::clone(agent_store);
    let wiki = Arc::clone(wiki);
    tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(session_id) => {
                    let agent_id = match store.session_agent_id(session_id).await {
                        Ok(Some(id)) => id,
                        Ok(None) => continue,
                        Err(error) => {
                            tracing::debug!(%session_id, %error, "wiki agent sync: session lookup failed");
                            continue;
                        }
                    };
                    if let Err(error) = wiki.sync_agent_cells(agent_id, None).await {
                        tracing::debug!(%agent_id, %error, "wiki agent sync failed");
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                    tracing::debug!(skipped, "wiki agent sync listener lagged");
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
}

/// Open the dedicated memory knowledge database and build the process-wide
/// backend.
async fn open_memory(config: &RuntimeConfig) -> Result<Arc<MemoryBackend>> {
    let started = std::time::Instant::now();
    tracing::info!(
        path = %config.knowledge_db_path.display(),
        "SharedInfra::open: opening memory knowledge db"
    );
    let store = TursoMemoryStorage::open(&config.knowledge_db_path)
        .await
        .map_err(MemoryError::from)?;
    store
        .migrate_from_agent_db(&config.agent_db)
        .await
        .map_err(MemoryError::from)?;
    tracing::info!(
        elapsed_ms = started.elapsed().as_millis(),
        "memory knowledge db opened and legacy migration checked"
    );

    let memory_store: Arc<dyn MemoryStore> = Arc::new(store);
    let mut memory_config = MemoryConfig::new();
    memory_config.use_memory = config.use_memory;
    memory_config.generate_memory = config.generate_memory;
    Ok(Arc::new(MemoryBackend::new(
        memory_config,
        memory_store,
        None,
    )))
}

/// [`bib_base::library_tools::CurrentPageSource`] over the browser agent's
/// live session: captures the active tab's URL/title/HTML without the agent
/// round-tripping bytes back through the tool call.
struct BrowserPageSource {
    session: Arc<browser_use::BrowserSession>,
}

#[async_trait::async_trait]
impl bib_base::library_tools::CurrentPageSource for BrowserPageSource {
    async fn current_page(&self) -> std::result::Result<(String, String, String), String> {
        if !self.session.is_started() {
            return Err(
                "no browser session is active; navigate to a page before archiving it".into(),
            );
        }
        let tab = self.session.tab(None).await.map_err(|e| e.to_string())?;
        let url = tab
            .url()
            .await
            .map_err(|e| e.to_string())?
            .unwrap_or_default();
        let title = tab
            .title()
            .await
            .map_err(|e| e.to_string())?
            .unwrap_or_default();
        let html = tab.html().await.map_err(|e| e.to_string())?;
        Ok((url, title, html))
    }
}
/// Convert unified `external.resources` config to the bibliography client
/// credential bundle.
fn bib_external_credentials(
    ext: &autonomics_config::ExternalResourcesConfig,
) -> bib_base::ExternalResourceCredentials {
    bib_base::ExternalResourceCredentials {
        pubmed_api_key: ext.pubmed_api_key.clone(),
        pubmed_email: ext.pubmed_email.clone(),
        pubmed_tool: ext.pubmed_tool.clone(),
        openalex_api_key: ext.openalex_api_key.clone(),
        crossref_mailto: ext.crossref_mailto.clone(),
        crossref_plus_api_token: ext.crossref_plus_api_token.clone(),
        semantic_scholar_api_key: ext.semantic_scholar_api_key.clone(),
    }
}

/// Open the bibliography store + literature gateway once; every agent
/// that enables bibliography shares this handle and its connection pool.
async fn open_bibliography(
    config: &RuntimeConfig,
    workspace: &Arc<LocalStore>,
    files: &Arc<bib_base::LiteratureFiles>,
) -> Result<Arc<bib_base::BibShared>> {
    let bib_db_path = config.bib_db_path.clone();
    tracing::info!(
        "SharedInfra::open: opening bibliography db at {}",
        bib_db_path.display()
    );
    let bib = Arc::new(
        bib_base::BibShared::open_with_storage(
            &bib_db_path,
            config.bib_http.clone(),
            Some(workspace.clone()),
            Some(files.clone()),
        )
        .await?
        .with_file_storage(files.clone()),
    );
    Ok(bib)
}
