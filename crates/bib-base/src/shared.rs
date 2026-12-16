//! Process-level shared bibliography infrastructure.
//!
//! [`BibShared`] aggregates the storage handle ([`BibBase`]), the
//! literature query gateway ([`LiteratureGateway`]) **and** the underlying
//! HTTP clients / rate-limiters used by the gateway's sources into a
//! single cheaply-cloneable bundle.
//!
//! Why fold the HTTP clients in here?
//!
//! Without this, every [`BibShared::open`] call would also call
//! `EutilsClient::from_env`, `ArxivClient::new`, and `reqwest::Client::new`
//! afresh. In a multi-agent network this means N independent reqwest
//! connection pools, N independent arXiv rate-limit windows
//! (`ArxivClient` keeps a `Mutex<Option<Instant>>` for the 3 s arXiv
//! policy), and N independent `EuropePmcClient`s inside the library
//! tool registrations. Folding the clients into `BibShared` means the
//! process has **one** shared connection pool and **one** shared rate
//! limiter regardless of how many agents run.
//!
//! `BibShared` is `Clone` and every field is `Arc`-backed, so handing a
//! clone to each spawned agent is cheap.

use crate::LiteratureFiles;
use local_fs::LocalStore;
use manuscript_core::ManuscriptStore;
use std::sync::Arc;

use tokio::sync::Semaphore;

use crate::Result;
use crate::bib_base::BibBase;
use crate::extract::TextExtractor;
use crate::query::LiteratureGateway;

/// Build the shared `reqwest::Client` from [`BibHttpOptions`]. Used by
/// `BiorxivSource` and any future source that wants a bare HTTP client.
fn http_client_from(opts: crate::BibHttpOptions) -> Arc<reqwest::Client> {
    Arc::new(opts.build_client())
}

/// Build an [`openalex::OpenAlexClient`] over the shared HTTP client from
/// the `OPENALEX_API_KEY` environment variable (optional; absent ⇒
/// free/anonymous tier).
fn openalex_client_from_env(http: reqwest::Client) -> Arc<openalex::OpenAlexClient> {
    let key = std::env::var("OPENALEX_API_KEY")
        .ok()
        .filter(|s| !s.trim().is_empty());
    Arc::new(openalex::OpenAlexClient::with_client(http, key.as_deref()))
}

/// Build a [`crossref::CrossrefClient`] over the shared HTTP client with
/// optional `CROSSREF_MAILTO` and `CROSSREF_PLUS_API_TOKEN` configuration.
fn crossref_client_from_env(http: reqwest::Client) -> Arc<crossref::CrossrefClient> {
    let mailto = std::env::var("CROSSREF_MAILTO")
        .ok()
        .filter(|s| !s.trim().is_empty());
    let builder = crossref::CrossrefClient::builder().reqwest_client(http);
    let builder = match mailto {
        Some(email) => builder.mailto(email),
        None => builder,
    };
    let builder = match std::env::var("CROSSREF_PLUS_API_TOKEN")
        .ok()
        .filter(|token| !token.trim().is_empty())
    {
        Some(token) => builder.bearer_token(token),
        None => builder,
    };
    Arc::new(builder.build())
}

/// Build a [`semantic_scholar::S2Client`] over the shared HTTP client from
/// the `S2_API_KEY` environment variable (optional; absent ⇒ lower rate
/// limit).
fn s2_client_from_env(http: reqwest::Client) -> Arc<semantic_scholar::S2Client> {
    let key = std::env::var("S2_API_KEY")
        .ok()
        .filter(|s| !s.trim().is_empty());
    let client = semantic_scholar::S2Client::with_client(http);
    let client = match key {
        Some(k) => client.with_api_key(k),
        None => client,
    };
    Arc::new(client)
}

/// Live-updatable credentials for all external literature & PDF extraction
/// clients held by [`BibShared`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExternalResourceCredentials {
    pub pubmed_api_key: Option<String>,
    pub pubmed_email: Option<String>,
    pub pubmed_tool: Option<String>,
    pub openalex_api_key: Option<String>,
    pub crossref_mailto: Option<String>,
    pub crossref_plus_api_token: Option<String>,
    pub semantic_scholar_api_key: Option<String>,
    pub mineru_api_key: Option<String>,
    pub mineru_api_url: Option<String>,
}

