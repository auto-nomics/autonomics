//! Version state for the npm adapters shipped by built-in ACP presets.

use serde::{Deserialize, Serialize};

use crate::types::HarnessConfig;

pub(crate) const CLAUDE_PACKAGE: &str = "@agentclientprotocol/claude-agent-acp";
pub(crate) const CODEX_PACKAGE: &str = "@agentclientprotocol/codex-acp";
pub(crate) const CLAUDE_VERSION: &str = "0.118.1";
pub(crate) const CODEX_VERSION: &str = "2.16.1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdapterVersionState {
    pub package: String,
    pub configured_version: Option<String>,
    pub revision: i64,
    pub previous_version: Option<String>,
    pub verification: Option<AdapterVerification>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AdapterVerification {
    Verified { reported_version: Option<String> },
    Failed { error: String },
}

pub(crate) fn builtin_adapter(preset: &str) -> Option<(&'static str, &'static str)> {
    match preset {
        "claude-code" => Some((CLAUDE_PACKAGE, CLAUDE_VERSION)),
        "codex" => Some((CODEX_PACKAGE, CODEX_VERSION)),
        _ => None,
    }
}

pub(crate) fn managed_adapter<'a>(
    preset: Option<&str>,
    command: &str,
    args: &'a [String],
) -> Option<(&'static str, Option<&'a str>)> {
    let (package, _) = builtin_adapter(preset?)?;
    let [flag, spec, ..] = args else {
        return None;
    };
    if command != "npx" || flag != "-y" {
        return None;
    }
    if spec == package {
        return Some((package, None));
    }
    let version = spec.strip_prefix(package)?.strip_prefix('@')?;
    stable_version(version)?;
    Some((package, Some(version)))
}

pub(crate) fn stable_version(version: &str) -> Option<[u64; 3]> {
    let mut parts = version.split('.');
    let mut numbers = [0; 3];
    for number in &mut numbers {
        let part = parts.next()?;
        if part.is_empty()
            || !part.bytes().all(|byte| byte.is_ascii_digit())
            || (part.starts_with('0') && part.len() > 1)
        {
            return None;
        }
        *number = part.parse().ok()?;
    }
    parts.next().is_none().then_some(numbers)
}

impl HarnessConfig {
    pub fn adapter_version(&self) -> Option<AdapterVersionState> {
        let (package, version) =
            managed_adapter(self.preset.as_deref(), &self.command, &self.args)?;
        Some(AdapterVersionState {
            package: package.to_owned(),
            configured_version: version.map(str::to_owned),
            revision: self.launch_revision,
            previous_version: self.previous_adapter_version.clone(),
            verification: self.adapter_verification.clone(),
        })
    }
}
