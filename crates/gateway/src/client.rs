//! The gateway client used by every Rust frontend (the TUI, `autonomics serve
//! stop`, the future headless gateway runner, the desktop shell).
//!
//! Two layers:
//! - [`GatewayClient`]: one method per REST endpoint;
//! - [`EventPump`]: the SSE consumer — connects with `Last-Event-ID`,
//!   auto-reconnects, dedups by seq, and surfaces `lag` as a frame the
//!   application answers by re-hydrating from [`GatewayClient::state`].

use std::time::Duration;

use agentik_core::AgentRuntimeOverrides;
use agentik_types::{AgentEvent, AgentPlan};
use eventsource_stream::Eventsource;
use futures::{Stream, StreamExt};
use runtime::control::AgentInfo;
use serde::Deserialize;
use uuid::Uuid;

use crate::proto::*;

/// One SSE frame, after wire parsing.
#[derive(Debug, Clone)]
pub enum GatewayFrame {
    /// Raw SSE frames carry the seq; useful for dedup ordering.
    Sequenced { seq: u64, inner: FrameInner },
    /// The subscriber lagged — the application must re-hydrate
    /// (`GatewayClient::state`) before applying further frames.
    Lag { missed: u64, resume_seq: u64 },
    /// Connection to the daemon was lost (and will be retried). The
    /// application may show a disconnected indicator.
    Disconnected,
    /// Reconnected after a drop.
    Reconnected,
}

#[derive(Debug, Clone)]
pub enum FrameInner {
    Agent { agent: String, event: AgentEvent },
    Host(HostEventView),
    Notice(GatewayNotice),
    Acp(acp::AcpGatewayEvent),
}

#[derive(serde::Deserialize)]
struct AgentEnvelope {
    agent: String,
    event: AgentEvent,
}

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("transport error: {0}")]
    Transport(String),
    #[error("api error ({status}): {message}")]
    Api { status: u16, message: String },
    #[error("protocol error: {0}")]
    Protocol(String),
}

impl From<reqwest::Error> for ClientError {
    fn from(error: reqwest::Error) -> Self {
        use std::error::Error;
        let mut message = error.to_string();
        if error.is_timeout() {
            message.push_str(" (request timed out)");
        } else if error.is_connect() {
            message.push_str(" (connection failed)");
        }
        let mut source = error.source();
        while let Some(cause) = source {
            message.push_str(&format!("; caused by: {cause}"));
            source = cause.source();
        }
        ClientError::Transport(message)
    }
}

impl ClientError {
    /// HTTP status for `Api` errors (for callers that branch on it).
    pub fn status(&self) -> Option<u16> {
        match self {
            ClientError::Api { status, .. } => Some(*status),
            _ => None,
        }
    }
}

pub type Result<T> = std::result::Result<T, ClientError>;

/// Thin REST + SSE client. Clonable (shares one reqwest connection pool).
#[derive(Clone)]
pub struct GatewayClient {
    http: reqwest::Client,
    /// SSE responses are intentionally long-lived, so they must not use
    /// `http`'s overall request timeout.
    sse_http: reqwest::Client,
    base: String,
}

impl GatewayClient {
    pub fn new(addr: &str, token: Option<&str>) -> Result<Self> {
        let mut headers = reqwest::header::HeaderMap::new();
        if let Some(token) = token {
            let value = reqwest::header::HeaderValue::from_str(&format!("Bearer {token}"))
                .map_err(|e| ClientError::Transport(format!("invalid token: {e}")))?;
            headers.insert(reqwest::header::AUTHORIZATION, value);
        }
        let build_client = |timeout: Option<Duration>| -> Result<reqwest::Client> {
            let mut builder = reqwest::Client::builder()
                .default_headers(headers.clone())
                .connect_timeout(Duration::from_secs(10));
            if let Some(timeout) = timeout {
                builder = builder.timeout(timeout);
            }
            builder.build().map_err(Into::into)
        };
        let http = build_client(Some(Duration::from_secs(30)))?;
        let sse_http = build_client(None)?;
        Ok(Self {
            http,
            sse_http,
            base: format!("http://{addr}/api/v1"),
        })
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    async fn request<T: serde::de::DeserializeOwned>(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&impl serde::Serialize>,
    ) -> Result<T> {
        let mut builder = self.http.request(method, self.url(path));
        if let Some(body) = body {
            builder = builder.json(body);
        }
        let response = builder.send().await?;
        let status = response.status();
        if !status.is_success() {
            let message = response
                .json::<serde_json::Value>()
                .await
                .ok()
                .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(String::from))
                .unwrap_or_else(|| status.to_string());
            return Err(ClientError::Api {
                status: status.as_u16(),
                message,
            });
        }
        Ok(response.json::<T>().await?)
    }

    async fn get<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T> {
        self.request(reqwest::Method::GET, path, None::<&serde_json::Value>)
            .await
    }

    /// GET with URL query parameters. Kept beside [`Self::get`] so endpoint
    /// wrappers retain the same error handling and bearer-token behavior.
    async fn get_with_query<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<T> {
        let response = self.http.get(self.url(path)).query(query).send().await?;
        let status = response.status();
        if !status.is_success() {
            let message = response
                .json::<serde_json::Value>()
                .await
                .ok()
                .and_then(|v| {
                    v.get("error")
                        .and_then(|error| error.as_str())
                        .map(String::from)
                })
                .unwrap_or_else(|| status.to_string());
            return Err(ClientError::Api {
                status: status.as_u16(),
                message,
            });
        }
        Ok(response.json::<T>().await?)
    }

