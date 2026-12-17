//! Muse usage (Orca `fetchMuseRateLimits`): the CLI's own
//! `muse usage --json`, from 1.4.13 on — the first release with it.

use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use serde_json::Value;

use super::{failed, ok, unavailable};
use crate::usage::credentials::{now_ms, program_available, run_command};
use crate::usage::types::{
    ProviderUsageSnapshot, RateLimitWindow, UsageFailureKind, UsageProviderId,
};

const USAGE_ARGS: [&str; 2] = ["usage", "--json"];
const USAGE_TIMEOUT: Duration = Duration::from_secs(6);
const HELP_TIMEOUT: Duration = Duration::from_secs(2);
const MIN_VERSION: [u64; 3] = [1, 4, 13];
const VERSION_FILE: &str = ".muse-version";
const NEEDS_UPDATE: &str =
    "Muse usage needs a newer Muse CLI with the `muse usage` command. Update Muse to show quota.";
const NOT_SIGNED_IN: &str =
    "Muse usage is unavailable. Sign in with `muse login`, then refresh usage.";

/// `(launcher identity, whether its help lists `usage`)`: the help probe
/// runs once per launcher build.
static LISTS_USAGE: Mutex<Option<(String, bool)>> = Mutex::new(None);

fn allowance_window(value: Option<&Value>, minutes: u32) -> Option<Option<RateLimitWindow>> {
    let value = value?;
    let used_percent = value.get("usedPercent").and_then(|v| v.as_f64())?;
    if !(0.0..=f64::MAX).contains(&used_percent) || !used_percent.is_finite() {
        return Some(None);
    }
    let resets_at = value
        .get("resetsAtMs")
        .and_then(|v| v.as_f64())
        .filter(|at| *at > 0.0)
        .map(|at| at as i64);
    Some(Some(RateLimitWindow {
        used_percent: used_percent.clamp(0.0, 100.0),
        window_minutes: minutes,
        resets_at,
        reset_description: None,
    }))
}

enum Reading {
    Allowance {
        session: Option<RateLimitWindow>,
        weekly: Option<RateLimitWindow>,
        tier: Option<String>,
    },
    /// `allowance` is `null`: the account has no subscription allowance.
    NoAllowance(String),
    /// Not a `muse usage --json` answer.
    Unrecognized,
}

/// The `muse usage --json` document.
fn read(stdout: &str) -> Reading {
    let Ok(value) = serde_json::from_str::<Value>(stdout.trim()) else {
        return Reading::Unrecognized;
    };
    if !value.is_object()
        || value.get("schemaVersion").and_then(Value::as_i64) != Some(1)
        || !value
            .as_object()
            .is_some_and(|object| object.contains_key("allowance"))
    {
        return Reading::Unrecognized;
    }
    let Some(allowance) = value.get("allowance") else {
        return Reading::Unrecognized;
    };
    if allowance.is_null() {
        return Reading::NoAllowance(
            value
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        );
    }
    if !allowance.is_object() {
        return Reading::Unrecognized;
    }
    let session = match allowance_window(allowance.get("window"), 300) {
        Some(Some(window)) => Some(window),
        Some(None) => return Reading::Unrecognized,
        None => None,
    };
    let weekly = match allowance_window(allowance.get("weekly"), 10080) {
        Some(Some(window)) => Some(window),
        Some(None) => return Reading::Unrecognized,
        None => None,
    };
    if session.is_none() && weekly.is_none() {
        return Reading::NoAllowance(
            value
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        );
    }
    Reading::Allowance {
        session,
        weekly,
        tier: allowance
            .get("tier")
            .and_then(Value::as_str)
            .filter(|tier| !tier.is_empty())
            .map(str::to_string),
    }
}

fn no_allowance(message: &str, failure_kind: UsageFailureKind, now: i64) -> ProviderUsageSnapshot {
    unavailable(UsageProviderId::Muse, now, message, failure_kind)
}

/// Turn a `muse usage --json` document into a reading.
pub(super) fn parse(stdout: &str) -> Option<ProviderUsageSnapshot> {
    let now = now_ms();
    Some(match read(stdout) {
        Reading::Allowance {
            session,
            weekly,
            tier,
        } => {
            let mut snapshot = ok(UsageProviderId::Muse, now);
            snapshot.session = session;
            snapshot.weekly = weekly;
            snapshot.plan_type = tier;
            snapshot.metadata.source = Some("cli".into());
            snapshot.metadata.last_successful_source = Some("cli".into());
            snapshot
        }
        Reading::NoAllowance(reason) => {
            let (message, failure_kind) = match reason.as_str() {
                "api_key" => (
                    "Muse usage is unavailable. Muse is signed in with an API key, not a subscription.",
                    UsageFailureKind::NoSubscription,
                ),
                "no_allowance" => (
                    "Muse usage is unavailable. This account has no Muse subscription allowance.",
                    UsageFailureKind::NoSubscription,
                ),
                _ => (
                    "Muse usage is unavailable. Muse did not report a subscription allowance.",
                    UsageFailureKind::UsageUnavailable,
                ),
            };
            no_allowance(message, failure_kind, now)
        }
        Reading::Unrecognized => return None,
    })
}

