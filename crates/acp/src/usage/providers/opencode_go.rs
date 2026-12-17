//! OpenCode Go usage (Orca `fetchOpenCodeGoUsage`): the Go key in the vault,
//! `OPENCODE_API_KEY`, or OpenCode's `auth.json`, against
//! `opencode.ai/zen/go/v1/usage`; or, with a saved session cookie, the
//! console's own `go/status` endpoint.

use serde_json::{Value, json};

use super::{FetchContext, HttpFailure, failed, percent_of, send, text, unavailable, window};
use crate::usage::credentials::{self as creds, now_ms};
use crate::usage::types::{
    ExtraUsageInfo, ProviderUsageSnapshot, RateLimitWindow, UsageFailureKind, UsageProviderId,
    UsageStatus,
};

const USAGE_URL: &str = "https://opencode.ai/zen/go/v1/usage";
const ORIGIN: &str = "https://opencode.ai";
const SERVER_URL: &str = "https://opencode.ai/_server";
const SERVER_ID: &str = "def39973159c7f0483d8793a822b8dbb10d067e12c65455fcb4608459ba0234f";
const STATUS_URL: &str = "https://opencode.ai/console/api/go/status";
const BILLING_URL: &str = "https://opencode.ai/console/api/billing/status";
const AUTH_COOKIES: [&str; 3] = ["auth", "__Host-auth", "__Host-console_session"];
const NOT_CONFIGURED: &str = "No OpenCode Go API key or session cookie configured";

fn minutes(name: &str) -> u32 {
    match name {
        "rolling" | "fiveHour" => 300,
        "weekly" | "week" => 10080,
        _ => 43200,
    }
}

/// A meter: `percent` + `resetsAt`, or `usedMicroCents` / `limitMicroCents`.
fn meter(value: Option<&Value>, name: &str) -> Option<RateLimitWindow> {
    let value = value?;
    let resets_at = value.get("resetsAt").and_then(creds::to_epoch_ms);
    let used_percent = match value.get("percent").and_then(Value::as_f64) {
        Some(percent) => percent,
        None => percent_of(
            creds::number(value.get("usedMicroCents")?),
            creds::number(value.get("limitMicroCents")?),
        )?,
    };
    Some(window(used_percent, minutes(name), resets_at))
}

fn windows(
    usage: &Value,
) -> Option<(
    Option<RateLimitWindow>,
    Option<RateLimitWindow>,
    Option<RateLimitWindow>,
)> {
    let session = Some(meter(usage.get("rolling"), "rolling")?);
    let weekly = Some(meter(usage.get("weekly"), "weekly")?);
    Some((session, weekly, meter(usage.get("monthly"), "monthly")))
}

fn with_windows(
    provider_at: i64,
    session: Option<RateLimitWindow>,
    weekly: Option<RateLimitWindow>,
    monthly: Option<RateLimitWindow>,
) -> ProviderUsageSnapshot {
    let mut snapshot = ProviderUsageSnapshot::empty(UsageProviderId::OpencodeGo, provider_at);
    snapshot.status = UsageStatus::Ok;
    snapshot.session = session;
    snapshot.weekly = weekly;
    snapshot.monthly = monthly;
    snapshot.metadata.source = Some("web".into());
    snapshot.metadata.last_successful_source = Some("web".into());
    snapshot
}

/// The zen `usage` object.
pub(super) fn parse(body: &Value) -> Option<ProviderUsageSnapshot> {
    let (session, weekly, monthly) = windows(body.get("usage")?)?;
    let mut snapshot = with_windows(now_ms(), session, weekly, monthly);
    snapshot.extra_usage = Some(balance_info(None, "api-key-source"));
    Some(snapshot)
}

/// `console/api/go/status`: `access.meters`.
pub(super) fn parse_status(body: &Value) -> Option<ProviderUsageSnapshot> {
    let meters = body.pointer("/access/meters")?;
    Some(with_windows(
        now_ms(),
        meter(meters.get("fiveHour"), "fiveHour"),
        meter(meters.get("week"), "week"),
        meter(meters.get("month"), "month"),
    ))
}