/// Aggregated, process-level bibliography handle. Cheap to clone
/// (`Arc`-backed).
#[derive(Clone)]
pub struct BibShared {
    /// Source-first LaTeX projects owned by this bibliography library.
    pub manuscripts: Arc<manuscript_core::ManuscriptStore>,
    /// RSS/Atom feed subscriptions: feeds, inbox items and scheduler state.
    pub rss: crate::rss::RssStore,
    rss_scheduler: Arc<tokio::sync::OnceCell<crate::rss::RssScheduler>>,
    pub discovery_acquisitions: crate::discovery_acquisition::DiscoveryAcquisitions,
    pub discovery_sessions: crate::discovery_sessions::DiscoverySessions,
    pub search_cancellations: Arc<crate::search_cancellation::SearchCancellationRegistry>,
    /// Storage handle for the bibliography library (articles, collections,
    /// fulltexts, annotations, …).
    pub bib: Arc<BibBase>,
    /// Original full-text files and their derived files.
    ///
    /// Production hosts attach the process-wide literature directory, while
    /// lightweight in-memory callers may omit it.
    pub file_storage: Option<Arc<LiteratureFiles>>,
    /// Multi-source literature search/fetch gateway.
    ///
    /// Built with the shared `eutils` / `arxiv` / `http` clients below so
    /// every `Arc<LiteratureGateway>` clone shares a single connection
    /// pool and a single arXiv rate-limit window.
    pub gateway: Arc<LiteratureGateway>,

    /// Shared NCBI E-utilities (PubMed) client.
    pub eutils: Arc<eutils::EutilsClient>,
    /// Shared arXiv API client. Its internal `last_request` mutex is what
    /// enforces the 3-second arXiv rate limit; sharing one instance
    /// process-wide means that limit is enforced globally instead of
    /// per-agent.
    pub arxiv: Arc<arxiv::ArxivClient>,
    /// Shared raw `reqwest::Client` used by `BiorxivSource` (and any
    /// future source that wants a bare HTTP client).
    pub http: Arc<reqwest::Client>,
    /// Shared Europe PMC client used by the `bib_save` DAG node's
    /// open-access full-text auto-fetch (`fetch_fulltext: true`).
    pub europe_pmc: Arc<europepmc::EuropePmcClient>,

    /// Shared OpenAlex client. Loaded into the [`LiteratureGateway`] as
    /// [`OpenAlexSource`](crate::OpenAlexSource) and also used by the
    /// standalone autocomplete tool.
    /// API key read from `OPENALEX_API_KEY` (optional; absent = free tier).
    pub openalex: Arc<openalex::OpenAlexClient>,

    /// Shared Crossref client. Loaded into the [`LiteratureGateway`] as
    /// [`CrossrefSource`](crate::CrossrefSource) and also used by the
    /// standalone type-catalogue tool. A contact email read from
    /// `CROSSREF_MAILTO` (optional) routes requests to the polite pool.
    pub crossref: Arc<crossref::CrossrefClient>,

    /// Shared Semantic Scholar client. Loaded into the
    /// [`LiteratureGateway`] as [`S2Source`](crate::S2Source) and also
    /// used by the standalone citation/reference/recommendation/author
    /// tools. API key read from `S2_API_KEY` (optional; absent = lower
    /// rate limit).
    pub s2: Arc<semantic_scholar::S2Client>,

    /// Shared MinerU extractor handle used as the cloud fallback inside
    /// `extractor`, retained here so credentials can be updated live.
    pub mineru: Arc<crate::mineru::MineruExtractor>,
    /// Full-text extraction chain (PDF: Zotero SDT → MinerU; HTML/TXT: built-in).
    ///
    /// Shared so every upload, re-extract, and sweep in the process uses
    /// one MinerU client (one `MINERU_API_KEY` warning, one connection
    /// pool). See [`crate::extraction`].
    pub extractor: Arc<dyn TextExtractor>,
    /// Caps concurrent background extractions (cloud quota + CPU).
    pub extraction_permits: Arc<Semaphore>,
}

impl BibShared {
    /// Open (or create) the bibliography DB at `path`, pair it with a
    /// gateway pre-loaded with all built-in literature sources, and
    /// allocate the shared HTTP clients. **All resources are opened
    /// exactly once here**; subsequent `Clone`s share the same handles.
    ///
    /// Accepts anything that can be referenced as a path (`&str`,
    /// `String`, `PathBuf`, `&Path`) for caller ergonomics.
    /// Open (or create) the bibliography DB at `path` and pair it with
    /// a gateway pre-loaded with all built-in literature sources. Uses
    /// the default [`BibHttpOptions`](crate::BibHttpOptions) for the
    /// shared HTTP client. Use [`open_with`](Self::open_with) when you
    /// need custom timeouts, proxy, or user agent.
    pub async fn open(path: impl AsRef<std::path::Path>) -> Result<Self> {
        Self::open_with(path, crate::BibHttpOptions::default()).await
    }

