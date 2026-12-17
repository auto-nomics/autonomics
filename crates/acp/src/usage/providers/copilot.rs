//! GitHub Copilot usage (Orca `fetchCopilotRateLimits`): `gh api
//! /copilot_internal/user` for the account the Copilot CLI is signed in as,
//! falling back to the quota snapshot the CLI cached locally.

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::{FetchContext, failed, text, unavailable};
use crate::jsonc::parse_jsonc;
use crate::usage::credentials::{
    self as creds, now_ms, program_available, run_command, to_epoch_ms,
};
use crate::usage::types::{
    ProviderUsageSnapshot, RateLimitBucket, UsageFailureKind, UsageProviderId, UsageStatus,
};

const GH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(8);
const MONTH_MINUTES: u32 = 43200;
/// A cached snapshot older than this is not shown.
const CACHE_MAX_AGE_MS: i64 = 7 * 24 * 3600 * 1000;
const NOT_SIGNED_IN: &str = "No GitHub Copilot CLI sign-in found on this computer \u{2014} run `copilot login` in a terminal.";

fn host_of(value: Option<&str>) -> String {
    value
        .and_then(|text| {
            let text = text.trim();
            (!text.is_empty()).then(|| {
                let with_scheme = if text.contains("://") {
                    text.to_string()
                } else {
                    format!("https://{text}")
                };
                reqwest::Url::parse(&with_scheme)
                    .ok()
                    .and_then(|url| url.host_str().map(str::to_string))
            })
        })
        .flatten()
        .unwrap_or_else(|| "github.com".to_string())
        .to_ascii_lowercase()
}

fn config_paths(ctx: &FetchContext<'_>) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(home) = ctx.env.get("COPILOT_HOME") {
        if Path::new(&home).is_absolute() {
            paths.push(PathBuf::from(home).join("config.json"));
        }
    }
    paths.push(ctx.env.home.join(".copilot").join("config.json"));
    if cfg!(target_os = "linux") {
        if let Some(dir) = ctx.env.get("XDG_CONFIG_HOME") {
            if Path::new(&dir).is_absolute() {
                paths.push(Path::new(&dir).join("copilot").join("config.json"));
            }
        }
    }
    paths
}

fn cache_paths(ctx: &FetchContext<'_>) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(home) = ctx.env.get("COPILOT_HOME") {
        if Path::new(&home).is_absolute() {
            paths.push(PathBuf::from(home).join("copilot-user-cache.json"));
        }
    }
    if cfg!(target_os = "macos") {
        paths.push(
            ctx.env
                .home
                .join("Library/Caches/copilot/copilot-user-cache.json"),
        );
    } else {
        let base = ctx
            .env
            .get("XDG_CACHE_HOME")
            .filter(|dir| Path::new(dir).is_absolute())
            .map(PathBuf::from)
            .unwrap_or_else(|| ctx.env.home.join(".cache"));
        paths.push(base.join("copilot").join("copilot-user-cache.json"));
    }
    paths
}

/// Read a JSON-with-comments file, if it parses.
fn read_jsonc(path: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    parse_jsonc(&text).ok()
}

/// The Copilot CLI's account: `(login, host)`.
pub(super) fn login_from_config(config: &Value) -> Option<(String, String)> {
    let user = config.get("lastLoggedInUser").or_else(|| {
        config
            .get("loggedInUsers")
            .or_else(|| config.get("logged_in_users"))
            .and_then(Value::as_array)
            .and_then(|users| users.first())
    })?;
    let login = text(user, "login")?.to_string();
    Some((login, host_of(user.get("host").and_then(Value::as_str))))
}

/// Whether a cached user response belongs to `host`'s GitHub.
fn api_host_matches(response: &Value, host: &str) -> bool {
    let Some(api) = response
        .pointer("/endpoints/api")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
    else {
        return true;
    };
    let api_host = host_of(Some(api));
    if host == "github.com" {
        api_host == "githubcopilot.com"
            || api_host.ends_with(".githubcopilot.com")
            || api_host == "github.com"
            || api_host.ends_with(".github.com")
    } else {
        api_host == host || api_host.ends_with(&format!(".{host}"))
    }
}