/// Whether the status body is a subscription-less account: `access: null`.
pub(super) fn is_unsubscribed(body: &Value) -> bool {
    body.get("access").is_some_and(Value::is_null) && body.get("error").is_none()
}

fn balance_info(balance: Option<f64>, disabled_reason: &str) -> ExtraUsageInfo {
    ExtraUsageInfo {
        balance,
        currency_code: Some("USD".into()),
        enabled: balance.is_some(),
        disabled_reason: (!disabled_reason.is_empty()).then(|| disabled_reason.to_string()),
        spent: None,
        spend_limit: None,
        spent_percent: None,
        resets_at: None,
    }
}

/// The prepaid balance `console/api/billing/status` reports, in dollars.
pub(super) fn parse_balance(body: &Value) -> Option<f64> {
    if body.get("billingMode").and_then(Value::as_str) != Some("prepaid")
        || body.get("mode").and_then(Value::as_str) != Some("pay-as-you-go")
    {
        return None;
    }
    let micro_cents = body.get("balanceMicroCents")?.as_str()?;
    if micro_cents.is_empty() || !micro_cents.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let value: i64 = micro_cents.parse().ok()?;
    Some(value as f64 / 100_000_000.0)
}

/// A pasted `Cookie:` header, a bare auth token, or nothing usable.
pub(super) fn normalize_cookie(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty()
        || raw.contains(';')
        || AUTH_COOKIES
            .iter()
            .any(|name| raw.starts_with(&format!("{name}=")))
    {
        return (!raw.is_empty()).then(|| raw.to_string());
    }
    let is_bare = raw.starts_with("Fe26.2**")
        || raw
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-_".contains(c));
    Some(if is_bare {
        format!("auth={raw}")
    } else {
        raw.to_string()
    })
}

/// The workspace ids the console's server bundle mentions.
pub(super) fn workspace_ids(script: &str) -> Vec<String> {
    let mut ids = Vec::new();
    let mut rest = script;
    while let Some(at) = rest.find("id") {
        rest = rest[at + 2..].trim_start();
        let Some(after) = rest.strip_prefix(':') else {
            continue;
        };
        let after = after.trim_start();
        let Some(quote) = after.chars().next() else {
            continue;
        };
        if quote != '"' && quote != '\'' {
            continue;
        }
        let Some(end) = after[quote.len_utf8()..].find(quote) else {
            continue;
        };
        let value = &after[quote.len_utf8()..quote.len_utf8() + end];
        if is_workspace_id(value) && !ids.iter().any(|id| id == value) {
            ids.push(value.to_string());
        }
        rest = &after[quote.len_utf8()..];
    }
    ids
}

fn is_workspace_id(value: &str) -> bool {
    let rest = value
        .strip_prefix("org_")
        .or_else(|| value.strip_prefix("wrk_"))
        .or_else(|| value.strip_prefix("wk_"));
    rest.is_some_and(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_alphanumeric()))
}

/// The Go key: the vault, the environment, then OpenCode's `auth.json`.
fn api_key(ctx: &FetchContext<'_>) -> Option<(String, &'static str)> {
    if let Some(key) = ctx.secret("api_key") {
        return Some((key.to_string(), "settings"));
    }
    if let Some(key) = ctx.env.get("OPENCODE_API_KEY") {
        return Some((key, "env"));
    }
    let path = ctx
        .env
        .xdg_data_dir("XDG_DATA_HOME", "opencode")
        .join("auth.json");
    let entry = creds::read_json(&path)?.get("opencode-go")?.clone();
    let key = text(&entry, "key")?;
    (entry.get("type").and_then(Value::as_str) == Some("api"))
        .then(|| (key.to_string(), "opencode-auth-file"))
}

