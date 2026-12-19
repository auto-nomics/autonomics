//! Codex (ChatGPT plan) usage (Orca `fetchCodexRateLimits`): the ChatGPT
//! token in `$CODEX_HOME/auth.json` against `chatgpt.com/backend-api/wham/usage`,
//! with `codex app-server`'s `account/rateLimits/read` as the fallback — the
//! app-server refreshes its own token, so it also answers when the saved one
//! has expired.

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use super::{FetchContext, HttpFailure, failed, ok, send, unavailable, window_from};
use crate::usage::credentials::{self as creds, jwt_expiry_ms, now_ms, program_available};
use crate::usage::types::{
    ProviderUsageSnapshot, RateLimitWindow, UsageFailureKind, UsageProviderId, UsageStatus,
};

const USAGE_URL: &str = "https://chatgpt.com/backend-api/wham/usage";
const INIT_TIMEOUT: Duration = Duration::from_secs(30);
const RPC_TIMEOUT: Duration = Duration::from_secs(10);

/// `used_percent` / `limit_window_seconds` / `reset_at` of a wham window.
fn wham_window(
    value: Option<&Value>,
    default_minutes: u32,
) -> Option<crate::usage::types::RateLimitWindow> {
    let value = value?;
    let minutes = value
        .get("limit_window_seconds")
        .and_then(creds::number)
        .filter(|secs| *secs > 0.0)
        .map(|secs| (secs / 60.0).ceil() as u32)
        .unwrap_or(default_minutes);
    window_from(Some(value), minutes)
}

/// A week, in minutes: the line between the 5h session window and a week-long one.
const WEEK_MINUTES: u32 = 10080;

/// Sort the windows a plan reports into the session and weekly slots by how
/// long they are. The slot says nothing about the window: a weekly-only plan
/// (Go) puts its 7d window in `primary_window` and leaves the other null.
fn by_duration(
    first: Option<RateLimitWindow>,
    second: Option<RateLimitWindow>,
) -> (Option<RateLimitWindow>, Option<RateLimitWindow>) {
    let is_week = |window: &RateLimitWindow| window.window_minutes >= WEEK_MINUTES;
    match (first, second) {
        (None, other) | (other, None) => match other {
            Some(ref window) if is_week(window) => (None, other),
            other => (other, None),
        },
        // Two windows of one length keep the slots the plan reported them in.
        (a, b) if a.as_ref().is_some_and(is_week) == b.as_ref().is_some_and(is_week) => (a, b),
        (Some(a), Some(b)) if is_week(&a) => (Some(b), Some(a)),
        (a, b) => (a, b),
    }
}

/// The wham `200` body as a reading.
pub(super) fn parse(body: &Value) -> Option<ProviderUsageSnapshot> {
    let plan_type = body
        .get("plan_type")
        .and_then(Value::as_str)
        .filter(|p| !p.is_empty())?;
    let now = now_ms();
    let mut snapshot = ok(UsageProviderId::Codex, now);
    let (session, weekly) = by_duration(
        wham_window(body.pointer("/rate_limit/primary_window"), 300),
        wham_window(body.pointer("/rate_limit/secondary_window"), WEEK_MINUTES),
    );
    snapshot.session = session;
    snapshot.weekly = weekly;
    if snapshot.session.is_none() && snapshot.weekly.is_none() {
        snapshot.monthly = body
            .pointer("/spend_control/individual_limit")
            .and_then(|limit| {
                Some(crate::usage::types::RateLimitWindow {
                    used_percent: creds::clamp_percent(
                        100.0 - creds::number(limit.get("remaining_percent")?)?,
                    ),
                    window_minutes: 43200,
                    resets_at: limit.get("reset_at").and_then(creds::to_epoch_ms),
                    reset_description: None,
                })
            });
    }
    snapshot.plan_type = Some(plan_type.to_string());
    snapshot.metadata.source = Some("web".into());
    snapshot.metadata.last_successful_source = Some("web".into());
    Some(snapshot)
}

/// `account/rateLimits/read`'s result: the same windows under either name.
pub(super) fn parse_rpc(result: &Value) -> Option<ProviderUsageSnapshot> {
    let limits = ["rate_limits", "rate_limit"]
        .iter()
        .find_map(|key| result.get(key))
        .filter(|value| value.is_object())
        .unwrap_or(result);
    let minutes = |value: &Value, default: u32| {
        value
            .get("window_minutes")
            .or_else(|| value.get("limit_window_seconds"))
            .and_then(creds::number)
            .filter(|n| *n > 0.0)
            .map(|n| {
                if value.get("window_minutes").is_some() {
                    n as u32
                } else {
                    (n / 60.0).ceil() as u32
                }
            })
            .unwrap_or(default)
    };
    let to_window = |value: Option<&Value>, default: u32| {
        let value = value?;
        let mut window = window_from(Some(value), minutes(value, default))?;
        if window.resets_at.is_none() {
            window.resets_at = value
                .get("reset_at")
                .or_else(|| value.get("resets_at"))
                .and_then(creds::to_epoch_ms);
        }
        Some(window)
    };
    let (session, weekly) = by_duration(
        to_window(limits.get("primary_window"), 300),
        to_window(limits.get("secondary_window"), WEEK_MINUTES),
    );
    (session.is_some() || weekly.is_some()).then(|| {
        let mut snapshot = ok(UsageProviderId::Codex, now_ms());
        snapshot.session = session;
        snapshot.weekly = weekly;
        snapshot.plan_type = limits
            .get("plan_type")
            .and_then(Value::as_str)
            .map(str::to_string);
        snapshot.metadata.source = Some("app-server".into());
        snapshot.metadata.last_successful_source = Some("app-server".into());
        snapshot
    })
}