/// The most recent usable snapshot in the CLI's cache for `login`.
pub(super) fn cached_response(
    cache: &Value,
    login: Option<&str>,
    host: &str,
    now: i64,
) -> Option<Value> {
    let users = cache.get("copilotUserCache").and_then(Value::as_object)?;
    let mut seen = std::collections::BTreeSet::new();
    let mut best: Option<(i64, Value)> = None;
    for entry in users.values() {
        let Some(response) = entry.get("response") else {
            continue;
        };
        let Some(entry_login) = text(response, "login").map(|login| login.to_ascii_lowercase())
        else {
            continue;
        };
        if let Some(login) = login {
            if entry_login != login.to_ascii_lowercase() {
                continue;
            }
        }
        if !api_host_matches(response, host) {
            continue;
        }
        seen.insert(entry_login);
        let retrieved = entry
            .get("retrievedAt")
            .and_then(|at| at.as_str())
            .and_then(|text| chrono::DateTime::parse_from_rfc3339(text).ok())
            .map(|at| at.timestamp_millis());
        let Some(retrieved) = retrieved else {
            continue;
        };
        if now - retrieved > CACHE_MAX_AGE_MS {
            continue;
        }
        // A snapshot whose quota already reset says nothing about now.
        if response
            .get("quota_reset_date_utc")
            .or_else(|| response.get("quota_reset_date"))
            .and_then(to_epoch_ms)
            .is_some_and(|at| at <= now)
        {
            continue;
        }
        if best.as_ref().is_none_or(|(at, _)| retrieved >= *at) {
            best = Some((retrieved, response.clone()));
        }
    }
    // Two accounts are signed in and nobody said which: no guess.
    if login.is_none() && seen.len() > 1 {
        return None;
    }
    best.map(|(_, response)| response)
}

/// `copilot_plan` as a plan name.
pub(super) fn plan_type(response: &Value) -> Option<String> {
    if response.get("access_type_sku").and_then(Value::as_str) == Some("free_limited_copilot") {
        return Some("Free".into());
    }
    let plan = text(response, "copilot_plan")?;
    Some(
        match plan.to_ascii_lowercase().as_str() {
            "individual_max" | "copilot_max" => "Max",
            "individual_pro" | "individual" | "copilot_pro" => "Pro",
            "individual_pro_plus" | "copilot_pro_plus" => "Pro+",
            "individual_free" | "free" => "Free",
            "business" | "copilot_for_business" => "Business",
            "enterprise" | "copilot_for_enterprise" => "Enterprise",
            _ => plan,
        }
        .to_string(),
    )
}

fn bucket_percent(snapshot: Option<&Value>) -> Option<f64> {
    let snapshot = snapshot?;
    if snapshot.get("unlimited").and_then(Value::as_bool) == Some(true) {
        return Some(0.0);
    }
    if snapshot.get("entitlement").and_then(Value::as_f64) == Some(0.0) {
        return None;
    }
    if let Some(percent) = snapshot.get("percent_remaining").and_then(creds::number) {
        return Some(((100.0 - percent).clamp(0.0, 100.0) * 10.0).round() / 10.0);
    }
    let entitlement = snapshot.get("entitlement").and_then(creds::number)?;
    let remaining = snapshot.get("remaining").and_then(creds::number)?;
    (entitlement > 0.0).then(|| (entitlement - remaining) / entitlement * 100.0)
}

/// The quota snapshot as a reading: one bucket per allowance.
pub(super) fn parse(response: &Value, now: i64) -> ProviderUsageSnapshot {
    let resets_at = response
        .get("quota_reset_date_utc")
        .or_else(|| response.get("quota_reset_date"))
        .and_then(to_epoch_ms);
    let snapshots = response.pointer("/quota_snapshots");
    let mut buckets = Vec::new();
    for (name, key) in [
        ("AIC", "premium_interactions"),
        ("Chat", "chat"),
        ("Completions", "completions"),
    ] {
        if let Some(used_percent) = bucket_percent(snapshots.and_then(|s| s.get(key))) {
            buckets.push(RateLimitBucket {
                name: name.to_string(),
                used_percent,
                window_minutes: MONTH_MINUTES,
                resets_at,
                ..Default::default()
            });
        }
    }
    let mut snapshot = ProviderUsageSnapshot::empty(UsageProviderId::Copilot, now);
    snapshot.plan_type = plan_type(response);
    snapshot.buckets = buckets;
    snapshot.metadata.source = Some("cli".into());
    if snapshot.buckets.is_empty() {
        snapshot.status = UsageStatus::Unavailable;
        snapshot.error = Some("Copilot returned no quota allowance for this account.".into());
        snapshot.metadata.failure_kind = Some(UsageFailureKind::UsageUnavailable);
    } else {
        snapshot.status = UsageStatus::Ok;
        snapshot.metadata.last_successful_source = Some("cli".into());
    }
    snapshot
}