fn key_failure(reply: &super::HttpReply) -> ProviderUsageSnapshot {
    let error_type = reply
        .body
        .as_ref()
        .and_then(|body| body.pointer("/error/type"))
        .and_then(Value::as_str);
    // A console page instead of JSON: the key was not accepted.
    let html = reply.text.trim_start().starts_with('<');
    let (kind, message) = if error_type == Some("EntitlementError") || reply.status == 403 {
        (
            UsageFailureKind::NoSubscription,
            "This OpenCode account has no OpenCode Go subscription. Subscribe at opencode.ai to see Go usage.",
        )
    } else if error_type == Some("AuthError") || reply.status == 401 || html {
        (
            UsageFailureKind::StaleToken,
            "The OpenCode Go API key was rejected. Run /connect in OpenCode, or replace it in settings.",
        )
    } else {
        return failed(
            UsageProviderId::OpencodeGo,
            now_ms(),
            format!("OpenCode Go usage request failed ({})", reply.status),
            UsageFailureKind::Server,
        );
    };
    failed(UsageProviderId::OpencodeGo, now_ms(), message, kind)
}

/// Read usage with the Go key. `Err`: the key was refused or the account
/// has no Go subscription, and a cookie should be tried instead.
async fn with_api_key(
    ctx: &FetchContext<'_>,
    key: &str,
    source: &'static str,
) -> Result<ProviderUsageSnapshot, ProviderUsageSnapshot> {
    let reply = match send(
        ctx.client,
        ctx.client
            .get(USAGE_URL)
            .header("Authorization", format!("Bearer {key}"))
            .header("Accept", "application/json"),
    )
    .await
    {
        Ok(reply) => reply,
        Err(failure) => {
            return Err(failed(
                UsageProviderId::OpencodeGo,
                now_ms(),
                "OpenCode Go usage request failed",
                failure.kind(),
            ));
        }
    };
    if reply.ok() {
        if let Some(snapshot) = reply.body.as_ref().and_then(parse) {
            let mut snapshot = snapshot;
            snapshot.metadata.credential_source = Some(source.to_string());
            return Ok(snapshot);
        }
        return Err(failed(
            UsageProviderId::OpencodeGo,
            now_ms(),
            "Could not parse OpenCode Go usage response",
            UsageFailureKind::Parse,
        ));
    }
    Err(key_failure(&reply))
}