/// Whether `muse --help` lists a `usage` command under `Commands:`.
pub(super) fn help_lists_usage(help: &str) -> bool {
    let Some((_, rest)) = help.split_once("Commands:") else {
        return false;
    };
    // The indented block under `Commands:`, up to the next section.
    rest.lines()
        .take_while(|line| line.trim().is_empty() || line.starts_with(char::is_whitespace))
        .filter(|line| !line.trim().is_empty())
        .any(|line| {
            let command = line.trim_start();
            command == "usage"
                || command
                    .strip_prefix("usage")
                    .is_some_and(|rest| rest.starts_with("  "))
        })
}

/// The pinned build beside a launcher, as `.muse-version` names it:
/// `1.4.13` or `1.4.13-R5`.
fn read_version(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let text = text.trim();
    let (core, release) = text.split_once("-R").unwrap_or((text, ""));
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    let parts: Vec<&str> = core.split('.').collect();
    let release_ok = release.is_empty() || release.split('.').all(digits);
    (parts.len() == 3 && parts.iter().all(|part| digits(part)) && release_ok)
        .then(|| text.to_string())
}

fn version_at_least(version: &str, minimum: [u64; 3]) -> bool {
    let parts: Vec<u64> = version
        .split("-R")
        .next()
        .unwrap_or_default()
        .split('.')
        .map(|part| part.parse().unwrap_or(0))
        .collect();
    let found = [
        parts[0],
        *parts.get(1).unwrap_or(&0),
        *parts.get(2).unwrap_or(&0),
    ];
    found >= minimum
}

fn not_found(now: i64) -> ProviderUsageSnapshot {
    unavailable(
        UsageProviderId::Muse,
        now,
        "Muse usage is unavailable. The Muse CLI (`muse`) was not found on this machine.",
        UsageFailureKind::CliUnavailable,
    )
}

fn timed_out(now: i64) -> ProviderUsageSnapshot {
    failed(
        UsageProviderId::Muse,
        now,
        "Muse usage is unavailable. The Muse CLI did not answer in time.",
        UsageFailureKind::UsageUnavailable,
    )
}

pub(super) async fn fetch(_ctx: &super::FetchContext<'_>) -> ProviderUsageSnapshot {
    let now = now_ms();
    if !program_available("muse") {
        return not_found(now);
    }
    let env = [
        ("MUSE_NO_AUTO_UPDATE".to_string(), "1".to_string()),
        ("MUSE_LOGIN".to_string(), "0".to_string()),
        ("MUSE_LAUNCHER_INSTALL".to_string(), "0".to_string()),
    ];
    // A launcher beside a `.muse-version` runs a pinned `muse-bin-<v>`;
    // that build is asked directly.
    let launcher = program_path("muse");
    let real = launcher
        .as_deref()
        .and_then(|path| std::fs::canonicalize(path).ok())
        .unwrap_or_else(|| launcher.clone().unwrap_or_default());
    let mut program = "muse".to_string();
    let mut pinned_version: Option<String> = None;
    if let Some(dir) = real.parent() {
        let file = dir.join(VERSION_FILE);
        if let Some(version) = read_version(&file) {
            if !version_at_least(&version, MIN_VERSION) {
                return unavailable(
                    UsageProviderId::Muse,
                    now,
                    NEEDS_UPDATE,
                    UsageFailureKind::UsageUnavailable,
                );
            }
            let pinned = dir.join(format!("muse-bin-{version}"));
            if is_executable(&pinned) {
                program = pinned.display().to_string();
            }
            pinned_version = Some(version);
        } else {
            // Unversioned launcher: ask its help once.
            let key = real.display().to_string();
            let cached = LISTS_USAGE
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            let lists = match cached {
                Some((cached_key, lists)) if cached_key == key => lists,
                _ => {
                    let output = run_command(&program, &["--help"], &env, HELP_TIMEOUT).await;
                    let lists = output
                        .is_some_and(|output| output.success() && help_lists_usage(&output.stdout));
                    *LISTS_USAGE
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some((key, lists));
                    lists
                }
            };
            if !lists {
                return unavailable(
                    UsageProviderId::Muse,
                    now,
                    NEEDS_UPDATE,
                    UsageFailureKind::UsageUnavailable,
                );
            }
        }
    }
    let Some(output) = run_command(&program, &USAGE_ARGS, &env, USAGE_TIMEOUT).await else {
        return failed(
            UsageProviderId::Muse,
            now,
            "Muse usage is unavailable. The Muse CLI could not be started.",
            UsageFailureKind::CliUnavailable,
        );
    };
    if output.timed_out {
        return timed_out(now);
    }
    // A launcher that changed under us may have answered from another build.
    if let Some(version) = &pinned_version
        && real.parent().is_some_and(|dir| {
            read_version(&dir.join(VERSION_FILE)).as_deref() != Some(version.as_str())
        })
    {
        return failed(
            UsageProviderId::Muse,
            now,
            "Muse usage is unavailable. Muse updated during the refresh.",
            UsageFailureKind::UsageUnavailable,
        );
    }
    if !output.success() {
        let text = format!("{}\n{}", output.stdout, output.stderr).to_ascii_lowercase();
        let words: Vec<&str> = text.split_whitespace().collect();
        let signed_out = words
            .windows(3)
            .any(|w| w == ["not", "logged", "in"] || w == ["not", "signed", "in"]);
        return if signed_out {
            unavailable(
                UsageProviderId::Muse,
                now,
                NOT_SIGNED_IN,
                UsageFailureKind::MissingCredentials,
            )
        } else {
            failed(
                UsageProviderId::Muse,
                now,
                "Muse usage is unavailable. The Muse allowance request failed.",
                UsageFailureKind::Server,
            )
        };
    }
    parse(&output.stdout).unwrap_or_else(|| {
        failed(
            UsageProviderId::Muse,
            now,
            "Muse usage is unavailable. The Muse CLI returned an unrecognized usage response.",
            UsageFailureKind::Parse,
        )
    })
}

