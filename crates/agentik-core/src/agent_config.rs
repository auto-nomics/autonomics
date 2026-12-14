//! Unified agent template constants and per-agent persisted configuration.
//!
//! Every agent shares the same identity, system prompt, and full tool set.
//! Per-agent state that outlives a spawn (model preference, runtime
//! overrides) lives in [`AgentConfig`], persisted in the
//! `agents.config_json` column.

use serde::{Deserialize, Serialize};

use crate::storage::AgentRuntimeOverrides;

/// Short summary for the unified agent template.
pub const AGENT_DESCRIPTION: &str = "General-purpose assistant with access to all tool groups.";

/// System-prompt identity shared by every agent.
pub const AGENT_IDENTITY: &str = "You are a general-purpose assistant with access to all available tool groups. Use the appropriate tools to carry out the user’s request, preserving existing data and respecting the permissions of each resource.";

/// Per-agent state persisted in the `agents.config_json` column.
///
/// Legacy rows written before the profile system was removed may contain a
/// `"kind"`, `"path"`, `"name"`, or capability flags; [`AgentConfig::from_json`]
/// ignores unknown fields and never fails.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentConfig {
    /// Preferred model in `"provider:model"` or `"group:<id>"` format, or
    /// `None` to use the global default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_model: Option<String>,
    /// Runtime settings layered on top of the daemon-wide defaults.
    #[serde(default)]
    pub runtime: AgentRuntimeOverrides,
}

impl AgentConfig {
    pub const fn new() -> Self {
        Self {
            preferred_model: None,
            runtime: AgentRuntimeOverrides {
                use_memory: None,
                generate_memory: None,
                reasoning_effort: None,
            },
        }
    }

    /// Tolerant parse of a persisted `config_json` value.
    ///
    /// Preserves `preferred_model` and `runtime` from both the current shape
    /// and legacy profile-carrying rows (`kind`, `path`, `name`, capability
    /// flags, timestamps). `null`, non-objects, and malformed fields degrade
    /// to defaults rather than failing.
    pub fn from_json(value: &serde_json::Value) -> Self {
        let Some(obj) = value.as_object() else {
            return Self::new();
        };

        let preferred_model = obj
            .get("preferred_model")
            .and_then(|v| v.as_str())
            .map(str::to_string);

        let runtime = obj
            .get("runtime")
            .and_then(|v| serde_json::from_value::<AgentRuntimeOverrides>(v.clone()).ok())
            .unwrap_or_default();

        Self {
            preferred_model,
            runtime,
        }
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::to_value(self).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_round_trips() {
        let config = AgentConfig {
            preferred_model: Some("openai:gpt-4o".into()),
            runtime: AgentRuntimeOverrides {
                use_memory: Some(false),
                generate_memory: Some(true),
                reasoning_effort: None,
            },
        };
        let restored = AgentConfig::from_json(&config.to_json());
        assert_eq!(restored, config);
    }

    #[test]
    fn serializes_without_kind_field() {
        let json = AgentConfig::new().to_json();
        assert_eq!(json, serde_json::json!({ "runtime": {} }));
        assert!(json.get("kind").is_none());
    }

    #[test]
    fn legacy_profile_rows_preserve_model_and_runtime_and_drop_kind() {
        let legacy_kind = serde_json::json!({
            "kind": "developer",
            "preferred_model": "anthropic:claude",
            "runtime": { "use_memory": true, "generate_memory": null }
        });
        let parsed = AgentConfig::from_json(&legacy_kind);
        assert_eq!(parsed.preferred_model.as_deref(), Some("anthropic:claude"));
        assert_eq!(parsed.runtime.use_memory, Some(true));
        assert_eq!(parsed.runtime.generate_memory, None);
        assert!(parsed.to_json().get("kind").is_none());

        let legacy_full = serde_json::json!({
            "id": "0b7ec0e8-6c86-4e0b-9d5a-3f7a4c1e2a11",
            "path": "developer",
            "name": "researcher",
            "description": "stale",
            "agent_identity": "stale",
            "system_prompt": null,
            "enable_bibliography": true,
            "preferred_model": "anthropic:claude",
            "runtime": { "use_memory": false },
            "created_at": 1,
            "updated_at": 2
        });
        let parsed = AgentConfig::from_json(&legacy_full);
        assert_eq!(parsed.preferred_model.as_deref(), Some("anthropic:claude"));
        assert_eq!(parsed.runtime.use_memory, Some(false));
    }

    #[test]
    fn degenerate_values_fall_back_to_defaults() {
        for value in [
            serde_json::Value::Null,
            serde_json::json!("researcher"),
            serde_json::json!(42),
            serde_json::json!({ "kind": "wizard", "runtime": "bad" }),
        ] {
            let parsed = AgentConfig::from_json(&value);
            assert_eq!(parsed, AgentConfig::new());
        }
    }
}