/// Read usage through the console with a saved session cookie.
async fn with_cookie(
    ctx: &FetchContext<'_>,
    cookie: &str,
    workspace_override: Option<&str>,
) -> ProviderUsageSnapshot {
    let now = now_ms();
    let error = |message: String, kind: UsageFailureKind| {
        failed(UsageProviderId::OpencodeGo, now, message, kind)
    };
    let cookies: Vec<String> = cookie
        .split(';')
        .filter_map(|part| part.trim().split_once('='))
        .filter(|(name, value)| AUTH_COOKIES.contains(name) && !value.is_empty())
        .map(|(name, value)| format!("{name}={value}"))
        .collect();
    if cookies.is_empty() {
        return unavailable(
            UsageProviderId::OpencodeGo,
            now,
            "No auth cookie found \u{2014} paste the full Cookie header from opencode.ai DevTools",
            UsageFailureKind::MissingCredentials,
        );
    }
    let cookie_header = cookies.join("; ");
    let console_headers = |workspace: &str| {
        ctx.client
            .get(STATUS_URL)
            .header("Accept", "application/json")
            .header("Origin", ORIGIN)
            .header("Referer", format!("{ORIGIN}/console/{workspace}/go"))
            .header("x-org-id", workspace)
            .header("Cookie", &cookie_header)
    };
    let ids: Vec<String> = match workspace_override
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        Some(id) if is_workspace_id(id) => vec![id.to_string()],
        Some(_) => {
            return error(
                "Invalid workspace ID format: must match ^(org|wrk|wk)_[A-Za-z0-9]+$".into(),
                UsageFailureKind::Parse,
            );
        }
        None => {
            let instance = format!("server-fn:{}", uuid::Uuid::new_v4());
            let reply = match send(
                ctx.client,
                ctx.client
                    .get(format!("{SERVER_URL}?id={SERVER_ID}"))
                    .header("X-Server-Id", SERVER_ID)
                    .header("X-Server-Instance", instance)
                    .header(
                        "Accept",
                        "text/javascript, application/json;q=0.9, */*;q=0.8",
                    )
                    .header("Origin", ORIGIN)
                    .header("Referer", ORIGIN)
                    .header("Cookie", &cookie_header),
            )
            .await
            {
                Ok(reply) => reply,
                Err(failure) => return error("Workspaces fetch failed".into(), failure.kind()),
            };
            if !reply.ok() {
                return error(
                    format!("Workspaces fetch failed ({})", reply.status),
                    UsageFailureKind::Server,
                );
            }
            workspace_ids(&reply.text)
        }
    };
    if ids.is_empty() {
        return error(
            "No workspace found for this cookie \u{2014} add an OpenCode Go API key (or run /connect in OpenCode), or set a Workspace ID override".into(),
            UsageFailureKind::UsageUnavailable,
        );
    }
    let mut last: Option<ProviderUsageSnapshot> = None;
    let mut balance_only: Option<ProviderUsageSnapshot> = None;
    for id in &ids {
        let reply = match send(ctx.client, console_headers(id)).await {
            Ok(reply) => reply,
            Err(failure) => {
                last = Some(error("Usage fetch failed".into(), failure.kind()));
                continue;
            }
        };
        if !reply.ok() {
            last = Some(error(
                if reply.status == 401 {
                    "Usage fetch failed (401) \u{2014} paste the full Cookie header including __Host-console_session (auth alone is not enough)".into()
                } else {
                    format!("Usage fetch failed ({})", reply.status)
                },
                if reply.status == 401 {
                    UsageFailureKind::StaleToken
                } else {
                    UsageFailureKind::Server
                },
            ));
            continue;
        }
        let Some(body) = reply.body.as_ref() else {
            last = Some(error(
                "Could not parse usage data".into(),
                UsageFailureKind::Parse,
            ));
            continue;
        };
        if let Some(snapshot) = parse_status(body) {
            let mut snapshot = snapshot;
            snapshot.extra_usage = read_balance(ctx, id, &cookie_header).await;
            return snapshot;
        }
        if is_unsubscribed(body) {
            match read_balance(ctx, id, &cookie_header).await {
                Some(balance) if balance.enabled => {
                    let mut snapshot =
                        ProviderUsageSnapshot::empty(UsageProviderId::OpencodeGo, now);
                    snapshot.status = UsageStatus::Ok;
                    snapshot.extra_usage = Some(balance);
                    snapshot.metadata.source = Some("web".into());
                    snapshot.metadata.credential_source = Some("session-cookie".into());
                    balance_only.get_or_insert(snapshot);
                }
                _ => {
                    last = Some(error(
                        "Could not parse usage data".into(),
                        UsageFailureKind::Parse,
                    ))
                }
            }
        } else {
            last = Some(error(
                "Could not parse usage data".into(),
                UsageFailureKind::Parse,
            ));
        }
    }
    balance_only.unwrap_or_else(|| {
        last.unwrap_or_else(|| {
            error(
                "Could not parse usage data from any available workspace".into(),
                UsageFailureKind::Parse,
            )
        })
    })
}

/// The console's prepaid balance for one workspace; best effort.
async fn read_balance(
    ctx: &FetchContext<'_>,
    workspace: &str,
    cookie_header: &str,
) -> Option<ExtraUsageInfo> {
    let reply = send(
        ctx.client,
        ctx.client
            .get(BILLING_URL)
            .timeout(std::time::Duration::from_secs(5))
            .header("Accept", "application/json")
            .header("Origin", ORIGIN)
            .header("Referer", format!("{ORIGIN}/console/{workspace}/billing"))
            .header("x-org-id", workspace)
            .header("Cookie", cookie_header),
    )
    .await
    .ok()?;
    if !reply.ok() {
        return Some(balance_info(None, "refresh-failed"));
    }
    let balance = reply.body.as_ref().and_then(parse_balance);
    Some(balance_info(
        balance,
        if balance.is_none() {
            "billing-unavailable"
        } else {
            ""
        },
    ))
}