fn expired_message(now: i64) -> ProviderUsageSnapshot {
    failed(
        UsageProviderId::Codex,
        now,
        "Codex access token expired; usage updates the next time Codex runs",
        UsageFailureKind::DelegatedRefreshRequired,
    )
}

pub(super) async fn fetch(ctx: &FetchContext<'_>) -> ProviderUsageSnapshot {
    let now = now_ms();
    let home = ctx.env.home_dir("CODEX_HOME", ".codex");
    let auth_path = home.join("auth.json");
    if !auth_path.is_file() {
        return unavailable(
            UsageProviderId::Codex,
            now,
            "Codex not signed in",
            UsageFailureKind::MissingCredentials,
        );
    }
    let Some(auth) = creds::read_json(&auth_path) else {
        return failed(
            UsageProviderId::Codex,
            now,
            "Codex sign-in status is unavailable",
            UsageFailureKind::UsageUnavailable,
        );
    };
    let Some(access_token) = auth.pointer("/tokens/access_token").and_then(Value::as_str) else {
        return unavailable(
            UsageProviderId::Codex,
            now,
            "Codex not signed in",
            UsageFailureKind::MissingCredentials,
        );
    };
    let account_id = auth
        .pointer("/tokens/account_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let provenance = (!account_id.is_empty()).then(|| format!("account:{account_id}"));

    let mut snapshot = if jwt_expiry_ms(access_token).is_some_and(|expiry| expiry <= now) {
        expired_message(now)
    } else {
        match send(
            ctx.client,
            ctx.client
                .get(USAGE_URL)
                .header("Authorization", format!("Bearer {access_token}"))
                .header("ChatGPT-Account-Id", &account_id),
        )
        .await
        {
            Ok(reply) if reply.ok() => match reply.body.as_ref().and_then(parse) {
                Some(snapshot) => snapshot,
                None => rpc_snapshot(&home, now).await.unwrap_or_else(|| {
                    failed(
                        UsageProviderId::Codex,
                        now,
                        "Codex usage is unavailable for this login",
                        UsageFailureKind::UsageUnavailable,
                    )
                }),
            },
            Ok(reply) => match reply.status {
                429 => {
                    let mut snapshot = failed(
                        UsageProviderId::Codex,
                        now,
                        "Codex usage is temporarily rate limited.",
                        UsageFailureKind::RateLimited,
                    );
                    snapshot.metadata.retry_at_ms = reply.retry_at(now);
                    snapshot
                }
                401 => expired_message(now),
                _ => rpc_snapshot(&home, now).await.unwrap_or_else(|| {
                    failed(
                        UsageProviderId::Codex,
                        now,
                        format!("Codex usage request failed (HTTP {})", reply.status),
                        UsageFailureKind::Server,
                    )
                }),
            },
            Err(failure) => rpc_snapshot(&home, now).await.unwrap_or_else(|| {
                failed(
                    UsageProviderId::Codex,
                    now,
                    "Codex usage request failed",
                    failure.kind(),
                )
            }),
        }
    };
    if snapshot.status == UsageStatus::Ok
        && snapshot.session.is_none()
        && snapshot.monthly.is_none()
    {
        // A wham answer without a session window: the app-server knows it.
        if let Some(extra) = rpc_snapshot(&home, now).await {
            snapshot.session = extra.session;
            snapshot.weekly = extra.weekly.or(snapshot.weekly);
            snapshot.updated_at = extra.updated_at;
        }
    }
    snapshot.metadata.auth_provenance = provenance;
    snapshot
}

/// Ask `codex app-server` over stdio JSON-RPC for the account's windows.
async fn rpc_snapshot(home: &Path, now: i64) -> Option<ProviderUsageSnapshot> {
    if !program_available("codex") {
        return None;
    }
    let mut command = tokio::process::Command::new("codex");
    command
        .args(["app-server"])
        .env("CODEX_HOME", home)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    let mut child = command.spawn().ok()?;
    let result = read_rate_limits(&mut child).await;
    let _ = child.kill().await;
    let _ = child.wait().await;
    let mut snapshot = parse_rpc(&result?)?;
    snapshot.updated_at = now;
    Some(snapshot)
}

async fn read_rate_limits(child: &mut tokio::process::Child) -> Option<Value> {
    let mut stdin = child.stdin.take()?;
    let stdout = child.stdout.take()?;
    let mut reader = BufReader::new(stdout).lines();
    let request = |method: &str, params: &str| {
        format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":{{id}},\"method\":\"{method}\",\"params\":{params}}}\n"
        )
    };
    let initialize = async {
        stdin
            .write_all(
                request(
                    "initialize",
                    "{\"clientInfo\":{\"name\":\"autonomics\",\"version\":\"0.1.0\"}}",
                )
                .replace("{id}", "1")
                .as_bytes(),
            )
            .await
            .ok()?;
        loop {
            let value: Value = serde_json::from_str(&reader.next_line().await.ok()??).ok()?;
            if value.get("id").and_then(Value::as_i64) == Some(1) {
                return Some(());
            }
        }
    };
    tokio::time::timeout(INIT_TIMEOUT, initialize)
        .await
        .ok()??;
    let read = async {
        stdin
            .write_all(b"{\"jsonrpc\":\"2.0\",\"method\":\"initialized\",\"params\":{}}\n")
            .await
            .ok()?;
        stdin
            .write_all(
                request("account/rateLimits/read", "{}")
                    .replace("{id}", "2")
                    .as_bytes(),
            )
            .await
            .ok()?;
        loop {
            let value: Value = serde_json::from_str(&reader.next_line().await.ok()??).ok()?;
            if value.get("id").and_then(Value::as_i64) == Some(2) {
                return value.get("result").cloned();
            }
        }
    };
    tokio::time::timeout(RPC_TIMEOUT, read).await.ok()?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wham_windows_and_plan() {
        let body = json!({
            "plan_type": "plus",
            "rate_limit": {
                "primary_window": {"used_percent": 10.0, "limit_window_seconds": 18000,
                                   "reset_at": 1900000000},
                "secondary_window": {"used_percent": 55.5, "limit_window_seconds": 604800}
            }
        });
        let snapshot = parse(&body).unwrap();
        assert_eq!(snapshot.plan_type.as_deref(), Some("plus"));
        assert_eq!(snapshot.session.as_ref().unwrap().window_minutes, 300);
        assert_eq!(
            snapshot.session.as_ref().unwrap().resets_at,
            Some(1_900_000_000_000)
        );
        assert_eq!(snapshot.weekly.as_ref().unwrap().window_minutes, 10080);
        assert!(snapshot.monthly.is_none());
    }

    #[test]
    fn a_weekly_only_plan_reports_a_week_not_a_session() {
        // A Go plan: the 7d window is the primary one, the secondary is null.
        let body = json!({
            "plan_type": "prolite",
            "rate_limit": {"primary_window": {"used_percent": 44, "limit_window_seconds": 604800,
                                              "reset_at": 1798212148},
                           "secondary_window": null}
        });
        let snapshot = parse(&body).unwrap();
        assert!(snapshot.session.is_none(), "a week is not a 5h window");
        let weekly = snapshot.weekly.unwrap();
        assert_eq!(weekly.window_minutes, WEEK_MINUTES);
        assert_eq!(weekly.used_percent, 44.0);
        assert!(snapshot.monthly.is_none());

        let result = json!({"rate_limits": {"primary_window": {"used_percent": 44, "window_minutes": 10080}}});
        let snapshot = parse_rpc(&result).unwrap();
        assert!(snapshot.session.is_none());
        assert_eq!(snapshot.weekly.unwrap().window_minutes, WEEK_MINUTES);
    }

    #[test]
    fn without_rate_windows_the_spend_limit_is_the_month() {
        let body = json!({"plan_type": "pro", "spend_control": {"individual_limit": {"remaining_percent": 37.5}}});
        let snapshot = parse(&body).unwrap();
        assert_eq!(
            snapshot.monthly.as_ref().map(|w| w.used_percent),
            Some(62.5)
        );
        assert!(
            parse(&json!({"rate_limit": {}})).is_none(),
            "a plan is required"
        );
    }

    #[test]
    fn app_server_results_parse_under_either_key() {
        let result = json!({"rate_limits": {"primary_window": {"used_percent": 3, "window_minutes": 300,
                                                              "resets_at": 1900000000},
                                             "secondary_window": {"used_percent": 40, "limit_window_seconds": 604800},
                                             "plan_type": "team"}});
        let snapshot = parse_rpc(&result).unwrap();
        assert_eq!(snapshot.plan_type.as_deref(), Some("team"));
        assert_eq!(snapshot.weekly.as_ref().unwrap().window_minutes, 10080);
        assert_eq!(
            snapshot.session.as_ref().unwrap().resets_at,
            Some(1_900_000_000_000)
        );
        assert!(parse_rpc(&json!({"ok": true})).is_none());
    }
}