    async fn send<T: serde::de::DeserializeOwned>(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&impl serde::Serialize>,
    ) -> Result<T> {
        self.request(method, path, body).await
    }

    /// Fire-and-forget POST that only checks the status code.
    async fn fire(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&impl serde::Serialize>,
    ) -> Result<()> {
        let mut builder = self.http.request(method, self.url(path));
        if let Some(body) = body {
            builder = builder.json(body);
        }
        let response = builder.send().await?;
        let status = response.status();
        if !status.is_success() {
            let message = response
                .json::<serde_json::Value>()
                .await
                .ok()
                .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(String::from))
                .unwrap_or_else(|| status.to_string());
            return Err(ClientError::Api {
                status: status.as_u16(),
                message,
            });
        }
        Ok(())
    }

    // ── daemon lifecycle ──

    pub async fn gateway_status(&self) -> Result<GatewayStatus> {
        self.get("/gateway/status").await
    }

    /// Probe variant: `Ok(None)` when the daemon is unreachable (connection
    /// refused / timeout / non-gateway responder).
    pub async fn gateway_status_opt(&self) -> Result<Option<GatewayStatus>> {
        match self
            .http
            .get(self.url("/gateway/status"))
            .timeout(Duration::from_secs(1))
            .send()
            .await
        {
            Ok(response) if response.status().is_success() => Ok(Some(response.json().await?)),
            Ok(_) => Ok(None),
            Err(error) if error.is_connect() || error.is_timeout() => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    // ── hydration ──

    pub async fn state(&self) -> Result<StateSnapshot> {
        self.get("/state").await
    }

    pub async fn profiles(&self) -> Result<Vec<agentik_core::AgentKind>> {
        self.get("/profiles").await
    }

    // ── agents ──

    pub async fn list_agents(&self) -> Result<Vec<AgentInfo>> {
        self.get("/agents").await
    }

    /// Spawn an agent from an agent-kind name (`researcher`/`developer`/
    /// `browser`/`curator`/`hpc-ops`). Returns the registered path.
    pub async fn spawn_agent(
        &self,
        name: &str,
        parent_path: &str,
        profile: &str,
        runtime: Option<AgentRuntimeOverrides>,
        model_spec: Option<&str>,
    ) -> Result<String> {
        let response: SpawnAgentResponse = self
            .send(
                reqwest::Method::POST,
                "/agents",
                Some(&SpawnAgentRequest {
                    name: name.to_string(),
                    parent_path: parent_path.to_string(),
                    profile: profile.to_string(),
                    runtime,
                    model_spec: model_spec.map(String::from),
                }),
            )
            .await?;
        Ok(response.path)
    }

    pub async fn deliver_message(&self, agent: &str, text: impl Into<String>) -> Result<()> {
        self.fire(
            reqwest::Method::POST,
            &format!("/agents/{}/messages", encode_segment(agent)),
            Some(&DeliverMessageRequest { text: text.into() }),
        )
        .await
    }

    pub async fn cancel_agent(&self, agent: &str) -> Result<()> {
        self.fire(
            reqwest::Method::POST,
            &format!("/agents/{}/cancel", encode_segment(agent)),
            None::<&serde_json::Value>,
        )
        .await
    }

    pub async fn compact_agent(&self, agent: &str) -> Result<()> {
        self.fire(
            reqwest::Method::POST,
            &format!("/agents/{}/compact", encode_segment(agent)),
            None::<&serde_json::Value>,
        )
        .await
    }

    pub async fn shutdown_agent(&self, agent: &str) -> Result<()> {
        self.fire(
            reqwest::Method::POST,
            &format!("/agents/{}/shutdown", encode_segment(agent)),
            None::<&serde_json::Value>,
        )
        .await
    }

    pub async fn agent_model_info(&self, agent: &str) -> Result<AgentModelInfoView> {
        self.get(&format!("/agents/{}/model", encode_segment(agent)))
            .await
    }

    pub async fn agent_runtime_config(&self, agent: &str) -> Result<AgentRuntimeConfigView> {
        self.get(&format!("/agents/{}/config", encode_segment(agent)))
            .await
    }

    pub async fn set_agent_runtime_config(
        &self,
        agent: &str,
        runtime: agentik_core::AgentRuntimeOverrides,
    ) -> Result<AgentRuntimeConfigView> {
        self.send(
            reqwest::Method::PUT,
            &format!("/agents/{}/config", encode_segment(agent)),
            Some(&SetAgentRuntimeConfigRequest { runtime }),
        )
        .await
    }

    /// Hot-swap an agent's model (also persists the preference).
    pub async fn set_agent_model(&self, agent: &str, spec: &str) -> Result<()> {
        self.fire(
            reqwest::Method::PUT,
            &format!("/agents/{}/model", encode_segment(agent)),
            Some(&SetAgentModelRequest {
                spec: spec.to_string(),
            }),
        )
        .await
    }

    pub async fn dag_snapshot(&self, agent: &str) -> Result<dag_core::dag::DagTuiSnapshot> {
        self.get(&format!("/agents/{}/dag", encode_segment(agent)))
            .await
    }

    /// Stage-model flow view: the agent session's authored flow plus the
    /// last run's per-process summary.
    pub async fn flow_view(&self, agent: &str) -> Result<data_engine::flow::FlowView> {
        self.get(&format!("/agents/{}/flow", encode_segment(agent)))
            .await
    }

    // ── context ──

    /// Resolve the identity and sole context for live or dormant views.
    /// Live agents also refresh `ContextList` on the event stream.
    pub async fn list_contexts(&self, agent: &str) -> Result<AgentContextResponse> {
        self.get(&format!("/agents/{}/context", encode_segment(agent)))
            .await
    }

    // ── storage ──

    pub async fn list_storage_agents(&self) -> Result<Vec<agentik_core::storage::AgentRecord>> {
        self.get("/storage/agents").await
    }

    /// Server-side identity search for the resume picker — one bounded
    /// page (path substring, newest activity first). Never the full
    /// table: the record count is unbounded under virtual-actor mode.
    pub async fn search_storage_agents(
        &self,
        query: &str,
        limit: u32,
    ) -> Result<Vec<agentik_core::storage::AgentRecord>> {
        let limit = limit.to_string();
        let query = query.trim();
        if query.is_empty() {
            self.get_with_query("/storage/agents", &[("limit", limit.as_str())])
                .await
        } else {
            self.get_with_query(
                "/storage/agents",
                &[("q", query), ("limit", limit.as_str())],
            )
            .await
        }
    }

    pub async fn list_stored_sessions(&self, agent_id: Uuid) -> Result<Vec<StoredSession>> {
        self.get(&format!("/storage/agents/{agent_id}/sessions"))
            .await
    }

    pub async fn delete_agent_record(&self, agent_id: Uuid) -> Result<()> {
        self.fire(
            reqwest::Method::DELETE,
            &format!("/storage/agents/{agent_id}"),
            None::<&serde_json::Value>,
        )
        .await
    }

    pub async fn rename_agent_record(&self, agent_id: Uuid, new_path: &str) -> Result<()> {
        self.fire(
            reqwest::Method::PATCH,
            &format!("/storage/agents/{agent_id}"),
            Some(&RenameAgentRequest {
                path: new_path.to_string(),
            }),
        )
        .await
    }

    /// Merged session history (transcript + compacted summaries + live
    /// rows), exactly what the TUI used to assemble in-process.
    pub async fn session_history(
        &self,
        agent_id: Uuid,
        session_id: Uuid,
    ) -> Result<Vec<agentik_sdk::types::messages::Message>> {
        self.get(&format!("/agents/{agent_id}/sessions/{session_id}/history"))
            .await
    }

    pub async fn load_plan(&self, agent_id: Uuid, session_id: Uuid) -> Result<Option<AgentPlan>> {
        self.get(&format!("/agents/{agent_id}/sessions/{session_id}/plan"))
            .await
    }

    // ── model config ──

    pub async fn model_catalog(&self) -> Result<ModelCatalog> {
        self.get("/model-config").await
    }

    pub async fn save_provider(&self, request: &SaveProviderRequest) -> Result<()> {
        self.fire(
            reqwest::Method::PUT,
            "/model-config/provider",
            Some(request),
        )
        .await
    }

    /// Add or update a custom model; built-in SDK presets are read-only.
    pub async fn save_model(&self, request: &SaveModelRequest) -> Result<()> {
        self.fire(reqwest::Method::PUT, "/model-config/model", Some(request))
            .await
    }

    /// Remove a custom model row. Built-in SDK presets are protected by the
    /// daemon-side guard and return an HTTP 400. The provider and model
    /// names travel as query parameters so the wire form stays RESTful
    /// even though DELETE has no body.
    pub async fn delete_model(&self, request: &DeleteModelRequest) -> Result<()> {
        let path = format!(
            "/model-config/model?provider_name={}&model_name={}",
            encode_segment(&request.provider_name),
            encode_segment(&request.model_name),
        );
        self.fire(reqwest::Method::DELETE, &path, None::<&serde_json::Value>)
            .await
    }

    /// Create a strategy group. Every member must resolve against the
    /// current catalogue.
    pub async fn create_model_group(
        &self,
        request: &SaveModelGroupRequest,
    ) -> Result<ModelGroupView> {
        self.request(reqwest::Method::POST, "/model-config/groups", Some(request))
            .await
    }

    /// Replace a strategy group's name, strategy and members.
    pub async fn replace_model_group(
        &self,
        id: &str,
        request: &SaveModelGroupRequest,
    ) -> Result<ModelGroupView> {
        self.request(
            reqwest::Method::PUT,
            &format!("/model-config/groups/{}", encode_segment(id)),
            Some(request),
        )
        .await
    }

    /// Delete a strategy group. A group still selected by the global
    /// default or by an agent is refused with an error naming them.
    pub async fn delete_model_group(&self, id: &str) -> Result<()> {
        self.fire(
            reqwest::Method::DELETE,
            &format!("/model-config/groups/{}", encode_segment(id)),
            None::<&serde_json::Value>,
        )
        .await
    }

    /// Validate, persist, and activate the default model. On success the
    /// daemon broadcasts `ModelChanged`.
    pub async fn set_active_model(&self, spec: &str) -> Result<()> {
        self.fire(
            reqwest::Method::PUT,
            "/model-config/active-model",
            Some(&SetActiveModelRequest {
                spec: spec.to_string(),
            }),
        )
        .await
    }

    /// Start a ChatGPT login; the daemon completes it in the background
    /// and reports via a `ChatgptLogin` notice frame.
    pub async fn start_chatgpt_login(&self) -> Result<String> {
        let response: ChatgptLoginStart = self
            .send(
                reqwest::Method::POST,
                "/model-config/chatgpt/login",
                None::<&serde_json::Value>,
            )
            .await?;
        Ok(response.url)
    }

    pub async fn refresh_chatgpt(&self) -> Result<bool> {
        let response: ChatgptRefreshResponse = self
            .send(
                reqwest::Method::POST,
                "/model-config/chatgpt/refresh",
                None::<&serde_json::Value>,
            )
            .await?;
        Ok(response.refreshed)
    }

    pub async fn gemini_oauth_capabilities(&self) -> Result<GeminiOAuthCapabilitiesView> {
        self.send(
            reqwest::Method::GET,
            "/model-config/gemini/oauth/capabilities",
            None::<&serde_json::Value>,
        )
        .await
    }

    pub async fn gemini_oauth_auth_url(
        &self,
        req: &GeminiAuthUrlRequest,
    ) -> Result<GeminiAuthUrlResponse> {
        self.send(
            reqwest::Method::POST,
            "/model-config/gemini/oauth/auth-url",
            Some(req),
        )
        .await
    }

    pub async fn gemini_oauth_exchange_code(
        &self,
        req: &GeminiExchangeCodeRequest,
    ) -> Result<GeminiLoginInfo> {
        self.send(
            reqwest::Method::POST,
            "/model-config/gemini/oauth/exchange-code",
            Some(req),
        )
        .await
    }

    pub async fn refresh_gemini(&self) -> Result<bool> {
        let response: GeminiRefreshResponse = self
            .send(
                reqwest::Method::POST,
                "/model-config/gemini/refresh",
                None::<&serde_json::Value>,
            )
            .await?;
        Ok(response.refreshed)
    }

    pub async fn fetch_catalog(&self, provider: &str, base_url: &str) -> Result<()> {
        self.fire(
            reqwest::Method::POST,
            &format!(
                "/model-config/providers/{}/catalog",
                encode_segment(provider)
            ),
            Some(&FetchCatalogRequest {
                base_url: base_url.to_string(),
            }),
        )
        .await
    }

    pub async fn embedding_config(&self) -> Result<EmbeddingConfigView> {
        self.get("/embedding-config").await
    }

    pub async fn save_embedding_config(
        &self,
        config: &EmbeddingConfigView,
    ) -> Result<EmbeddingConfigView> {
        self.send(
            reqwest::Method::PUT,
            "/embedding-config",
            Some(&SaveEmbeddingConfigRequest {
                config: config.clone(),
            }),
        )
        .await
    }

    // ── settings ──

    pub async fn settings(&self) -> Result<std::collections::HashMap<String, String>> {
        let map: SettingsMap = self.get("/settings").await?;
        Ok(map.settings)
    }

    pub async fn put_setting(&self, key: &str, value: &str) -> Result<()> {
        self.fire(
            reqwest::Method::PUT,
            "/settings",
            Some(&PutSettingRequest {
                key: key.to_string(),
                value: value.to_string(),
            }),
        )
        .await
    }

    // ── events ──

    /// Open the SSE stream. The returned response has its status checked
    /// (i.e. the server has accepted the subscription) but no frames
    /// consumed — the caller can then fetch `state()` for the snapshot
    /// and start consuming frames afterwards, applying only frames with
    /// `seq > snapshot.last_seq`.
    pub async fn connect_events(&self, last_event_id: u64) -> Result<reqwest::Response> {
        let response = self
            .sse_http
            .get(self.url("/events"))
            .header("last-event-id", last_event_id.to_string())
            .send()
            .await?;
        let status = response.status();
        if !status.is_success() {
            return Err(ClientError::Api {
                status: status.as_u16(),
                message: status.to_string(),
            });
        }
        Ok(response)
    }

    // ── bibliography ─────────────────────────────────────────────

    /// Fetch a bounded bibliography snapshot for the TUI popup. Collections
    /// and article search run daemon-side against the shared library.
    pub async fn bib_snapshot(&self, query: &str) -> Result<BibliographySnapshot> {
        #[derive(Deserialize)]
        struct Response {
            #[serde(default)]
            collections: Vec<bib_types::Collection>,
            articles: Vec<bib_types::Article>,
        }

        let response: Response = self
            .get_with_query("/bib/articles", &[("query", query), ("limit", "500")])
            .await?;
        Ok(BibliographySnapshot {
            collections: response.collections,
            articles: response.articles,
        })
    }

    /// Fetch one article's full-text row and annotations. Article IDs may
    /// contain `/` (DOI-style IDs), so they are encoded as a single segment.
    pub async fn bib_article_detail(&self, article_id: &str) -> Result<BibliographyArticleDetail> {
        self.get(&format!("/bib/articles/{}", encode_segment(article_id)))
            .await
    }

    // ── wiki ─────────────────────────────────────────────────────

    /// List live wiki entry summaries ordered by descending mtime.
    pub async fn wiki_list_entries(
        &self,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<WikiEntrySummary>> {
        #[derive(Deserialize)]
        struct Response {
            #[serde(default)]
            entries: Vec<WikiEntrySummary>,
        }

        let limit_str = limit.clamp(1, 200).to_string();
        let offset_str = offset.to_string();
        let response: Response = self
            .get_with_query(
                "/wiki/entries",
                &[
                    ("limit", limit_str.as_str()),
                    ("offset", offset_str.as_str()),
                ],
            )
            .await?;
        Ok(response.entries)
    }

    /// Fetch a single wiki entry including its Markdown body.
    pub async fn wiki_get_entry(&self, entry_id: &str) -> Result<WikiEntryDetail> {
        self.get(&format!("/wiki/entries/{}", encode_segment(entry_id)))
            .await
    }

    /// Fetch resolved outgoing and incoming wiki links for an entry.
    pub async fn wiki_entry_links(&self, entry_id: &str) -> Result<WikiEntryLinks> {
        self.get(&format!("/wiki/entries/{}/links", encode_segment(entry_id)))
            .await
    }

    /// Run daemon-side BM25 search across wiki entries.
    pub async fn wiki_search(&self, query: &str, limit: usize) -> Result<Vec<WikiSearchHit>> {
        #[derive(Deserialize)]
        struct Response {
            #[serde(default)]
            results: Vec<WikiSearchHit>,
        }

        let limit_str = limit.clamp(1, 50).to_string();
        let response: Response = self
            .get_with_query(
                "/wiki/search",
                &[("q", query), ("limit", limit_str.as_str())],
            )
            .await?;
        Ok(response.results)
    }

    // ── compute targets and HPC jobs ─────────────────────────────

    /// Operator compute-registry status: targets, data sources, selection.
    pub async fn compute_status(&self) -> Result<runtime::compute::ComputeStatus> {
        self.get("/compute").await
    }

    pub async fn repair_compute_worker(
        &self,
        request: &serde_json::Value,
    ) -> Result<runtime::compute::ComputeRegistryState> {
        self.repair_compute_worker_with_progress(request, |_, _| {})
            .await
    }

    pub async fn repair_compute_worker_with_progress(
        &self,
        request: &serde_json::Value,
        progress: impl FnMut(&str, &str),
    ) -> Result<runtime::compute::ComputeRegistryState> {
        self.compute_operation_with_progress("/compute/repair-worker/stream", request, progress)
            .await
    }

    /// One-shot composite enrollment from minimal operator input: probes
    /// the worker binary, generates and pins its profile, creates the
    /// data-domain mount, saves the target and optionally selects it.
    pub async fn compute_enroll(
        &self,
        request: &runtime::compute::EnrollRequest,
    ) -> Result<runtime::compute::ComputeRegistryState> {
        self.compute_enroll_with_progress(request, |_, _| {}).await
    }

    /// Enroll once and consume request-scoped progress without reconnecting/replaying.
    pub async fn compute_enroll_with_progress(
        &self,
        request: &runtime::compute::EnrollRequest,
        progress: impl FnMut(&str, &str),
    ) -> Result<runtime::compute::ComputeRegistryState> {
        self.compute_operation_with_progress("/compute/enroll/stream", request, progress)
            .await
    }

    async fn compute_operation_with_progress(
        &self,
        path: &str,
        request: &impl serde::Serialize,
        mut progress: impl FnMut(&str, &str),
    ) -> Result<runtime::compute::ComputeRegistryState> {
        let response = self
            .sse_http
            .post(self.url(path))
            .json(request)
            .send()
            .await?;
        if !response.status().is_success() {
            let status = response.status().as_u16();
            return Err(ClientError::Api {
                status,
                message: response.text().await?,
            });
        }
        let mut stream = response.bytes_stream().eventsource();
        while let Some(event) = stream.next().await {
            let event = event.map_err(|error| ClientError::Transport(error.to_string()))?;
            let value: serde_json::Value = serde_json::from_str(&event.data)
                .map_err(|error| ClientError::Protocol(error.to_string()))?;
            match value["type"].as_str() {
                Some("progress") => progress(
                    value["stage"].as_str().unwrap_or("connection"),
                    value["message"].as_str().unwrap_or(""),
                ),
                Some("result") => {
                    return serde_json::from_value(value["state"].clone())
                        .map_err(|error| ClientError::Protocol(error.to_string()));
                }
                Some("error") => {
                    return Err(ClientError::Api {
                        status: 400,
                        message: value["message"]
                            .as_str()
                            .unwrap_or("enrollment failed")
                            .into(),
                    });
                }
                _ => {
                    return Err(ClientError::Protocol(
                        "unknown compute operation event".into(),
                    ));
                }
            }
        }
        Err(ClientError::Transport(
            "compute operation connection closed before a result; check registry before retrying"
                .into(),
        ))
    }

    /// Read-only readiness blockers for an explicit workflow requirement set.
    pub async fn compute_readiness(
        &self,
        request: &runtime::compute::ReadinessRequest,
    ) -> Result<serde_json::Value> {
        self.request(reqwest::Method::POST, "/compute/readiness", Some(request))
            .await
    }

    /// Image evidence for one target's admitted container mapping.
    pub async fn compute_image_evidence(
        &self,
        target_id: &str,
        reference: &str,
    ) -> Result<runtime::compute::ComputeImageEvidence> {
        self.get(&format!(
            "/compute/image-evidence?target_id={}&reference={}",
            encode_segment(target_id),
            encode_segment(reference)
        ))
        .await
    }

    /// Save the current compute target configuration.
    pub async fn save_compute_target(
        &self,
        request: &runtime::compute::SaveTarget,
    ) -> Result<runtime::compute::ComputeRegistryState> {
        self.request(reqwest::Method::PUT, "/compute/targets", Some(request))
            .await
    }

    pub async fn save_compute_target_json(
        &self,
        request: &serde_json::Value,
    ) -> Result<runtime::compute::ComputeRegistryState> {
        self.request(reqwest::Method::PUT, "/compute/targets", Some(request))
            .await
    }

    pub async fn delete_compute_target(
        &self,
        id: &str,
    ) -> Result<runtime::compute::ComputeRegistryState> {
        self.request(
            reqwest::Method::DELETE,
            &format!("/compute/targets/{}", encode_segment(id)),
            None::<&serde_json::Value>,
        )
        .await
    }

    /// Select a target for subsequent runs.
    pub async fn select_compute_target(
        &self,
        request: &runtime::compute::SelectTarget,
    ) -> Result<runtime::compute::ComputeRegistryState> {
        self.request(reqwest::Method::PUT, "/compute/policy", Some(request))
            .await
    }

    /// Select a target by id.
    pub async fn select_compute_target_by_id(
        &self,
        target_id: String,
    ) -> Result<runtime::compute::ComputeRegistryState> {
        self.select_compute_target(&runtime::compute::SelectTarget { target_id })
            .await
    }

    /// Enroll a data source mount.
    pub async fn add_data_source(
        &self,
        request: &runtime::compute::SaveDataSource,
    ) -> Result<runtime::compute::ComputeRegistryState> {
        self.request(
            reqwest::Method::POST,
            "/compute/data-sources",
            Some(request),
        )
        .await
    }

    /// Read-only connectivity/configuration check; never submits a job.
    pub async fn check_compute_target(&self, id: &str) -> Result<serde_json::Value> {
        self.request(
            reqwest::Method::POST,
            &format!("/compute/targets/{}/check", encode_segment(id)),
            None::<&()>,
        )
        .await
    }

    /// Durable HPC monitor inventory (owned jobs and their terminal evidence).
    pub async fn hpc_jobs(&self) -> Result<serde_json::Value> {
        self.get("/hpc/jobs").await
    }

    /// Effective HPC (Slurm) site configuration snapshot.
    pub async fn hpc_config(&self) -> Result<serde_json::Value> {
        self.get("/hpc/config").await
    }

    /// Persist an operator HPC site profile (takes effect on daemon restart).
    pub async fn update_hpc_config(
        &self,
        profile: &serde_json::Value,
    ) -> Result<serde_json::Value> {
        self.request(reqwest::Method::PUT, "/hpc/config", Some(profile))
            .await
    }

    // ── VFS browser (/vfs) ───────────────────────────────────────────

    /// Mount-aware directory listing (one page).
    pub async fn vfs_list(
        &self,
        path: &str,
        limit: u32,
        offset: u32,
    ) -> Result<vfs::browse::VfsListing> {
        let limit = limit.to_string();
        let offset = offset.to_string();
        self.get_with_query(
            "/vfs/list",
            &[("path", path), ("limit", &limit), ("offset", &offset)],
        )
        .await
    }

    /// Declarative mount table.
    pub async fn vfs_mounts(&self) -> Result<crate::proto::VfsMountsReply> {
        self.get("/vfs/mounts").await
    }

    /// Bounded UTF-8 text read (preview/editor).
    pub async fn vfs_read_text(&self, path: &str) -> Result<vfs::browse::TextRead> {
        self.get_with_query("/vfs/text", &[("path", path)]).await
    }

    /// Create a directory.
    pub async fn vfs_mkdir(&self, path: &str) -> Result<serde_json::Value> {
        self.request(
            reqwest::Method::POST,
            "/vfs/mkdir",
            Some(&serde_json::json!({ "path": path })),
        )
        .await
    }

    /// Delete a file or directory.
    pub async fn vfs_delete(&self, path: &str, recursive: bool) -> Result<serde_json::Value> {
        let recursive = recursive.to_string();
        let response = self
            .http
            .delete(self.url("/vfs/entry"))
            .query(&[("path", path), ("recursive", recursive.as_str())])
            .send()
            .await?;
        let status = response.status();
        if !status.is_success() {
            let message = response
                .json::<serde_json::Value>()
                .await
                .ok()
                .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(String::from))
                .unwrap_or_else(|| status.to_string());
            return Err(ClientError::Api {
                status: status.as_u16(),
                message,
            });
        }
        Ok(response.json().await?)
    }

    /// Rename/move an entry.
    pub async fn vfs_move(&self, src: &str, dst: &str) -> Result<serde_json::Value> {
        self.request(
            reqwest::Method::POST,
            "/vfs/move",
            Some(&serde_json::json!({ "src": src, "dst": dst })),
        )
        .await
    }

    /// Create/overwrite a text file (`original: null` overwrites).
    pub async fn vfs_write_text(&self, path: &str, contents: &str) -> Result<serde_json::Value> {
        self.request(
            reqwest::Method::PUT,
            "/vfs/text",
            Some(&serde_json::json!({ "path": path, "contents": contents, "original": null })),
        )
        .await
    }

    pub async fn acp_presets(&self) -> Result<Vec<acp::HarnessPreset>> {
        self.get("/api/v1/acp/presets").await
    }

    pub async fn acp_harnesses(&self) -> Result<Vec<acp::HarnessConfig>> {
        self.get("/api/v1/acp/harnesses").await
    }

    pub async fn acp_discover_harnesses(&self) -> Result<acp::DiscoverHarnessesResult> {
        self.request(
            reqwest::Method::POST,
            "/api/v1/acp/harnesses/discover",
            None::<&serde_json::Value>,
        )
        .await
    }

    pub async fn acp_create_harness(
        &self,
        input: &acp::HarnessInput,
    ) -> Result<acp::HarnessConfig> {
        self.request(reqwest::Method::POST, "/api/v1/acp/harnesses", Some(input))
            .await
    }

    pub async fn acp_update_harness(
        &self,
        id: &str,
        input: &acp::HarnessInput,
    ) -> Result<acp::HarnessConfig> {
        self.request(
            reqwest::Method::PUT,
            &format!("/api/v1/acp/harnesses/{id}"),
            Some(input),
        )
        .await
    }

    pub async fn acp_delete_harness(&self, id: &str) -> Result<()> {
        let response = self
            .http
            .delete(self.url(&format!("/api/v1/acp/harnesses/{id}")))
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(ClientError::Api {
                status: response.status().as_u16(),
                message: response.status().to_string(),
            });
        }
        Ok(())
    }

    pub async fn acp_probe_harness(&self, id: &str) -> Result<acp::ProbeResult> {
        self.request(
            reqwest::Method::POST,
            &format!("/api/v1/acp/harnesses/{id}/probe"),
            None::<&serde_json::Value>,
        )
        .await
    }

    pub async fn acp_sessions(&self) -> Result<Vec<acp::SessionSummary>> {
        self.get("/api/v1/acp/sessions").await
    }

    pub async fn acp_create_session(
        &self,
        req: &acp::CreateSessionRequest,
    ) -> Result<acp::SessionDetail> {
        self.request(reqwest::Method::POST, "/api/v1/acp/sessions", Some(req))
            .await
    }

    pub async fn acp_session(&self, id: &str) -> Result<acp::SessionDetail> {
        self.get(&format!("/api/v1/acp/sessions/{id}")).await
    }

    pub async fn acp_send_prompt(&self, id: &str, text: &str) -> Result<()> {
        let body = serde_json::json!({ "text": text });
        let _: serde_json::Value = self
            .request(
                reqwest::Method::POST,
                &format!("/api/v1/acp/sessions/{id}/prompt"),
                Some(&body),
            )
            .await?;
        Ok(())
    }

    pub async fn acp_cancel_turn(&self, id: &str) -> Result<()> {
        let response = self
            .http
            .post(self.url(&format!("/api/v1/acp/sessions/{id}/cancel")))
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(ClientError::Api {
                status: response.status().as_u16(),
                message: response.status().to_string(),
            });
        }
        Ok(())
    }

    pub async fn acp_stop_session(&self, id: &str) -> Result<acp::SessionSummary> {
        self.request(
            reqwest::Method::POST,
            &format!("/api/v1/acp/sessions/{id}/stop"),
            None::<&serde_json::Value>,
        )
        .await
    }

    pub async fn acp_delete_session(&self, id: &str) -> Result<()> {
        let response = self
            .http
            .delete(self.url(&format!("/api/v1/acp/sessions/{id}")))
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(ClientError::Api {
                status: response.status().as_u16(),
                message: response.status().to_string(),
            });
        }
        Ok(())
    }

    pub async fn acp_respond_permission(
        &self,
        session_id: &str,
        request_id: &str,
        decision: &acp::PermissionDecision,
    ) -> Result<()> {
        let response = self
            .http
            .post(self.url(&format!(
                "/api/v1/acp/sessions/{session_id}/permissions/{request_id}"
            )))
            .json(decision)
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(ClientError::Api {
                status: response.status().as_u16(),
                message: response.status().to_string(),
            });
        }
        Ok(())
    }
}

