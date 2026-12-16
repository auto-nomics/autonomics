//! Freehand CLI model & reasoning-effort discovery and session reconfiguration.
//!
//! `freehand acp` implements the minimal ACP v1 core (`initialize`, `session/new`,
//! `session/load`, `session/prompt`, `session/cancel`) without advertising
//! `models` / `configOptions` or implementing `session/set_model` /
//! `session/set_config_option`.
//!
//! To give Autonomics full model and reasoning-effort visibility and switching
//! for Freehand sessions:
//! - Available models are discovered by running the harness's own `freehand models`
//!   subcommand under the session's effective environment (honoring `FREEHAND_HOME`
//!   and any `--provider` override configured on the harness).
//! - The active model and reasoning effort are read from
//!   `$FREEHAND_HOME/sessions/<external_session_id>/config.json` (falling back to
//!   `$FREEHAND_HOME/config.json`).
//! - Switching model or reasoning effort atomically updates that session's
//!   `config.json` (including Freehand's `gateway_route` mapping when a gateway
//!   is configured), after which the caller reloads the conversation in place via
//!   ACP `session/load` on the running `freehand acp` process.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Map, Value, json};

use crate::error::{AcpError, Result};
use crate::presets::{extra_install_dirs_for_preset, resolve_executable_in_dirs};
use crate::types::{ConfigOption, ConfigOptionChoice, SessionModelInfo, SessionModelsState};

/// Timeout for invoking `freehand models`.
const MODELS_PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// Reasoning effort levels accepted by Freehand (`--effort` / `config.json`).
const FREEHAND_EFFORTS: &[(&str, &str)] = &[
    ("none", "Off"),
    ("low", "Low"),
    ("medium", "Medium"),
    ("high", "High"),
    ("xhigh", "Extra High"),
    ("max", "Max"),
];

/// Resolve `$FREEHAND_HOME`, defaulting to `<home_dir>/.freehand`.
pub fn resolve_freehand_home(home_dir: &Path, env: &BTreeMap<String, String>) -> PathBuf {
    env.get("FREEHAND_HOME")
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir.join(".freehand"))
}

/// Validate a Freehand external session ID before using it as a path segment.
fn is_valid_session_id(session_id: &str) -> bool {
    !session_id.is_empty()
        && !session_id.contains(['/', '\\', '\0'])
        && session_id != "."
        && session_id != ".."
}

/// Path to `$FREEHAND_HOME/sessions/<external_session_id>/config.json`.
pub fn session_config_path(freehand_home: &Path, external_session_id: &str) -> Option<PathBuf> {
    is_valid_session_id(external_session_id).then(|| {
        freehand_home
            .join("sessions")
            .join(external_session_id)
            .join("config.json")
    })
}

/// Parse stdout of `freehand models`.
///
/// Freehand prints one model per line as either:
/// - `<slug>`
/// - `<slug>  (<Display Name>)`
pub fn parse_models_output(stdout: &str) -> Vec<SessionModelInfo> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for raw_line in stdout.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let (slug, name) = if let Some(stripped) = line.strip_suffix(')')
            && let Some((left, right)) = stripped.rsplit_once("  (")
        {
            let slug = left.trim();
            let display = right.trim();
            if slug.is_empty() {
                continue;
            }
            (
                slug.to_string(),
                if display.is_empty() {
                    slug.to_string()
                } else {
                    display.to_string()
                },
            )
        } else {
            (line.to_string(), line.to_string())
        };
        if seen.insert(slug.clone()) {
            out.push(SessionModelInfo {
                model_id: slug,
                name,
                description: None,
            });
        }
    }
    out
}

/// Derive the `freehand models` CLI arguments from a harness's configured args.
///
/// Preserves wrapper prefixes such as `uvx --from freehand-ai freehand` and
/// forwards `--provider` to `freehand models`, while dropping session-only
/// flags (`--model`, `--effort`, `--api-base`, `--api-key-env`).
pub fn build_models_command_args(harness_args: &[String]) -> Vec<String> {
    let mut prefix = Vec::new();
    let mut provider: Option<String> = None;
    let mut i = 0;
    while i < harness_args.len() {
        let arg = harness_args[i].as_str();
        if arg == "acp" {
            break;
        }
        if arg == "--provider" {
            if let Some(val) = harness_args.get(i + 1) {
                provider = Some(val.clone());
                i += 2;
                continue;
            }
        } else if let Some(val) = arg.strip_prefix("--provider=") {
            if !val.is_empty() {
                provider = Some(val.to_string());
            }
            i += 1;
            continue;
        } else if matches!(arg, "--model" | "--effort" | "--api-base" | "--api-key-env") {
            i += 2;
            continue;
        } else if arg.starts_with("--model=")
            || arg.starts_with("--effort=")
            || arg.starts_with("--api-base=")
            || arg.starts_with("--api-key-env=")
        {
            i += 1;
            continue;
        }
        prefix.push(harness_args[i].clone());
        i += 1;
    }

    prefix.push("models".to_string());
    if let Some(prov) = provider {
        prefix.push("--provider".to_string());
        prefix.push(prov);
    }
    prefix
}