    /// Open (or create) the bibliography DB at `path` and pair it with
    /// a gateway pre-loaded with all built-in literature sources. The
    /// `http_opts` configure the shared `reqwest::Client` (user agent,
    /// timeouts, proxy, TLS). All resources are opened **exactly once
    /// here**; subsequent `Clone`s share the same handles.
    pub async fn open_with(
        path: impl AsRef<std::path::Path>,
        http_opts: crate::BibHttpOptions,
    ) -> Result<Self> {
        Self::open_with_storage(path, http_opts, None, None).await
    }

    /// Open with explicit file stores.
    ///
    /// `workspace` is the directory holding each project's manuscripts (under
    /// `manuscripts/`); without it they fall back to a `manuscripts-vfs`
    /// directory next to the database. `files` serves the stored original
    /// files addressed by `bib.db` rows (see [`LiteratureFiles`]).
    pub async fn open_with_storage(
        path: impl AsRef<std::path::Path>,
        http_opts: crate::BibHttpOptions,
        workspace: Option<Arc<LocalStore>>,
        files: Option<Arc<LiteratureFiles>>,
    ) -> Result<Self> {
        let bib = Arc::new(BibBase::open(path.as_ref().to_string_lossy().as_ref()).await?);
        let manuscripts = Arc::new(if let Some(storage) = workspace.as_ref() {
            ManuscriptStore::from_storage(storage.clone(), "/manuscripts")
                .map_err(|e| crate::Error::Unknown(e.to_string()))?
        } else if path.as_ref() == std::path::Path::new(":memory:") {
            manuscript_core::ManuscriptStore::open_in_memory()
                .await
                .map_err(|e| crate::Error::Unknown(e.to_string()))?
        } else {
            let root = path
                .as_ref()
                .parent()
                .unwrap_or_else(|| std::path::Path::new("."));
            manuscript_core::ManuscriptStore::open(root.join("manuscripts-vfs").to_string_lossy())
                .await
                .map_err(|e| crate::Error::Unknown(e.to_string()))?
        });
        let rss = crate::rss::RssStore::open(path.as_ref().to_string_lossy().as_ref())
            .await
            .map_err(|error| crate::Error::Unknown(error.to_string()))?;
        let http = http_client_from(http_opts);
        // One configured client (user agent, timeouts, proxy, TLS) for
        // every source: without this the proxy and timeouts reached only
        // the sources that happened to use the bare client.
        let eutils = Arc::new(eutils::EutilsClient::from_env_with_client(
            http.as_ref().clone(),
        ));
        let arxiv = Arc::new(arxiv::ArxivClient::with_client(http.as_ref().clone()));
        let europe_pmc = Arc::new(europepmc::EuropePmcClient::with_client(
            http.as_ref().clone(),
        ));
        let openalex = openalex_client_from_env(http.as_ref().clone());
        let crossref = crossref_client_from_env(http.as_ref().clone());
        let s2 = s2_client_from_env(http.as_ref().clone());
        // `mut` is only consumed when the pubmed_local mirror prepends itself.
        #[cfg_attr(not(feature = "pubmed_local"), allow(unused_mut))]
        let mut gateway = LiteratureGateway::with_all_shared_clients(
            eutils.clone(),
            arxiv.clone(),
            http.clone(),
            openalex.clone(),
            crossref.clone(),
            s2.clone(),
        );
        // Local PubMed mirror: preferred (first) when present — fetches and
        // searches hit the 40M-article local copy instead of E-utilities.
        #[cfg(feature = "pubmed_local")]
        if let Some(db) = crate::pubmed_local::try_open_from_env() {
            gateway.prepend_source(Arc::new(crate::pubmed_local::LocalPubmedSource::new(db)));
        }
        let gateway = Arc::new(gateway);
        let mineru = Arc::new(crate::mineru::MineruExtractor::from_env(
            http.as_ref().clone(),
        ));
        let extractor = crate::extraction::default_extractor_with_mineru(mineru.clone());
        Ok(Self {
            manuscripts,
            rss,
            rss_scheduler: Default::default(),
            discovery_acquisitions: Default::default(),
            discovery_sessions: Default::default(),
            search_cancellations: Default::default(),
            bib,
            file_storage: files,
            gateway,
            eutils,
            arxiv,
            http,
            europe_pmc,
            openalex,
            crossref,
            s2,
            mineru,
            extractor,
            extraction_permits: Arc::new(Semaphore::new(
                crate::extraction::MAX_CONCURRENT_EXTRACTIONS,
            )),
        })
    }

    /// Open an in-memory shared bundle (useful for tests) with default
    /// HTTP options.
    pub async fn open_in_memory() -> Result<Self> {
        Self::open_in_memory_with(crate::BibHttpOptions::default()).await
    }

