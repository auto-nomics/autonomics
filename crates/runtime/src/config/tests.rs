use std::path::PathBuf;

use bib_base::BibHttpOptions;

use super::defaults::*;
use super::*;

static BIB_HTTP_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
static DATA_DIR_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn defaults() {
    // Guard against env-var pollution from parallel tests like
    // `env_data_dir_override` that set AUTONOMICS_DATA_DIR.
    let _guard = DATA_DIR_ENV_LOCK.lock().unwrap();
    let saved_data_dir = std::env::var_os(ENV_DATA_DIR);
    let saved_state_dir = std::env::var_os(ENV_STATE_DIR);
    // SAFETY: single-threaded within this test fn.
    unsafe {
        std::env::remove_var(ENV_DATA_DIR);
        std::env::remove_var(ENV_STATE_DIR);
    }

    let cfg = RuntimeConfig::default();
    assert_eq!(cfg.name, "default");
    // data_dir resolves to $HOME/.autonomics/data when HOME is set.
    let expected_data_dir = std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join(DEFAULT_DATA_DIR))
        .unwrap_or_else(|| PathBuf::from(DEFAULT_DATA_DIR));
    assert_eq!(cfg.data_dir, expected_data_dir);

    // state_dir resolves to $HOME/.autonomics when HOME is set.
    let expected_state_dir = std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join(DEFAULT_STATE_DIR))
        .unwrap_or_else(|| PathBuf::from(DEFAULT_STATE_DIR));
    assert_eq!(cfg.state_dir, expected_state_dir);
    assert_eq!(cfg.bib_db_path, expected_state_dir.join(DEFAULT_BIB_DB));
    assert_eq!(cfg.app_db_path, expected_state_dir.join(DEFAULT_APP_DB));
    assert_eq!(cfg.browser_download_dir, None);
    assert!(cfg.enable_bibliography);
    assert!(cfg.enable_opengwas);
    assert!(cfg.enable_opentargets);
    assert!(cfg.enable_gwascatalog);
    assert!(cfg.enable_chembl);
    assert!(cfg.enable_rcsb);
    assert!(cfg.enable_string);
    assert!(cfg.use_memory);
    assert!(cfg.generate_memory);
    // Remote Ollama embeddings are on by default.
    assert!(cfg.embedding.enabled);

    // Restore env vars.
    // SAFETY: single-threaded within this test fn.
    unsafe {
        if let Some(v) = saved_data_dir {
            std::env::set_var(ENV_DATA_DIR, v);
        }
        if let Some(v) = saved_state_dir {
            std::env::set_var(ENV_STATE_DIR, v);
        }
    }
}

#[test]
fn builder_overrides() {
    let cfg = RuntimeConfig::builder()
        .name("test-agent")
        .data_dir("/tmp/test-data")
        .state_dir("/tmp/test-state")
        .bib_db_path("/tmp/custom-bib.db")
        .app_db_path("/tmp/custom-app.db")
        .browser_download_dir("/tmp/browser-downloads")
        .opengwas_token("secret-token")
        .agent_identity("Custom agent")
        .system_prompt(Some("Custom prompt".to_string()))
        .enable_opengwas(false)
        .enable_rcsb(false)
        .use_memory(false)
        .generate_memory(true)
        .build();

    assert_eq!(cfg.name, "test-agent");
    assert_eq!(cfg.data_dir, PathBuf::from("/tmp/test-data"));
    assert_eq!(cfg.state_dir, PathBuf::from("/tmp/test-state"));
    assert_eq!(cfg.bib_db_path, PathBuf::from("/tmp/custom-bib.db"));
    assert_eq!(cfg.app_db_path, PathBuf::from("/tmp/custom-app.db"));
    assert_eq!(
        cfg.browser_download_dir,
        Some(PathBuf::from("/tmp/browser-downloads"))
    );
    assert_eq!(cfg.opengwas_token.as_deref(), Some("secret-token"));
    assert_eq!(cfg.agent_identity, "Custom agent");
    assert_eq!(cfg.system_prompt.as_deref(), Some("Custom prompt"));
    assert!(!cfg.enable_opengwas);
    // Flags not touched → still true
    assert!(cfg.enable_bibliography);
    assert!(cfg.enable_opentargets);
    assert!(cfg.enable_gwascatalog);
    assert!(cfg.enable_chembl);
    assert!(!cfg.enable_rcsb);
    assert!(cfg.enable_string);
    assert!(!cfg.use_memory);
    assert!(cfg.generate_memory);
}