pub(super) async fn fetch(ctx: &FetchContext<'_>) -> ProviderUsageSnapshot {
    let now = now_ms();
    let cookie = ctx
        .secret("cookie")
        .and_then(normalize_cookie)
        .filter(|cookie| !cookie.is_empty());
    let key = api_key(ctx);
    if key.is_none() && cookie.is_none() {
        return unavailable(
            UsageProviderId::OpencodeGo,
            now,
            NOT_CONFIGURED,
            UsageFailureKind::MissingCredentials,
        );
    }
    if let Some((key, source)) = &key {
        match with_api_key(ctx, key, source).await {
            Ok(snapshot) => return snapshot,
            Err(refused) => {
                if cookie.is_none() {
                    return refused;
                }
            }
        }
    }
    with_cookie(
        ctx,
        cookie.as_deref().unwrap_or_default(),
        ctx.secret("workspace_id"),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zen_usage_windows_parse() {
        let body = json!({"usage": {
            "rolling": {"percent": 40, "resetsAt": "2030-03-17T10:00:00Z"},
            "weekly": {"usedMicroCents": "1000", "limitMicroCents": "4000"},
            "monthly": {"percent": 5}
        }});
        let snapshot = parse(&body).unwrap();
        assert_eq!(snapshot.session.as_ref().unwrap().window_minutes, 300);
        assert_eq!(snapshot.weekly.as_ref().unwrap().used_percent, 25.0);
        assert_eq!(snapshot.monthly.as_ref().unwrap().used_percent, 5.0);
        assert_eq!(
            snapshot
                .extra_usage
                .as_ref()
                .unwrap()
                .disabled_reason
                .as_deref(),
            Some("api-key-source")
        );
        assert!(
            parse(&json!({"usage": {"rolling": {"percent": 1}}})).is_none(),
            "both rolling and weekly are required"
        );
    }

    #[test]
    fn console_meters_and_balance_parse() {
        let status = json!({"access": {"meters": {
            "fiveHour": {"percent": 12.5}, "week": {"percent": 3}, "month": {"percent": 1}}}});
        let snapshot = parse_status(&status).unwrap();
        assert_eq!(snapshot.session.as_ref().unwrap().window_minutes, 300);
        assert_eq!(snapshot.weekly.as_ref().unwrap().window_minutes, 10080);
        assert!(is_unsubscribed(&json!({"access": null})));
        assert!(!is_unsubscribed(&json!({"access": null, "error": "x"})));
        assert_eq!(
            parse_balance(
                &json!({"billingMode": "prepaid", "mode": "pay-as-you-go", "balanceMicroCents": "124000000"})
            ),
            Some(1.24)
        );
        assert_eq!(
            parse_balance(
                &json!({"billingMode": "prepaid", "mode": "other", "balanceMicroCents": "1"})
            ),
            None
        );
    }

    #[test]
    fn cookies_normalize_and_workspace_ids_are_found() {
        assert_eq!(
            normalize_cookie("Fe26.2**abc").as_deref(),
            Some("auth=Fe26.2**abc")
        );
        assert_eq!(
            normalize_cookie("auth=a; __Host-console_session=b").as_deref(),
            Some("auth=a; __Host-console_session=b")
        );
        assert_eq!(normalize_cookie("   "), None);
        assert_eq!(
            workspace_ids("x = {id:\"org_abc12\", y:1}; q('wrk_Z9'); id: 'nope'; id: \"wk__bad\""),
            vec!["org_abc12".to_string()]
        );
    }

    #[test]
    fn refused_keys_classify() {
        use crate::usage::providers::HttpReply;
        let reply = |status: u16, body: Value| HttpReply {
            status,
            retry_after: None,
            body: Some(body),
            text: String::new(),
        };
        assert_eq!(
            key_failure(&reply(403, json!({"error": {"type": "EntitlementError"}})))
                .metadata
                .failure_kind,
            Some(UsageFailureKind::NoSubscription)
        );
        assert_eq!(
            key_failure(&reply(401, json!({"error": {"type": "AuthError"}})))
                .metadata
                .failure_kind,
            Some(UsageFailureKind::StaleToken)
        );
        assert_eq!(
            key_failure(&reply(500, json!({}))).metadata.failure_kind,
            Some(UsageFailureKind::Server)
        );
    }
}
