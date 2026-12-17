//! Antigravity usage (Orca `fetchAntigravityRateLimits`): the CLI's own
//! `/usage` command, `agy -p /usage --output-format json`. It is asked only
//! from 1.1.11 on: earlier builds answer `/usage` as a prompt and spend
//! quota on it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::Value;

use super::{failed, ok, unavailable};
use crate::usage::credentials::{self as creds, now_ms, program_available, run_command};
use crate::usage::types::{
    ProviderUsageSnapshot, RateLimitBucket, RateLimitWindow, UsageFailureKind, UsageProviderId,
};

const USAGE_ARGS: [&str; 6] = [
    "-p",
    "/usage",
    "--output-format",
    "json",
    "--print-timeout",
    "20s",
];
const USAGE_TIMEOUT: Duration = Duration::from_secs(30);
const VERSION_TIMEOUT: Duration = Duration::from_secs(5);
const MIN_VERSION: [u64; 3] = [1, 1, 11];
const NOT_SIGNED_IN: &str =
    "Antigravity usage is not available. Sign in with `agy`, then refresh usage.";
const PROMPT_MESSAGE: &str = "Antigravity usage is not available. This version of the Antigravity CLI answers `/usage` as a prompt instead of a command, so Autonomics stopped asking rather than spend quota on it. Update `agy`.";
const SIGN_OUT_PHRASES: [&str; 11] = [
    "not logged into antigravity",
    "not logged in",
    "not signed in",
    "not authenticated",
    "not-authenticated",
    "unauthenticated",
    "run agy login",
    "please sign in",
    "please log in",
    "sign in to antigravity",
    "authentication required",
];

/// Set once the CLI has answered `/usage` with a conversation: no further
/// attempts for the life of the daemon.
static ANSWERED_AS_PROMPT: AtomicBool = AtomicBool::new(false);