#[test]
fn system_prompt_fallback() {
    let cfg = RuntimeConfig::default();
    assert!(cfg.system_prompt.is_none());
    assert!(cfg.system_prompt_or_default().contains("Core Competencies"));

    let cfg = RuntimeConfig::builder()
        .system_prompt(Some("short".to_string()))
        .build();
    assert_eq!(cfg.system_prompt_or_default(), "short");

    let cfg = RuntimeConfig::builder().build();
    assert!(
        cfg.system_prompt_or_default()
            .contains("Protein Association (STRING)")
    );
}

#[test]
fn unified_system_prompt_advertises_all_tool_groups() {
    let prompt = system_prompt();
    for expected in [
        "Core Competencies",
        "### Literature & Evidence",
        "literature_search",
        "OpenGWAS API",
        "Open Targets Platform",
        "GWAS Catalog (EBI)",
        "Drug & Bioactivity Data (ChEMBL)",
        "Structural Biology (RCSB PDB)",
        "Protein Association (STRING)",
        "Central Resource Downloads",
        "### Knowledge Base (Read)",
        "### Knowledge Base (Curation)",
        "wiki_search",
        "wiki_create",
        "wiki_attach_demo",
        "wiki_patch_demo",
        "wiki_restore_version",
        "### Workspace Filesystem",
        "Web Browsing",
        "browser_navigate",
        "browser_screenshot",
        "browser_evaluate",
        "browser_download",
        "browser_wait_for_download",
        "browser-downloads/",
        "## Guidelines",
    ] {
        assert!(prompt.contains(expected), "missing section `{expected}`");
    }
    assert!(!prompt.contains("Collaboration Boundary"));
    assert!(!prompt.contains("Researcher / Developer Collaboration"));
}

#[test]
fn env_data_dir_override() {
    let _guard = DATA_DIR_ENV_LOCK.lock().unwrap();
    // SAFETY: guarded by DATA_DIR_ENV_LOCK for tests that assert defaults.
    unsafe {
        std::env::set_var(ENV_DATA_DIR, "/tmp/env-data");
    }
    let cfg = RuntimeConfig::default();
    assert_eq!(cfg.data_dir, PathBuf::from("/tmp/env-data"));
    unsafe {
        std::env::remove_var(ENV_DATA_DIR);
    }
}

#[test]
fn builder_takes_precedence_over_env() {
    let _guard = DATA_DIR_ENV_LOCK.lock().unwrap();
    // SAFETY: guarded by DATA_DIR_ENV_LOCK for tests that assert defaults.
    unsafe {
        std::env::set_var(ENV_DATA_DIR, "/tmp/env-data");
    }
    let cfg = RuntimeConfig::builder()
        .data_dir("/tmp/explicit-data")
        .build();
    assert_eq!(cfg.data_dir, PathBuf::from("/tmp/explicit-data"));
    unsafe {
        std::env::remove_var(ENV_DATA_DIR);
    }
}

#[test]
fn bib_http_defaults_to_all_none() {
    let _guard = BIB_HTTP_ENV_LOCK.lock().unwrap();
    let cfg = RuntimeConfig::default();
    assert!(cfg.bib_http.user_agent.is_none());
    assert!(cfg.bib_http.connect_timeout.is_none());
    assert!(cfg.bib_http.request_timeout.is_none());
    assert!(cfg.bib_http.proxy_url.is_none());
    assert!(cfg.bib_http.accept_invalid_certs.is_none());
}

#[test]
fn downloader_builder_overrides_deny_by_default() {
    let mut downloader = resource_downloader::DownloaderConfig::default();
    downloader.policy = resource_downloader::DownloadPolicy::allow_https("example.com", "/data/");
    let cfg = RuntimeConfig::builder()
        .downloader(downloader.clone())
        .build();
    assert_eq!(cfg.downloader, downloader);
    assert!(RuntimeConfig::default().downloader.policy.allow.is_empty());
}

#[test]
fn bib_http_builder_overrides() {
    let opts = BibHttpOptions {
        user_agent: Some("autonomics-test/0.1".into()),
        connect_timeout: Some(std::time::Duration::from_secs(3)),
        request_timeout: Some(std::time::Duration::from_secs(20)),
        proxy_url: Some("http://proxy.test:3128".into()),
        accept_invalid_certs: Some(false),
    };
    let cfg = RuntimeConfig::builder().bib_http(opts.clone()).build();
    assert_eq!(cfg.bib_http, opts);
}