/// Percent-encode a path segment so agent paths containing `/` survive
/// URL routing (the encoded `%2F` does not split segments).
pub fn encode_segment(value: &str) -> String {
    const RESERVED: &percent_encoding::AsciiSet = &percent_encoding::CONTROLS
        .add(b'/')
        .add(b'%')
        .add(b' ')
        .add(b'#')
        .add(b'?');
    percent_encoding::utf8_percent_encode(value, RESERVED).to_string()
}

/// The payload of one sequenced SSE frame, parsed. Shared by
/// [`EventPump`] and by one-shot consumers that drive the stream inline
/// (the headless gateway runner).
#[derive(Debug, Clone)]
pub enum ParsedFrame {
    Agent { agent: String, event: AgentEvent },
    Host(HostEventView),
    Notice(GatewayNotice),
    Acp(acp::AcpGatewayEvent),
    Lag { missed: u64, resume_seq: u64 },
}

/// Parse one raw SSE event into `(seq, payload)`. Returns `None` for
/// keepalive comments and unsequenced / unknown frames.
pub fn parse_frame(event: &eventsource_stream::Event) -> Option<(u64, ParsedFrame)> {
    let seq = event.id.parse::<u64>().ok()?;
    let parsed = match event.event.as_str() {
        "agent" => {
            let envelope: AgentEnvelope = serde_json::from_str(&event.data).ok()?;
            ParsedFrame::Agent {
                agent: envelope.agent,
                event: envelope.event,
            }
        }
        "host" => ParsedFrame::Host(serde_json::from_str(&event.data).ok()?),
        "notice" => ParsedFrame::Notice(serde_json::from_str(&event.data).ok()?),
        "acp" => ParsedFrame::Acp(serde_json::from_str(&event.data).ok()?),
        "lag" => {
            let lag: LagFrame = serde_json::from_str(&event.data).ok()?;
            ParsedFrame::Lag {
                missed: lag.missed,
                resume_seq: lag.resume_seq,
            }
        }
        _ => return None,
    };
    Some((seq, parsed))
}