/// Why `gh api` failed, from its message.
pub(super) fn gh_failure(message: &str) -> UsageFailureKind {
    let lower = message.to_ascii_lowercase();
    if lower.contains("enoent") || lower.contains("not recognized") || lower.contains("not found") {
        UsageFailureKind::CliUnavailable
    } else if lower.contains("401") || lower.contains("not logged") || lower.contains("auth login")
    {
        UsageFailureKind::MissingCredentials
    } else if lower.contains("403") || lower.contains("404") {
        UsageFailureKind::NoSubscription
    } else if lower.contains("429") || lower.contains("rate limit") {
        UsageFailureKind::RateLimited
    } else {
        UsageFailureKind::Unknown
    }
}

fn with_account(
    mut snapshot: ProviderUsageSnapshot,
    login: &str,
    host: &str,
    credential_source: &str,
) -> ProviderUsageSnapshot {
    snapshot.metadata.credential_source = Some(credential_source.to_string());
    snapshot.metadata.auth_provenance = Some(format!("{host}:{}", login.to_ascii_lowercase()));
    snapshot.metadata.account_label = Some(login.to_string());
    snapshot
}

pub(super) async fn fetch(ctx: &FetchContext<'_>) -> ProviderUsageSnapshot {
    let now = now_ms();
    let config = config_paths(ctx).iter().find_map(|path| read_jsonc(path));
    let cli_login = config.as_ref().and_then(login_from_config);
    let host = cli_login
        .as_ref()
        .map_or_else(|| "github.com".to_string(), |(_, host)| host.clone());
    let cache = cache_paths(ctx).iter().find_map(|path| read_jsonc(path));
    let cached = cache.as_ref().and_then(|cache| {
        cached_response(
            cache,
            cli_login.as_ref().map(|(login, _)| login.as_str()),
            &host,
            now,
        )
    });
    let Some(login) = cli_login
        .as_ref()
        .map(|(login, _)| login.clone())
        .or_else(|| {
            cached
                .as_ref()
                .and_then(|response| text(response, "login").map(str::to_string))
        })
    else {
        return unavailable(
            UsageProviderId::Copilot,
            now,
            NOT_SIGNED_IN,
            UsageFailureKind::MissingCredentials,
        );
    };

    let fresh = if program_available("gh") {
        let endpoint = if host == "github.com" {
            "/copilot_internal/user".to_string()
        } else {
            format!("{host}/copilot_internal/user")
        };
        run_command("gh", &["api", &endpoint], &[], GH_TIMEOUT).await
    } else {
        None
    };
    let from_gh = fresh.and_then(|output| {
        if !output.success() {
            return Some(Err(gh_failure(&format!(
                "{}\n{}",
                output.stdout, output.stderr
            ))));
        }
        serde_json::from_str::<Value>(output.stdout.trim())
            .ok()
            .filter(|response| text(response, "login").is_some())
            .map(Ok)
    });
    match from_gh {
        // Signed in to `gh` as someone else: the cache is the CLI's account.
        Some(Ok(response))
            if text(&response, "login").is_some_and(|l| l.eq_ignore_ascii_case(&login)) =>
        {
            return with_account(parse(&response, now), &login, &host, "gh-cli");
        }
        Some(Ok(_))
        | Some(Err(UsageFailureKind::MissingCredentials))
        | Some(Err(UsageFailureKind::CliUnavailable))
        | None => {}
        Some(Err(kind)) => {
            return with_account(
                {
                    let mut snapshot = failed(
                        UsageProviderId::Copilot,
                        now,
                        "Copilot CLI login found, but AI credits could not be read yet. Run a Copilot CLI command or sign in to the same account with `gh auth login`.",
                        kind,
                    );
                    snapshot.metadata.source = Some("cli".into());
                    snapshot
                },
                &login,
                &host,
                "gh-cli",
            );
        }
    }
    if let Some(response) = cached {
        return with_account(parse(&response, now), &login, &host, "cli-cache");
    }
    let mut snapshot = unavailable(
        UsageProviderId::Copilot,
        now,
        "Copilot CLI login found, but AI credits could not be read yet. Run a Copilot CLI command or sign in to the same account with `gh auth login`.",
        UsageFailureKind::UsageUnavailable,
    );
    snapshot.metadata.source = Some("cli".into());
    with_account(snapshot, &login, &host, "config")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response() -> Value {
        serde_json::json!({
            "login": "OctoDev",
            "copilot_plan": "individual_pro",
            "quota_reset_date_utc": "2030-04-01T00:00:00Z",
            "quota_snapshots": {
                "premium_interactions": {"entitlement": 300, "remaining": 75},
                "chat": {"percent_remaining": 40.5, "unlimited": false},
                "completions": {"unlimited": true}
            }
        })
    }

    #[test]
    fn snapshot_become_monthly_buckets() {
        let snapshot = parse(&response(), 1);
        assert_eq!(snapshot.status, UsageStatus::Ok);
        assert_eq!(snapshot.plan_type.as_deref(), Some("Pro"));
        let used: Vec<f64> = snapshot.buckets.iter().map(|b| b.used_percent).collect();
        assert_eq!(used, vec![75.0, 59.5, 0.0]);
        assert!(snapshot.buckets.iter().all(|b| b.window_minutes == 43200));
    }

    #[test]
    fn an_account_without_allowance_is_unavailable() {
        let snapshot = parse(&serde_json::json!({"login": "a"}), 1);
        assert_eq!(snapshot.status, UsageStatus::Unavailable);
        assert_eq!(
            snapshot.metadata.failure_kind,
            Some(UsageFailureKind::UsageUnavailable)
        );
    }

    #[test]
    fn the_cli_login_and_host_come_from_config() {
        let (login, host) = login_from_config(&serde_json::json!({
            "lastLoggedInUser": {"login": "me", "host": "ghe.example.com"}
        }))
        .unwrap();
        assert_eq!(login, "me");
        assert_eq!(host, "ghe.example.com");
        let (login, host) =
            login_from_config(&serde_json::json!({"logged_in_users": [{"login": "you"}]})).unwrap();
        assert_eq!((login.as_str(), host.as_str()), ("you", "github.com"));
    }

    #[test]
    fn the_newest_unexpired_cache_entry_wins() {
        let now = 1_900_000_000_000;
        let day = 24 * 3600 * 1000;
        let cache = serde_json::json!({"copilotUserCache": {
            "old": {"retrievedAt": "2029-01-01T00:00:00Z", "response": response()},
            "mine": {"retrievedAt": chrono::DateTime::from_timestamp_millis(now - day).unwrap().to_rfc3339(),
                     "response": response()},
            "expired-quota": {"retrievedAt": chrono::DateTime::from_timestamp_millis(now - 1000).unwrap().to_rfc3339(),
                              "response": {"login": "OctoDev", "quota_reset_date_utc": "2020-01-01T00:00:00Z"}}
        }});
        let found = cached_response(&cache, Some("octodev"), "github.com", now).unwrap();
        assert_eq!(text(&found, "copilot_plan"), Some("individual_pro"));
        assert!(cached_response(&cache, Some("someone-else"), "github.com", now).is_none());
    }

    #[test]
    fn gh_failures_classify_from_their_message() {
        assert_eq!(
            gh_failure("spawn gh ENOENT"),
            UsageFailureKind::CliUnavailable
        );
        assert_eq!(
            gh_failure("HTTP 401: Bad credentials"),
            UsageFailureKind::MissingCredentials
        );
        assert_eq!(
            gh_failure("gh auth login required"),
            UsageFailureKind::MissingCredentials
        );
        assert_eq!(
            gh_failure("HTTP 429: rate limit"),
            UsageFailureKind::RateLimited
        );
        assert_eq!(gh_failure("boom"), UsageFailureKind::Unknown);
    }
}