fn non_empty(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

fn window_minutes(window: Option<&str>) -> Option<u32> {
    match window {
        Some("weekly") => Some(10080),
        Some("5h") => Some(300),
        _ => None,
    }
}

/// The window's stable short name, from the CLI's `window` key rather than
/// its wording: the label identifies the picked status-bar window.
fn window_label(window: Option<&str>) -> &str {
    match window {
        Some("weekly") => "weekly",
        Some("5h") => "5h",
        _ => "window",
    }
}

/// Remove ANSI color escapes a terminal-oriented CLI leaves in its output.
fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            match chars.next() {
                Some('[') => {
                    for c in chars.by_ref() {
                        if c.is_ascii_alphabetic() {
                            break;
                        }
                    }
                }
                Some(']') => {
                    for c in chars.by_ref() {
                        if c == '\u{7}' {
                            break;
                        }
                    }
                }
                _ => {}
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// The most-used bucket of a window, as that window's headline.
#[cfg(test)]
fn headline(buckets: &[RateLimitBucket], minutes: u32) -> Option<RateLimitWindow> {
    buckets
        .iter()
        .filter(|bucket| bucket.window_minutes == minutes)
        .map(|bucket| RateLimitWindow {
            used_percent: bucket.used_percent,
            window_minutes: bucket.window_minutes,
            resets_at: bucket.resets_at,
            reset_description: bucket.reset_description.clone(),
        })
        .max_by(|a, b| a.used_percent.total_cmp(&b.used_percent))
}

/// One quota `group` as buckets. A group with one bucket keeps only its
/// group name; one with several carries `"<group> · <window>"`. Every
/// bucket is listed: each account group has its own quota.
fn group_buckets(group: &Value) -> Vec<RateLimitBucket> {
    let Some(name) = non_empty(group.get("name")) else {
        return Vec::new();
    };
    let buckets = group
        .get("buckets")
        .and_then(Value::as_array)
        .map(|buckets| {
            buckets
                .iter()
                .filter(|bucket| {
                    bucket.is_object()
                        && bucket.get("disabled").and_then(Value::as_bool) != Some(true)
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    buckets
        .iter()
        .filter_map(|bucket| {
            let id = non_empty(bucket.get("id"))?;
            let remaining = bucket.get("remaining_fraction").and_then(Value::as_f64)?;
            if !remaining.is_finite() {
                return None;
            }
            let window = bucket.get("window").and_then(Value::as_str);
            let window_name = non_empty(bucket.get("name"));
            let label = if buckets.len() > 1 {
                format!("{name} \u{b7} {}", window_label(window))
            } else {
                name.clone()
            };
            Some(RateLimitBucket {
                id: Some(id),
                name: label,
                group: Some(name.clone()),
                window_name,
                used_percent: ((1.0 - remaining) * 100.0).round().clamp(0.0, 100.0),
                window_minutes: window_minutes(bucket.get("window").and_then(Value::as_str))
                    .unwrap_or(0),
                resets_at: bucket
                    .get("reset_time")
                    .and_then(creds::to_epoch_ms)
                    .filter(|at| *at > 0),
                reset_description: None,
            })
        })
        .collect()
}

/// The `/usage` JSON object, when the command answered as a command.
pub(super) fn parse(stdout: &str) -> Option<(Vec<RateLimitBucket>, Option<String>)> {
    for line in strip_ansi(stdout).lines() {
        let line = line.trim();
        if !line.starts_with('{') {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if non_empty(value.get("status")).as_deref() != Some("SUCCESS") {
            continue;
        }
        if value.pointer("/command/name").and_then(Value::as_str) != Some("usage") {
            continue;
        }
        let groups = value.pointer("/command/data/groups")?.as_array()?;
        let buckets: Vec<RateLimitBucket> = groups.iter().flat_map(group_buckets).collect();
        if !groups.is_empty() && buckets.is_empty() {
            continue;
        }
        return Some((
            buckets,
            non_empty(value.pointer("/command/data/description")),
        ));
    }
    None
}

/// Whether the CLI treated `/usage` as a prompt and started a conversation.
pub(super) fn answered_as_prompt(stdout: &str) -> bool {
    for line in strip_ansi(stdout).lines() {
        let line = line.trim();
        if !line.starts_with('{') {
            continue;
        }
        if let Ok(value) = serde_json::from_str::<Value>(line) {
            let turns = value.get("num_turns").and_then(Value::as_f64);
            if turns.is_some_and(|turns| turns > 0.0)
                || non_empty(value.get("conversation_id")).is_some()
            {
                return true;
            }
        }
    }
    false
}

/// Why the CLI did not answer, from its `AGY_ERROR:` line or its prose.
/// The bool says the account is signed out.
pub(super) fn failure(stdout: &str, stderr: &str) -> Option<(String, UsageFailureKind, bool)> {
    let text = format!("{}\n{stdout}\n{stderr}", strip_ansi(stdout));
    let text = strip_ansi(&text);
    for line in text.lines() {
        let Some((_, payload)) = line.split_once("AGY_ERROR:") else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<Value>(payload.trim()) else {
            continue;
        };
        let status = value
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_ascii_uppercase();
        let code = value.get("error_code").and_then(Value::as_i64);
        let kind = match (status.as_str(), code) {
            ("UNAUTHENTICATED", _) | (_, Some(401)) => {
                return Some((
                    NOT_SIGNED_IN.to_string(),
                    UsageFailureKind::MissingCredentials,
                    true,
                ));
            }
            ("PERMISSION_DENIED", _) | (_, Some(403)) => UsageFailureKind::NoSubscription,
            ("RESOURCE_EXHAUSTED", _) | (_, Some(429)) => UsageFailureKind::RateLimited,
            (_, Some(code)) if (500..600).contains(&code) => UsageFailureKind::Server,
            _ => continue,
        };
        return Some((
            "Antigravity usage is not available right now.".to_string(),
            kind,
            false,
        ));
    }
    if text.contains("Authentication required. Please visit the URL") {
        return Some((
            NOT_SIGNED_IN.to_string(),
            UsageFailureKind::MissingCredentials,
            true,
        ));
    }
    let lower = text.to_ascii_lowercase();
    SIGN_OUT_PHRASES
        .iter()
        .any(|phrase| lower.contains(phrase))
        .then(|| {
            (
                NOT_SIGNED_IN.to_string(),
                UsageFailureKind::MissingCredentials,
                true,
            )
        })
}

/// Whether `version` is at least `MIN_VERSION`.
pub(super) fn version_supported(version: &str) -> Option<bool> {
    // The first number on the line: `1.1.11`, `v2.0.1-beta`.
    let digits: String = version
        .trim()
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let mut parts = digits.split('.').map(|part| part.parse::<u64>().ok());
    let found = [
        parts.next()??,
        parts.next().unwrap_or(Some(0))?,
        parts.next().unwrap_or(Some(0))?,
    ];
    Some(found >= MIN_VERSION)
}

pub(super) async fn fetch(_ctx: &super::FetchContext<'_>) -> ProviderUsageSnapshot {
    let now = now_ms();
    if ANSWERED_AS_PROMPT.load(Ordering::Relaxed) {
        return unavailable(
            UsageProviderId::Antigravity,
            now,
            PROMPT_MESSAGE,
            UsageFailureKind::UsageUnavailable,
        );
    }
    if !program_available("agy") {
        return unavailable(
            UsageProviderId::Antigravity,
            now,
            "Antigravity usage is unavailable. The Antigravity CLI (`agy`) was not found on this machine.",
            UsageFailureKind::CliUnavailable,
        );
    }
    let credentials_dir = _ctx.env.home.join(".gemini").join("antigravity-cli");
    if !credentials_dir.is_dir() {
        return unavailable(
            UsageProviderId::Antigravity,
            now,
            NOT_SIGNED_IN,
            UsageFailureKind::MissingCredentials,
        );
    }
    let Some(version) = run_command("agy", &["--version"], &[], VERSION_TIMEOUT).await else {
        return unavailable(
            UsageProviderId::Antigravity,
            now,
            "Antigravity usage is unavailable because the agy CLI version could not be read. Update agy to 1.1.11 or newer.",
            UsageFailureKind::UsageUnavailable,
        );
    };
    if version.timed_out || !version.success() {
        return failed(
            UsageProviderId::Antigravity,
            now,
            "Antigravity usage is not available. The Antigravity CLI did not answer in time.",
            UsageFailureKind::UsageUnavailable,
        );
    }
    let reported = if version.stdout.trim().is_empty() {
        version.stderr.trim()
    } else {
        version.stdout.trim()
    };
    match version_supported(reported) {
        Some(true) => {}
        Some(false) => {
            return unavailable(
                UsageProviderId::Antigravity,
                now,
                format!(
                    "Antigravity usage needs agy {}.{}.{} or newer (found {reported}). Update the agy CLI to show quota in the status bar.",
                    MIN_VERSION[0], MIN_VERSION[1], MIN_VERSION[2]
                ),
                UsageFailureKind::UsageUnavailable,
            );
        }
        None => {
            return unavailable(
                UsageProviderId::Antigravity,
                now,
                "Antigravity usage is unavailable because the agy CLI version could not be read. Update agy to 1.1.11 or newer.",
                UsageFailureKind::UsageUnavailable,
            );
        }
    }

    let Some(output) = run_command(
        "agy",
        &USAGE_ARGS,
        &[(
            "AGY_CLI_DISABLE_AUTO_UPDATE".to_string(),
            "true".to_string(),
        )],
        USAGE_TIMEOUT,
    )
    .await
    else {
        return failed(
            UsageProviderId::Antigravity,
            now,
            "Antigravity usage is not available. The Antigravity CLI could not be started.",
            UsageFailureKind::CliUnavailable,
        );
    };
    let parsed = parse(&output.stdout);
    if parsed.is_none() && answered_as_prompt(&output.stdout) {
        ANSWERED_AS_PROMPT.store(true, Ordering::Relaxed);
        return unavailable(
            UsageProviderId::Antigravity,
            now,
            PROMPT_MESSAGE,
            UsageFailureKind::UsageUnavailable,
        );
    }
    if let Some((buckets, _description)) = parsed {
        if buckets.is_empty() {
            return unavailable(
                UsageProviderId::Antigravity,
                now,
                "Antigravity usage is not available. agy reported no quota for this account.",
                UsageFailureKind::UsageUnavailable,
            );
        }
        // Only the buckets: the account holds one quota per model group, so
        // the `session`/`weekly` headlines would repeat two of these rows.
        let mut snapshot = ok(UsageProviderId::Antigravity, now);
        snapshot.buckets = buckets;
        snapshot.metadata.source = Some("cli".into());
        snapshot.metadata.last_successful_source = Some("cli".into());
        snapshot.metadata.credential_source = Some("antigravity-cli".into());
        return snapshot;
    }
    if output.timed_out {
        return failed(
            UsageProviderId::Antigravity,
            now,
            "Antigravity usage is not available. The Antigravity CLI did not answer in time.",
            UsageFailureKind::UsageUnavailable,
        );
    }
    if let Some((message, kind, signed_out)) = failure(&output.stdout, &output.stderr) {
        let mut snapshot = if signed_out {
            unavailable(UsageProviderId::Antigravity, now, message, kind)
        } else {
            failed(UsageProviderId::Antigravity, now, message, kind)
        };
        if kind == UsageFailureKind::MissingCredentials
            && output.stderr.contains("Authentication required")
        {
            // A login URL was printed: not before the user signs in.
            snapshot.metadata.retry_at_ms = Some(i64::MAX);
        }
        return snapshot;
    }
    let exit = match output.code {
        Some(0) | None => String::new(),
        Some(code) => format!(" (exit {code})"),
    };
    let reported = strip_ansi(&output.stdout).lines().find_map(|line| {
        let line = line.trim();
        if !line.starts_with('{') {
            return None;
        }
        let value: Value = serde_json::from_str(line).ok()?;
        (value.get("status").and_then(Value::as_str) == Some("ERROR"))
            .then(|| {
                value
                    .get("error")
                    .and_then(Value::as_str)
                    .map(creds::redact)
            })
            .flatten()
    });
    failed(
        UsageProviderId::Antigravity,
        now,
        reported.map(|error| format!("Antigravity usage is not available. agy reported: {error}"))
            .unwrap_or_else(|| format!("Antigravity usage is not available. The Antigravity CLI did not report a quota{exit}.")),
        UsageFailureKind::Parse,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn reply() -> String {
        json!({
            "status": "SUCCESS",
            "command": {"name": "usage", "data": {"groups": [
                {"name": "Gemini 3 Pro", "buckets": [
                    {"id": "a", "remaining_fraction": 0.4, "window": "5h", "reset_time": "2030-03-17T10:00:00Z", "name": "limit"},
                    {"id": "b", "remaining_fraction": 0.9, "window": "weekly", "reset_time": "2030-03-21T10:00:00Z", "name": "limit"},
                    {"id": "c", "remaining_fraction": 0.5, "window": "5h", "disabled": true}
                ]},
                {"name": "Gemini 3 Flash", "buckets": [
                    {"id": "d", "remaining_fraction": 0.1, "window": "5h", "reset_time": "2030-03-17T10:00:00Z"}
                ]}
            ]}}
        })
        .to_string()
    }

    #[test]
    fn usage_groups_become_buckets_with_headlines() {
        let (buckets, _) = parse(&format!("noise\n{}\n", reply())).unwrap();
        assert_eq!(buckets.len(), 3, "disabled buckets are skipped");
        assert_eq!(buckets[0].name, "Gemini 3 Pro \u{b7} 5h");
        assert_eq!(buckets[1].name, "Gemini 3 Pro \u{b7} weekly");
        assert_eq!(buckets[0].used_percent, 60.0);
        assert_eq!(buckets[0].window_minutes, 300);
        assert_eq!(
            buckets[2].name, "Gemini 3 Flash",
            "a lone bucket needs no window name"
        );
        let now = now_ms();
        let mut snapshot = ok(UsageProviderId::Antigravity, now);
        snapshot.session = headline(&buckets, 300);
        snapshot.weekly = headline(&buckets, 10080);
        assert_eq!(snapshot.session.as_ref().unwrap().used_percent, 90.0);
        assert_eq!(snapshot.weekly.as_ref().unwrap().used_percent, 10.0);
        assert_eq!(
            snapshot.weekly.as_ref().unwrap().resets_at,
            Some(1_900_317_600_000)
        );
    }

    #[test]
    fn a_prompt_answer_is_recognized_and_stops_further_asking() {
        let conversation = json!({"status": "SUCCESS", "num_turns": 1}).to_string();
        assert!(parse(&conversation).is_none());
        assert!(answered_as_prompt(&conversation));
        assert!(answered_as_prompt(
            &json!({"conversation_id": "c1"}).to_string()
        ));
        assert!(!answered_as_prompt(&reply()));
    }

    #[test]
    fn errors_classify_by_status_code_and_prose() {
        let (message, kind, signed_out) = failure(
            "",
            "prefix AGY_ERROR: {\"status\":\"UNAUTHENTICATED\",\"error_code\":401}",
        )
        .unwrap();
        assert_eq!(kind, UsageFailureKind::MissingCredentials);
        assert!(signed_out);
        assert!(message.contains("Sign in with `agy`"));
        let (_, kind, _) =
            failure("", "AGY_ERROR: {\"status\":\"NONE\",\"error_code\":503}").unwrap();
        assert_eq!(kind, UsageFailureKind::Server);
        let (_, kind, signed_out) = failure("", "Please sign in to continue").unwrap();
        assert_eq!(kind, UsageFailureKind::MissingCredentials);
        assert!(signed_out);
        assert_eq!(failure("", "all good"), None);
    }

    #[test]
    fn versions_compare_numerically() {
        assert_eq!(version_supported("1.1.11"), Some(true));
        assert_eq!(version_supported("1.1.9"), Some(false));
        assert_eq!(version_supported("1.10.0-beta"), Some(true));
        assert_eq!(version_supported("agy version 2.0"), Some(true));
        assert_eq!(version_supported("unknown"), None);
    }
}
