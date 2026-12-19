//! Official ACP Registry client (`cdn.agentclientprotocol.com/registry/v1/latest/registry.json`).
//!
//! Mirrors Orca's `acp-registry-catalog.ts`: fetches the canonical community
//! registry JSON on demand, validates each agent entry independently (so one
//! malformed listing never hides the rest), caches for 1 hour, and falls back
//! to the last cached snapshot if offline.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::sync::Mutex;

use crate::adapter_version::AdapterRunner;
use crate::error::{AcpError, Result};
use crate::presets::resolve_executable;
use crate::runners::RunnerManager;
use crate::types::RegistryAgentEntry;

pub const OFFICIAL_ACP_REGISTRY_URL: &str =
    "https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json";

const CACHE_TTL: Duration = Duration::from_secs(3600);
const FETCH_TIMEOUT: Duration = Duration::from_secs(12);

struct RegistryCache {
    fetched_at: Instant,
    entries: Vec<RegistryAgentEntry>,
    native: Vec<RegistryAgentEntry>,
}

/// Cached client for the official Agent Client Protocol Registry.
pub struct AcpRegistryClient {
    url: String,
    http: reqwest::Client,
    cache: Mutex<Option<RegistryCache>>,
}

impl Default for AcpRegistryClient {
    fn default() -> Self {
        Self::new(OFFICIAL_ACP_REGISTRY_URL.to_string())
    }
}

impl AcpRegistryClient {
    pub fn new(url: String) -> Self {
        let http = reqwest::Client::builder()
            .timeout(FETCH_TIMEOUT)
            .user_agent(concat!("autonomics-acp/", env!("CARGO_PKG_VERSION")))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            url,
            http,
            cache: Mutex::new(None),
        }
    }

    /// Return registry entries, refreshing from CDN when the 1-hour cache is
    /// expired or `force_refresh` is true.
    pub async fn list(&self, force_refresh: bool) -> Result<Vec<RegistryAgentEntry>> {
        {
            let guard = self.cache.lock().await;
            if !force_refresh
                && let Some(cached) = guard.as_ref()
                && cached.fetched_at.elapsed() < CACHE_TTL
            {
                return Ok(cached.entries.clone());
            }
        }

        let fetched = self.fetch_remote().await;
        match fetched {
            Ok((entries, native)) => {
                let mut guard = self.cache.lock().await;
                *guard = Some(RegistryCache {
                    fetched_at: Instant::now(),
                    entries: entries.clone(),
                    native,
                });
                Ok(entries)
            }
            Err(err) => {
                let guard = self.cache.lock().await;
                if let Some(cached) = guard.as_ref() {
                    tracing::warn!(%err, "ACP registry refresh failed; serving stale cache");
                    return Ok(cached.entries.clone());
                }
                Err(err)
            }
        }
    }

    pub(crate) async fn native_entry(&self, id: &str, refresh: bool) -> Result<RegistryAgentEntry> {
        self.list(refresh).await?;
        let cache = self.cache.lock().await;
        let entries = &cache.as_ref().expect("catalog loaded").native;
        entries
            .iter()
            .find(|entry| entry.id == id)
            .or_else(|| entries.iter().find(|entry| entry.preset == id))
            .cloned()
            .ok_or_else(|| AcpError::NotFound("no native release listed for this harness".into()))
    }

    async fn fetch_remote(&self) -> Result<(Vec<RegistryAgentEntry>, Vec<RegistryAgentEntry>)> {
        let resp = self
            .http
            .get(&self.url)
            .send()
            .await
            .map_err(|e| AcpError::Process(format!("fetch ACP registry: {e}")))?
            .error_for_status()
            .map_err(|e| AcpError::Process(format!("ACP registry HTTP error: {e}")))?;
        let raw: Value = resp
            .json()
            .await
            .map_err(|e| AcpError::Protocol(format!("parse ACP registry JSON: {e}")))?;
        Ok((
            parse_registry_json(&raw),
            parse_distribution_catalog(&raw, true),
        ))
    }
}

/// Host target key used by the ACP Registry binary distribution map
/// (e.g. `linux-x86_64`, `darwin-aarch64`, `windows-x86_64`).
pub fn host_registry_target() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => "linux-x86_64",
        ("linux", "aarch64") => "linux-aarch64",
        ("macos", "aarch64") => "darwin-aarch64",
        ("macos", "x86_64") => "darwin-x86_64",
        ("windows", "x86_64") => "windows-x86_64",
        ("windows", "aarch64") => "windows-aarch64",
        _ => "unknown",
    }
}