#[test]
fn bib_http_env_user_agent_override() {
    let _guard = BIB_HTTP_ENV_LOCK.lock().unwrap();
    unsafe {
        std::env::set_var(ENV_HTTP_USER_AGENT, "from-env");
    }
    let cfg = RuntimeConfig::default();
    assert_eq!(cfg.bib_http.user_agent.as_deref(), Some("from-env"));
    unsafe {
        std::env::remove_var(ENV_HTTP_USER_AGENT);
    }
}

/// `config.db` sits between the environment and the built-in defaults.
#[test]
fn stored_sections_apply_when_nothing_overrides_them() {
    let _guard = BIB_HTTP_ENV_LOCK.lock().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("config.db");
    autonomics_config::ConfigStore::open(&db)
        .unwrap()
        .set_field(
            "runtime.http",
            "proxy_url",
            serde_json::json!("http://stored:1"),
        )
        .unwrap();
    autonomics_config::ConfigStore::open(&db)
        .unwrap()
        .set_field("runtime.agent", "tool_images", serde_json::json!("never"))
        .unwrap();
    autonomics_config::ConfigStore::open(&db)
        .unwrap()
        .set_field(
            "runtime.gateway",
            "bind_addr",
            serde_json::json!("127.0.0.1:9999"),
        )
        .unwrap();
    let cfg = RuntimeConfig::builder().app_db_path(db).build();
    assert_eq!(cfg.bib_http.proxy_url.as_deref(), Some("http://stored:1"));
    assert_eq!(cfg.tool_images, "never");
    assert_eq!(cfg.gateway.bind_addr, "127.0.0.1:9999");
    // A field neither the environment nor the database sets stays unset,
    // so the client builder's own default still applies.
    assert!(cfg.bib_http.user_agent.is_none());
    assert!(cfg.bib_http.connect_timeout.is_none());
    assert_eq!(
        cfg.agent_idle_ttl,
        Some(std::time::Duration::from_secs(900))
    );
}

#[test]
fn environment_and_builder_win_over_the_stored_value() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("config.db");
    let store = autonomics_config::ConfigStore::open(&db).unwrap();
    store
        .set_field(
            "runtime.http",
            "proxy_url",
            serde_json::json!("http://stored:1"),
        )
        .unwrap();
    let _guard = BIB_HTTP_ENV_LOCK.lock().unwrap();
    unsafe {
        std::env::set_var(ENV_HTTP_PROXY, "http://env:2");
    }
    let cfg = RuntimeConfig::builder().app_db_path(db.clone()).build();
    assert_eq!(cfg.bib_http.proxy_url.as_deref(), Some("http://env:2"));
    unsafe {
        std::env::remove_var(ENV_HTTP_PROXY);
    }
    let explicit = RuntimeConfig::builder()
        .app_db_path(db)
        .bib_http(BibHttpOptions {
            proxy_url: Some("http://builder:3".into()),
            ..BibHttpOptions::default()
        })
        .build();
    assert_eq!(
        explicit.bib_http.proxy_url.as_deref(),
        Some("http://builder:3")
    );
}

#[test]
fn a_stored_idle_ttl_of_zero_disables_passivation() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("config.db");
    autonomics_config::ConfigStore::open(&db)
        .unwrap()
        .set_field("runtime.agent", "idle_ttl_secs", serde_json::json!(0))
        .unwrap();
    assert_eq!(
        RuntimeConfig::builder()
            .app_db_path(db)
            .build()
            .agent_idle_ttl,
        None
    );
}

#[test]
fn a_missing_database_leaves_everything_at_env_and_defaults() {
    let cfg = RuntimeConfig::builder()
        .app_db_path(
            tempfile::tempdir()
                .unwrap()
                .path()
                .join("not-created-yet.db"),
        )
        .build();
    assert_eq!(cfg.tool_images, "auto");
    assert_eq!(cfg.gateway.bind_addr, "127.0.0.1:8765");
    assert!(cfg.bib_http.proxy_url.is_none());
}

#[test]
fn a_database_without_its_key_is_reported_and_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("config.db");
    autonomics_config::ConfigStore::open(&db)
        .unwrap()
        .set_field(
            "runtime.oauth",
            "gemini_client_secret",
            serde_json::json!("s"),
        )
        .unwrap();
    std::fs::remove_file(dir.path().join("config.key")).unwrap();
    // The setting layer degrades to defaults; the model store is what
    // refuses such a database outright.
    let cfg = RuntimeConfig::builder().app_db_path(db.clone()).build();
    assert!(cfg.oauth.gemini_client_secret.is_none());
    assert!(crate::model_bootstrap::SqliteModelStorage::open(&db).is_err());
}
