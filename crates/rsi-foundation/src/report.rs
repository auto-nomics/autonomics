use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::Result;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateStatus {
    Pass,
    Fail,
    Blocked,
    NotApplicable,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GateResult {
    pub name: String,
    pub status: GateStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl GateResult {
    pub fn pass(name: &str) -> Self {
        Self {
            name: name.to_string(),
            status: GateStatus::Pass,
            reason: None,
        }
    }

    pub fn fail(name: &str, reason: impl Into<String>) -> Self {
        Self {
            name: name.to_string(),
            status: GateStatus::Fail,
            reason: Some(reason.into()),
        }
    }

    pub fn blocked(name: &str, reason: impl Into<String>) -> Self {
        Self {
            name: name.to_string(),
            status: GateStatus::Blocked,
            reason: Some(reason.into()),
        }
    }
}

/// Number the next report without overwriting a previous attempt.
pub fn next_validation_attempt(reports_dir: &Path) -> Result<u32> {
    let entries = match std::fs::read_dir(reports_dir) {
        Ok(entries) => entries,
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => return Ok(1),
        Err(source) => return Err(source.into()),
    };
    let mut attempt = 0;
    for entry in entries {
        let name = entry?.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if let Some(value) = name
            .strip_prefix("attempt-")
            .and_then(|value| value.strip_suffix(".json"))
            .and_then(|value| value.parse::<u32>().ok())
        {
            attempt = attempt.max(value);
        }
    }
    Ok(attempt + 1)
}