    /// Open an in-memory shared bundle (useful for tests) with custom
    /// HTTP options.
    pub async fn open_in_memory_with(http_opts: crate::BibHttpOptions) -> Result<Self> {
        let bib = Arc::new(BibBase::open_in_memory().await?);
        let manuscripts = Arc::new(
            manuscript_core::ManuscriptStore::open_in_memory()
                .await
                .map_err(|e| crate::Error::Unknown(e.to_string()))?,
        );
        let rss = crate::rss::RssStore::open(":memory:")
            .await
            .map_err(|error| crate::Error::Unknown(error.to_string()))?;
        let http = http_client_from(http_opts);
        // One configured client (user agent, timeouts, proxy, TLS) for
        // every source: without this the proxy and timeouts reached only
        // the sources that happened to use the bare client.
        let eutils = Arc::new(eutils::EutilsClient::from_env_with_client(
            http.as_ref().clone(),
        ));
        let arxiv = Arc::new(arxiv::ArxivClient::with_client(http.as_ref().clone()));
        let europe_pmc = Arc::new(europepmc::EuropePmcClient::with_client(
            http.as_ref().clone(),
        ));
        let openalex = openalex_client_from_env(http.as_ref().clone());
        let crossref = crossref_client_from_env(http.as_ref().clone());
        let s2 = s2_client_from_env(http.as_ref().clone());
        let gateway = Arc::new(LiteratureGateway::with_all_shared_clients(
            eutils.clone(),
            arxiv.clone(),
            http.clone(),
            openalex.clone(),
            crossref.clone(),
            s2.clone(),
        ));
        let mineru = Arc::new(crate::mineru::MineruExtractor::from_env(
            http.as_ref().clone(),
        ));
        let extractor = crate::extraction::default_extractor_with_mineru(mineru.clone());
        Ok(Self {
            manuscripts,
            rss,
            rss_scheduler: Default::default(),
            discovery_acquisitions: Default::default(),
            discovery_sessions: Default::default(),
            search_cancellations: Default::default(),
            bib,
            file_storage: None,
            gateway,
            eutils,
            arxiv,
            http,
            europe_pmc,
            openalex,
            crossref,
            s2,
            mineru,
            extractor,
            extraction_permits: Arc::new(Semaphore::new(
                crate::extraction::MAX_CONCURRENT_EXTRACTIONS,
            )),
        })
    }

    /// Update external API keys and polite-pool contacts across every shared
    /// literature client and the MinerU PDF extractor live without restart.
    pub fn apply_external_credentials(&self, creds: &ExternalResourceCredentials) {
        self.eutils.update_credentials(
            creds.pubmed_tool.as_deref(),
            creds.pubmed_email.as_deref(),
            creds.pubmed_api_key.as_deref(),
        );
        self.openalex.set_api_key(creds.openalex_api_key.as_deref());
        self.crossref.update_credentials(
            creds.crossref_mailto.as_deref(),
            creds.crossref_plus_api_token.as_deref(),
        );
        self.s2
            .set_api_key(creds.semantic_scholar_api_key.as_deref());
        self.mineru.update_credentials(
            creds.mineru_api_url.as_deref(),
            creds.mineru_api_key.as_deref(),
        );
    }

    /// Start one host-owned RSS scheduler. Clones share its handle; closing a
    /// GUI view does not stop background checks.
    pub async fn rss_service(&self) -> crate::rss::Result<crate::rss::RssScheduler> {
        self.rss_scheduler
            .get_or_try_init(|| async { Ok(crate::rss::RssScheduler::start(self.clone(), 2)) })
            .await
            .cloned()
    }

    /// Attach the store for original full-text documents and their derived
    /// files. The handle is normally the process-wide [`LiteratureFiles`]
    /// constructed by the runtime host.
    pub fn with_file_storage(mut self, file_storage: Arc<LiteratureFiles>) -> Self {
        self.file_storage = Some(file_storage);
        self
    }
}

impl std::fmt::Debug for BibShared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BibShared")
            .field("bib", &"Arc<BibBase>")
            .field("file_storage", &self.file_storage.is_some())
            .field("gateway", &"Arc<LiteratureGateway>")
            .field("eutils", &"Arc<EutilsClient>")
            .field("arxiv", &"Arc<ArxivClient>")
            .field("http", &"Arc<reqwest::Client>")
            .field("europe_pmc", &"Arc<EuropePmcClient>")
            .field("openalex", &"Arc<OpenAlexClient>")
            .field("crossref", &"Arc<CrossrefClient>")
            .field("s2", &"Arc<S2Client>")
            .field("extractor", &self.extractor.name())
            .field(
                "extraction_permits",
                &self.extraction_permits.available_permits(),
            )
            .finish()
    }
}
