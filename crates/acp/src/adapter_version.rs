//! Version state for ACP harnesses distributed as named npm and Python packages.

use serde::{Deserialize, Serialize};

use crate::types::HarnessConfig;

pub(crate) const CLAUDE_PACKAGE: &str = "@agentclientprotocol/claude-agent-acp";
pub(crate) const CODEX_PACKAGE: &str = "@agentclientprotocol/codex-acp";
pub(crate) const CLAUDE_VERSION: &str = "0.118.1";
pub(crate) const CODEX_VERSION: &str = "2.16.1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub enum AdapterRunner {
    Npx,
    Uvx,
}

impl AdapterRunner {
    pub(crate) fn command(self) -> &'static str {
        match self {
            Self::Npx => "npx",
            Self::Uvx => "uvx",
        }
    }

    pub(crate) fn from_command(command: &str) -> Option<Self> {
        match command {
            "npx" => Some(Self::Npx),
            "uvx" => Some(Self::Uvx),
            _ => None,
        }
    }

    pub(crate) fn separator(self) -> &'static str {
        match self {
            Self::Npx => "@",
            Self::Uvx => "==",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ManagedAdapter<'a> {
    pub(crate) runner: AdapterRunner,
    pub(crate) package: &'a str,
    pub(crate) version: Option<&'a str>,
    pub(crate) index: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct AdapterVersionState {
    pub package: String,
    pub runner: AdapterRunner,
    pub configured_version: Option<String>,
    pub revision: i64,
    pub previous_version: Option<String>,
    pub verification: Option<AdapterVerification>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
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
) -> Option<ManagedAdapter<'a>> {
    let (runner, index) = match (command, args) {
        ("npx", [flag, _, ..]) if flag == "-y" => (AdapterRunner::Npx, 1),
        ("uvx", [flag, _, _, ..]) if flag == "--from" => (AdapterRunner::Uvx, 1),
        ("uvx", [_, ..]) => (AdapterRunner::Uvx, 0),
        _ => return None,
    };
    let spec = &args[index];
    let (package, version) = match runner {
        AdapterRunner::Npx => {
            let start = usize::from(spec.starts_with('@'));
            match spec.get(start..)?.rfind('@') {
                Some(end) => (&spec[..start + end], Some(&spec[start + end + 1..])),
                None => (spec.as_str(), None),
            }
        }
        AdapterRunner::Uvx => spec
            .split_once("==")
            .map_or((spec.as_str(), None), |(package, version)| {
                (package, Some(version))
            }),
    };
    fn segment(name: &str) -> bool {
        name.len() <= 214
            && name
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    }
    let valid_name = match (runner, package.strip_prefix('@')) {
        (AdapterRunner::Npx, Some(scoped)) => scoped
            .split_once('/')
            .is_some_and(|(scope, name)| segment(scope) && segment(name)),
        _ => segment(package),
    };
    if !valid_name
        || version.is_some_and(|version| stable_version(version).is_none())
        || preset
            .and_then(builtin_adapter)
            .is_some_and(|(expected, _)| expected != package || runner != AdapterRunner::Npx)
    {
        return None;
    }
    Some(ManagedAdapter {
        runner,
        package,
        version,
        index,
    })
}

/// Parse an exact stable npm release into its numeric components.
pub fn stable_version(version: &str) -> Option<[u64; 3]> {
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
        let target = managed_adapter(self.preset.as_deref(), &self.command, &self.args)?;
        Some(AdapterVersionState {
            package: target.package.to_owned(),
            runner: target.runner,
            configured_version: target.version.map(str::to_owned),
            revision: self.launch_revision,
            previous_version: self.previous_adapter_version.clone(),
            verification: self.adapter_verification.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_runner_specs_preserve_their_package_slot() {
        let python = ["--from", "freehand-ai==1.2.3", "freehand", "acp"].map(str::to_owned);
        let python = managed_adapter(Some("freehand"), "uvx", &python).unwrap();
        assert_eq!(
            (python.runner, python.package, python.version, python.index),
            (AdapterRunner::Uvx, "freehand-ai", Some("1.2.3"), 1)
        );
        let npm = ["-y", "@google/gemini-cli", "--acp"].map(str::to_owned);
        let npm = managed_adapter(Some("gemini"), "npx", &npm).unwrap();
        assert_eq!(
            (npm.runner, npm.package, npm.version),
            (AdapterRunner::Npx, "@google/gemini-cli", None)
        );
        for spec in [
            "--package=example",
            "https://example.com/file",
            "@scope/pkg@latest",
            "../pkg",
            "a[b]",
        ] {
            assert!(managed_adapter(None, "npx", &["-y".into(), spec.into()]).is_none());
        }
    }
}