/// Where `program` is on this machine.
fn program_path(program: &str) -> Option<std::path::PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|dir| dir.join(program))
        .find(|candidate| is_executable(candidate))
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path)
            .map(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowance_windows_parse() {
        let stdout = serde_json::json!({
            "schemaVersion": 1,
            "allowance": {"tier": "pro", "window": {"usedPercent": 12.5, "resetsAtMs": 1900000000000i64},
                          "weekly": {"usedPercent": 40}}
        })
        .to_string();
        let snapshot = parse(&stdout).unwrap();
        assert_eq!(snapshot.plan_type.as_deref(), Some("pro"));
        assert_eq!(snapshot.session.as_ref().unwrap().window_minutes, 300);
        assert_eq!(
            snapshot.session.as_ref().unwrap().resets_at,
            Some(1_900_000_000_000)
        );
        assert_eq!(snapshot.weekly.as_ref().unwrap().used_percent, 40.0);
    }

    #[test]
    fn no_allowance_explains_why() {
        let stdout = r#"{"schemaVersion":1,"allowance":null,"reason":"api_key"}"#;
        let snapshot = parse(stdout).unwrap();
        assert_eq!(
            snapshot.status,
            crate::usage::types::UsageStatus::Unavailable
        );
        assert_eq!(
            snapshot.metadata.failure_kind,
            Some(UsageFailureKind::NoSubscription)
        );
        assert!(snapshot.error.unwrap().contains("API key"));
        assert!(parse(r#"{"schemaVersion":2,"allowance":{}}"#).is_none());
        assert!(parse("not json").is_none());
    }

    #[test]
    fn help_and_version_gates() {
        assert!(help_lists_usage(
            "Usage: muse\n\nCommands:\n  usage    Show quota\n  login    Sign in\n\nOptions:\n"
        ));
        assert!(!help_lists_usage(
            "Usage: muse\n\nCommands:\n  login    Sign in\n"
        ));
        assert!(!help_lists_usage("no commands here"));
        assert!(version_at_least("1.4.13", MIN_VERSION));
        assert!(!version_at_least("1.4.9", MIN_VERSION));
        assert!(!version_at_least("1.3.99", MIN_VERSION));
    }

    #[test]
    fn version_files_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".muse-version");
        std::fs::write(&file, " 1.4.13-R5\n").unwrap();
        assert_eq!(read_version(&file).as_deref(), Some("1.4.13-R5"));
        assert!(version_at_least("1.4.13-R5", MIN_VERSION));
        assert!(!version_at_least("1.4.12-R9", MIN_VERSION));
        std::fs::write(&file, "1.4.13\n").unwrap();
        assert_eq!(read_version(&file).as_deref(), Some("1.4.13"));
        std::fs::write(&file, "junk\n").unwrap();
        assert_eq!(read_version(&file), None);
    }
}