/// Parse an ACP Registry JSON document into runnable agent entries.
pub fn parse_registry_json(doc: &Value) -> Vec<RegistryAgentEntry> {
    parse_distribution_catalog(doc, false)
}

fn parse_distribution_catalog(doc: &Value, native_only: bool) -> Vec<RegistryAgentEntry> {
    let Some(agents) = doc.get("agents").and_then(Value::as_array) else {
        return Vec::new();
    };
    let has_npx = resolve_executable("npx").is_some();
    let has_uvx = resolve_executable("uvx").is_some();
    let target = host_registry_target();

    let mut out = Vec::new();
    for item in agents {
        if let Some(entry) = parse_single_agent(item, target, has_npx, has_uvx, native_only) {
            out.push(entry);
        }
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

fn registry_preset(id: &str) -> &str {
    match id {
        "amp-acp" => "amp",
        "antigravity-acp" => "antigravity",
        "auggie" => "aug",
        "claude-acp" => "claude-code",
        "codex-acp" => "codex",
        "codebuddy-code" => "codebuddy",
        "factory-droid" => "droid",
        "github-copilot-cli" => "copilot",
        "grok-build" => "grok",
        "kimi-code" => "kimi",
        "muse-code" => "muse",
        "opencode-v2" => "opencode2",
        "pi-acp" => "pi",
        _ => id,
    }
}

fn parse_single_agent(
    item: &Value,
    target: &str,
    has_npx: bool,
    has_uvx: bool,
    native_only: bool,
) -> Option<RegistryAgentEntry> {
    let id = item.get("id")?.as_str()?.trim().to_string();
    if id.is_empty() {
        return None;
    }
    let preset = registry_preset(&id).to_owned();
    let name = item
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or(&id)
        .to_string();
    let version = item
        .get("version")
        .and_then(Value::as_str)
        .unwrap_or("latest")
        .to_string();
    let description = item
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let repository = item
        .get("repository")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let dist = item.get("distribution")?;
    let binaries = dist.get("binary").and_then(Value::as_object);
    let bin = binaries.and_then(|platforms| {
        (cfg!(target_env = "musl"))
            .then(|| platforms.get(&format!("{target}-musl")))
            .flatten()
            .or_else(|| platforms.get(target))
    });
    let has_native_release = bin.is_some();

    // Prefer npx / uvx for zero-install direct invocation when available, or
    // fall back to binary metadata for the host platform.
    if !native_only
        && let Some(npx) = dist.get("npx")
        && (has_npx || RunnerManager::supported(AdapterRunner::Npx) || dist.get("binary").is_none())
        && let Some(pkg) = npx.get("package").and_then(Value::as_str)
    {
        let mut args = vec!["-y".to_string(), pkg.to_string()];
        args.extend(string_array(npx.get("args")));
        let installable = crate::adapter_version::managed_adapter(None, "npx", &args).is_some()
            && (has_npx
                || crate::runners::RunnerManager::supported(
                    crate::adapter_version::AdapterRunner::Npx,
                ));
        return Some(RegistryAgentEntry {
            id,
            preset,
            name,
            version,
            description,
            repository,
            distribution: "npx".to_string(),
            command: Some("npx".to_string()),
            args,
            env: string_map(npx.get("env")),
            runnable: has_npx,
            archive_url: None,
            installable,
            has_native_release,
            binary_entrypoint: None,
            binary_artifact: None,
        });
    }

    if !native_only
        && let Some(uvx) = dist.get("uvx")
        && (has_uvx || RunnerManager::supported(AdapterRunner::Uvx) || dist.get("binary").is_none())
        && let Some(pkg) = uvx.get("package").and_then(Value::as_str)
    {
        // Registry uvx entries can spell an exact distribution using @.
        let spec = pkg
            .split_once('@')
            .filter(|(_, version)| crate::adapter_version::stable_version(version).is_some())
            .map_or_else(
                || pkg.to_owned(),
                |(name, version)| format!("{name}=={version}"),
            );
        let mut args = vec![spec];
        args.extend(string_array(uvx.get("args")));
        let installable = crate::adapter_version::managed_adapter(None, "uvx", &args).is_some()
            && (has_uvx
                || crate::runners::RunnerManager::supported(
                    crate::adapter_version::AdapterRunner::Uvx,
                ));
        return Some(RegistryAgentEntry {
            id,
            preset,
            name,
            version,
            description,
            repository,
            distribution: "uvx".to_string(),
            command: Some("uvx".to_string()),
            args,
            env: string_map(uvx.get("env")),
            runnable: has_uvx,
            archive_url: None,
            installable,
            has_native_release,
            binary_entrypoint: None,
            binary_artifact: None,
        });
    }

    if binaries.is_some() {
        if let Some(bin) = bin {
            let raw_cmd = bin.get("cmd").and_then(Value::as_str).unwrap_or_default();
            let base_cmd = raw_cmd
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or(raw_cmd)
                .trim_start_matches("./")
                .to_string();
            let runnable = !base_cmd.is_empty() && resolve_executable(&base_cmd).is_some();
            let artifact = crate::deployment::BinaryArtifact::from_registry(bin, raw_cmd);

            return Some(RegistryAgentEntry {
                id,
                preset,
                name,
                version,
                description,
                repository,
                distribution: "binary".to_string(),
                command: (!base_cmd.is_empty()).then_some(base_cmd),
                args: string_array(bin.get("args")),
                env: string_map(bin.get("env")),
                runnable,
                archive_url: bin
                    .get("archive")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned),
                installable: artifact.is_some(),
                has_native_release,
                binary_entrypoint: Some(raw_cmd.to_owned()),
                binary_artifact: artifact,
            });
        }
        return Some(RegistryAgentEntry {
            id,
            preset,
            name,
            version,
            description,
            repository,
            distribution: "binary".to_owned(),
            command: None,
            args: Vec::new(),
            env: Default::default(),
            runnable: false,
            archive_url: None,
            installable: false,
            has_native_release,
            binary_entrypoint: None,
            binary_artifact: None,
        });
    }

    None
}

fn string_array(val: Option<&Value>) -> Vec<String> {
    val.and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn string_map(val: Option<&Value>) -> BTreeMap<String, String> {
    val.and_then(Value::as_object)
        .map(|obj| {
            obj.iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_npx_uvx_and_binary_registry_entries() {
        let doc = json!({
            "agents": [
                {
                    "id": "codex-acp",
                    "name": "Codex",
                    "version": "2.14.1",
                    "description": "ACP adapter for Codex",
                    "repository": "https://github.com/agentclientprotocol/codex-acp",
                    "distribution": {
                        "npx": { "package": "@agentclientprotocol/codex-acp@2.14.1", "args": [] }
                    }
                },
                {
                    "id": "fast-agent",
                    "name": "fast-agent",
                    "version": "0.10.66",
                    "description": "Fast agent",
                    "distribution": {
                        "uvx": {
                            "package": "fast-agent-acp==0.10.66",
                            "args": ["-x"],
                            "env": { "FAST_AGENT_MODEL": "codexplan" }
                        }
                    }
                },
                {
                    "id": "goose",
                    "name": "goose",
                    "version": "1.63.0",
                    "description": "Goose agent",
                    "distribution": {
                        "binary": {
                            "linux-x86_64": {
                                "archive": "https://example.com/goose.tar.gz",
                                "cmd": "./goose",
                                "args": ["acp"]
                            }
                        }
                    }
                },
                {
                    "id": "",
                    "name": "Malformed entry skipped"
                }
            ]
        });
        let entries = parse_registry_json(&doc);
        assert_eq!(entries.len(), 3);
        let codex = entries.iter().find(|e| e.id == "codex-acp").unwrap();
        assert_eq!(codex.distribution, "npx");
        assert_eq!(codex.command.as_deref(), Some("npx"));
        assert_eq!(
            codex.args,
            vec!["-y", "@agentclientprotocol/codex-acp@2.14.1"]
        );

        let fast = entries.iter().find(|e| e.id == "fast-agent").unwrap();
        assert_eq!(fast.distribution, "uvx");
        assert_eq!(
            fast.env.get("FAST_AGENT_MODEL").map(String::as_str),
            Some("codexplan")
        );

        let goose = entries.iter().find(|e| e.id == "goose").unwrap();
        assert_eq!(goose.distribution, "binary");
        assert_eq!(goose.command.as_deref(), Some("goose"));
        assert_eq!(goose.args, vec!["acp"]);
    }
}