/// The SSE consumer task. Spawn via [`EventPump::spawn`]; it forwards
/// deduplicated [`GatewayFrame`]s into an unbounded channel until the
/// daemon connection drops permanently (channel closed / fatal error),
/// reconnecting with `Last-Event-ID` on transient failures.
pub struct EventPump;

impl EventPump {
    /// Spawn the pump on the current runtime. `client` is consumed.
    pub fn spawn(
        client: GatewayClient,
        mut last_seq: u64,
        tx: tokio::sync::mpsc::UnboundedSender<GatewayFrame>,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let mut announced_disconnect = false;
            'outer: loop {
                let response = match client.connect_events(last_seq).await {
                    Ok(response) => response,
                    Err(error) => {
                        tracing::warn!(error = %error, "gateway event stream connect failed");
                        if !announced_disconnect {
                            let _ = tx.send(GatewayFrame::Disconnected);
                            announced_disconnect = true;
                        }
                        tokio::time::sleep(Duration::from_millis(500)).await;
                        continue 'outer;
                    }
                };
                if announced_disconnect {
                    let _ = tx.send(GatewayFrame::Reconnected);
                    announced_disconnect = false;
                }

                let mut stream = response.bytes_stream().eventsource();
                loop {
                    match stream.next().await {
                        Some(Ok(event)) => {
                            let Some((seq, parsed)) = parse_frame(&event) else {
                                continue; // keepalive comments / unsequenced frames
                            };
                            if seq <= last_seq {
                                continue; // replay duplicate
                            }
                            let inner = match parsed {
                                ParsedFrame::Lag { missed, resume_seq } => {
                                    if tx.send(GatewayFrame::Lag { missed, resume_seq }).is_err() {
                                        return; // consumer gone
                                    }
                                    continue;
                                }
                                ParsedFrame::Agent { agent, event } => {
                                    FrameInner::Agent { agent, event }
                                }
                                ParsedFrame::Host(view) => FrameInner::Host(view),
                                ParsedFrame::Notice(notice) => FrameInner::Notice(notice),
                                ParsedFrame::Acp(ev) => FrameInner::Acp(ev),
                            };
                            last_seq = seq;
                            if tx.send(GatewayFrame::Sequenced { seq, inner }).is_err() {
                                return; // consumer gone
                            }
                        }
                        Some(Err(error)) => {
                            tracing::warn!(error = %error, "gateway event stream error; reconnecting");
                            break;
                        }
                        None => {
                            tracing::warn!("gateway event stream ended; reconnecting");
                            break;
                        }
                    }
                }
                // Stream broke — reconnect from the last applied seq.
                if !announced_disconnect {
                    let _ = tx.send(GatewayFrame::Disconnected);
                    announced_disconnect = true;
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn enrollment_stream_delivers_progress_before_remote_failure() {
        use axum::{
            Router,
            response::sse::{Event, Sse},
            routing::post,
        };
        let progress_seen = std::sync::Arc::new(tokio::sync::Notify::new());
        let signal = progress_seen.clone();
        let app = Router::new().route("/api/v1/compute/enroll/stream", post(move || {
            let signal = signal.clone();
            async move {
                let stream = futures::stream::unfold(0, move |step| {
                    let signal = signal.clone();
                    async move {
                        let value = match step {
                            0 => serde_json::json!({"type":"progress","stage":"authenticate","message":"connecting"}),
                            1 => {
                                signal.notified().await;
                                serde_json::json!({"type":"error","message":"authentication refused"})
                            }
                            _ => return None,
                        };
                        Some((Ok::<_, std::convert::Infallible>(Event::default().data(value.to_string())), step + 1))
                    }
                });
                Sse::new(stream)
            }
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let client = GatewayClient::new(&addr.to_string(), None).unwrap();
        let request = serde_json::from_value(serde_json::json!({
            "id":"test","login_alias":"test","worker_executable":"/bin/worker"
        }))
        .unwrap();
        let mut stages = Vec::new();
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            client.compute_enroll_with_progress(&request, |stage, _| {
                stages.push(stage.to_owned());
                progress_seen.notify_one();
            }),
        )
        .await
        .unwrap();
        server.abort();
        assert_eq!(stages, ["authenticate"]);
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("authentication refused")
        );
    }

    #[tokio::test]
    async fn repair_stream_delivers_output_before_completion() {
        use axum::{
            Router,
            response::sse::{Event, Sse},
            routing::post,
        };
        let progress_seen = std::sync::Arc::new(tokio::sync::Notify::new());
        let signal = progress_seen.clone();
        let app = Router::new().route("/api/v1/compute/repair-worker/stream", post(move || {
            let signal = signal.clone();
            async move {
                let stream = futures::stream::unfold(0, move |step| {
                    let signal = signal.clone();
                    async move {
                        let value = match step {
                            0 => serde_json::json!({"type":"progress","stage":"authenticate","message":"stdout: connected"}),
                            1 => {
                                signal.notified().await;
                                serde_json::json!({"type":"error","message":"worker unavailable"})
                            }
                            _ => return None,
                        };
                        Some((Ok::<_, std::convert::Infallible>(Event::default().data(value.to_string())), step + 1))
                    }
                });
                Sse::new(stream)
            }
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let client = GatewayClient::new(&addr.to_string(), None).unwrap();
        let request = serde_json::json!({"target_id":"test"});
        let mut stages = Vec::new();
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            client.repair_compute_worker_with_progress(&request, |stage, _| {
                stages.push(stage.to_owned());
                progress_seen.notify_one();
            }),
        )
        .await
        .unwrap();
        server.abort();
        assert_eq!(stages, ["authenticate"]);
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("worker unavailable")
        );
    }

    #[test]
    fn agent_paths_survive_segment_encoding() {
        assert_eq!(encode_segment("/root/worker"), "%2Froot%2Fworker");
        assert_eq!(encode_segment("plain"), "plain");
    }
}