/// Run `freehand models` under the session's effective environment and parse
/// the returned model list. Best-effort: returns an empty list on error or timeout.
pub async fn probe_freehand_models(
    command: &str,
    harness_args: &[String],
    cwd: &Path,
    env: &BTreeMap<String, String>,
) -> Vec<SessionModelInfo> {
    let extra_dirs = extra_install_dirs_for_preset(Some("freehand"));
    let Some(program) = resolve_executable_in_dirs(command, &extra_dirs) else {
        return Vec::new();
    };
    let args = build_models_command_args(harness_args);
    let work_dir = if cwd.is_dir() { cwd } else { Path::new(".") };

    let mut cmd = tokio::process::Command::new(&program);
    cmd.args(&args)
        .current_dir(work_dir)
        .env_clear()
        .envs(env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let output = match tokio::time::timeout(MODELS_PROBE_TIMEOUT, cmd.output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(err)) => {
            tracing::debug!(error = %err, "freehand models probe failed to spawn");
            return Vec::new();
        }
        Err(_) => {
            tracing::debug!("freehand models probe timed out");
            return Vec::new();
        }
    };

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        tracing::debug!(
            status = ?output.status.code(),
            stderr = %stderr.trim(),
            "freehand models returned non-zero exit status"
        );
        return Vec::new();
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_models_output(&stdout)
}

fn read_json_object(path: &Path) -> Option<Map<String, Value>> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str::<Value>(&text)
        .ok()?
        .as_object()
        .cloned()
}

/// Synthesize ACP `config_options` (`model`, `reasoning_effort`) and legacy
/// `SessionModelsState` for a running Freehand session.
pub async fn synthesize_session_options(
    command: &str,
    harness_args: &[String],
    cwd: &Path,
    env: &BTreeMap<String, String>,
    home_dir: &Path,
    external_session_id: &str,
) -> (Vec<ConfigOption>, Option<SessionModelsState>) {
    let freehand_home = resolve_freehand_home(home_dir, env);
    let session_cfg = session_config_path(&freehand_home, external_session_id)
        .and_then(|path| read_json_object(&path));
    let global_cfg = read_json_object(&freehand_home.join("config.json"));

    let cfg_str = |key: &str| -> Option<String> {
        session_cfg
            .as_ref()
            .and_then(|map| map.get(key))
            .or_else(|| global_cfg.as_ref().and_then(|map| map.get(key)))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|val| !val.is_empty())
            .map(ToOwned::to_owned)
    };

    let mut current_model = cfg_str("model").unwrap_or_default();
    let current_effort = cfg_str("reasoning_effort").unwrap_or_else(|| "medium".to_string());

    let mut available_models = probe_freehand_models(command, harness_args, cwd, env).await;

    // Include any per-model overrides defined in Freehand's config.json.
    for cfg in [session_cfg.as_ref(), global_cfg.as_ref()]
        .into_iter()
        .flatten()
    {
        if let Some(model_options) = cfg.get("model_options").and_then(Value::as_object) {
            for slug in model_options.keys() {
                if !slug.trim().is_empty() && !available_models.iter().any(|m| m.model_id == *slug)
                {
                    available_models.push(SessionModelInfo {
                        model_id: slug.clone(),
                        name: slug.clone(),
                        description: None,
                    });
                }
            }
        }
    }

    if current_model.is_empty()
        && let Some(first) = available_models.first()
    {
        current_model = first.model_id.clone();
    }

    if !current_model.is_empty() && !available_models.iter().any(|m| m.model_id == current_model) {
        available_models.insert(
            0,
            SessionModelInfo {
                model_id: current_model.clone(),
                name: current_model.clone(),
                description: None,
            },
        );
    }

    if available_models.is_empty() {
        return (Vec::new(), None);
    }

    let models_state = SessionModelsState {
        current_model_id: current_model.clone(),
        available_models: available_models.clone(),
    };

    let model_option = ConfigOption {
        id: "model".to_string(),
        name: "Model".to_string(),
        description: Some("Freehand session model".to_string()),
        category: Some("model".to_string()),
        current_value: current_model,
        options: available_models
            .into_iter()
            .map(|m| ConfigOptionChoice {
                value: m.model_id,
                name: m.name,
                description: m.description,
                group: None,
            })
            .collect(),
    };

    let mut effort_choices: Vec<ConfigOptionChoice> = FREEHAND_EFFORTS
        .iter()
        .map(|(value, label)| ConfigOptionChoice {
            value: (*value).to_string(),
            name: (*label).to_string(),
            description: None,
            group: None,
        })
        .collect();
    if !effort_choices.iter().any(|c| c.value == current_effort) {
        effort_choices.push(ConfigOptionChoice {
            value: current_effort.clone(),
            name: current_effort.clone(),
            description: None,
            group: None,
        });
    }

    let effort_option = ConfigOption {
        id: "reasoning_effort".to_string(),
        name: "Reasoning Effort".to_string(),
        description: Some("Freehand reasoning effort level".to_string()),
        category: Some("thought_level".to_string()),
        current_value: current_effort,
        options: effort_choices,
    };

    (vec![model_option, effort_option], Some(models_state))
}

/// Mirror Freehand's `session.gateway_route(model, gw)` when switching models
/// on a session routed through a gateway.
fn apply_gateway_route(cfg: &mut Map<String, Value>, model: &str) {
    let Some(gw) = cfg.get("gateway").and_then(Value::as_object).cloned() else {
        return;
    };
    let Some(api_base_raw) = gw.get("api_base").and_then(Value::as_str) else {
        return;
    };
    let base = api_base_raw.trim_end_matches('/');
    if base.is_empty() {
        return;
    }

    let (provider, api_base) = if model.contains("claude-") {
        let anthropic_base = gw
            .get("anthropic_api_base")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| base.strip_suffix("/v1").unwrap_or(base).to_string());
        ("anthropic", anthropic_base)
    } else if model.contains("gemini-") {
        ("openai-chat", base.to_string())
    } else {
        ("openai-responses", base.to_string())
    };

    cfg.insert("provider".to_string(), Value::String(provider.to_string()));
    cfg.insert("api_base".to_string(), Value::String(api_base));
    cfg.insert("auth".to_string(), Value::String("api_key".to_string()));
    if let Some(key_env) = gw.get("api_key_env") {
        cfg.insert("api_key_env".to_string(), key_env.clone());
    }
    if let Some(accounts) = gw.get("accounts") {
        cfg.insert("accounts".to_string(), accounts.clone());
    }
}

/// Atomically update `model` or `reasoning_effort` in a Freehand session's
/// `config.json` so a subsequent `session/load` applies the new setting.
pub fn update_session_config(
    freehand_home: &Path,
    external_session_id: &str,
    key: &str,
    value: &str,
) -> Result<()> {
    if !matches!(key, "model" | "reasoning_effort") {
        return Err(AcpError::InvalidConfig(format!(
            "unsupported Freehand config option `{key}`"
        )));
    }
    let value = value.trim();
    if value.is_empty() {
        return Err(AcpError::InvalidConfig(format!(
            "Freehand `{key}` value must not be empty"
        )));
    }
    if key == "reasoning_effort" && !FREEHAND_EFFORTS.iter().any(|(level, _)| *level == value) {
        return Err(AcpError::InvalidConfig(format!(
            "unsupported Freehand reasoning effort `{value}`"
        )));
    }
    let path = session_config_path(freehand_home, external_session_id).ok_or_else(|| {
        AcpError::InvalidConfig(format!(
            "invalid Freehand session id `{external_session_id}`"
        ))
    })?;
    let mut cfg = read_json_object(&path).ok_or_else(|| {
        AcpError::Storage(format!(
            "Freehand session config not found or unreadable: {}",
            path.display()
        ))
    })?;

    cfg.insert(key.to_string(), Value::String(value.to_string()));
    if key == "model" {
        apply_gateway_route(&mut cfg, value);
        if let Some(overrides) = cfg
            .get("model_options")
            .and_then(Value::as_object)
            .and_then(|opts| opts.get(value))
            .and_then(Value::as_object)
            .cloned()
        {
            for opt_key in [
                "context_window",
                "max_output_tokens",
                "reasoning_effort",
                "request_extra",
                "service_tier",
            ] {
                if let Some(v) = overrides.get(opt_key)
                    && !v.is_null()
                {
                    cfg.insert(opt_key.to_string(), v.clone());
                }
            }
        }
    }

    let serialized = serde_json::to_string_pretty(&json!(cfg))
        .map_err(|err| AcpError::Storage(format!("serialize Freehand session config: {err}")))?;
    let parent = path
        .parent()
        .ok_or_else(|| AcpError::Storage("Freehand session config missing parent dir".into()))?;
    let tmp_path = parent.join(format!(".config.json.tmp-{}", uuid::Uuid::new_v4()));
    std::fs::write(&tmp_path, format!("{serialized}\n")).map_err(|err| {
        AcpError::Storage(format!(
            "write temp Freehand session config {}: {err}",
            tmp_path.display()
        ))
    })?;
    if let Err(err) = std::fs::rename(&tmp_path, &path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(AcpError::Storage(format!(
            "replace Freehand session config {}: {err}",
            path.display()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_freehand_models_stdout() {
        let raw = "\n\
glm-5.4\n\
claude-sonnet-4-6  (Claude Sonnet 4.6)\n\
glm-5.4\n\
gpt-6-astra  (GPT-6 Astra (Preview))\n";
        let models = parse_models_output(raw);
        assert_eq!(models.len(), 3);
        assert_eq!(models[0].model_id, "glm-5.4");
        assert_eq!(models[0].name, "glm-5.4");
        assert_eq!(models[1].model_id, "claude-sonnet-4-6");
        assert_eq!(models[1].name, "Claude Sonnet 4.6");
        assert_eq!(models[2].model_id, "gpt-6-astra");
        assert_eq!(models[2].name, "GPT-6 Astra (Preview)");
    }

    #[test]
    fn builds_models_args_for_native_and_uvx_invocations() {
        assert_eq!(build_models_command_args(&["acp".into()]), vec!["models"]);
        assert_eq!(
            build_models_command_args(&[
                "--from".into(),
                "freehand-ai".into(),
                "freehand".into(),
                "acp".into(),
            ]),
            vec!["--from", "freehand-ai", "freehand", "models"]
        );
        assert_eq!(
            build_models_command_args(&[
                "--model".into(),
                "glm-5.4".into(),
                "--effort=high".into(),
                "--provider".into(),
                "anthropic".into(),
                "acp".into(),
            ]),
            vec!["models", "--provider", "anthropic"]
        );
    }

    #[test]
    fn updates_session_config_atomically_and_routes_gateway_models() {
        let dir = tempfile::tempdir().unwrap();
        let sess_dir = dir.path().join("sessions").join("20261216-200000-abc123");
        std::fs::create_dir_all(&sess_dir).unwrap();
        std::fs::write(
            sess_dir.join("config.json"),
            serde_json::to_string_pretty(&json!({
                "provider": "openai-responses",
                "model": "gpt-6-astra",
                "reasoning_effort": "medium",
                "workdir": "/tmp/repo",
                "gateway": {
                    "api_base": "http://127.0.0.1:4000/v1",
                    "api_key_env": "GW_KEY"
                }
            }))
            .unwrap(),
        )
        .unwrap();

        update_session_config(
            dir.path(),
            "20261216-200000-abc123",
            "model",
            "claude-sonnet-4-6",
        )
        .unwrap();
        let cfg = read_json_object(&sess_dir.join("config.json")).unwrap();
        assert_eq!(cfg["model"], "claude-sonnet-4-6");
        assert_eq!(cfg["provider"], "anthropic");
        assert_eq!(cfg["api_base"], "http://127.0.0.1:4000");

        update_session_config(
            dir.path(),
            "20261216-200000-abc123",
            "reasoning_effort",
            "high",
        )
        .unwrap();
        let cfg = read_json_object(&sess_dir.join("config.json")).unwrap();
        assert_eq!(cfg["reasoning_effort"], "high");

        assert!(
            update_session_config(dir.path(), "../escape", "model", "glm-5.4").is_err(),
            "path traversal session id must be rejected"
        );
    }
}
