//! Claude Code subscription usage (Orca `fetchActiveClaudeRateLimits`): the
//! OAuth token in `~/.claude/.credentials.json` (the macOS Keychain there)
//! against `api.anthropic.com/api/oauth/usage`.

use serde_json::{Value, json};

use super::{
    FetchContext, HttpFailure, failed, ok, percent_of, send, text, unavailable, window, window_from,
};
use crate::usage::credentials::{self as creds, now_ms, read_keychain};
use crate::usage::types::{
    ExtraUsageInfo, ProviderUsageSnapshot, RateLimitWindow, UsageFailureKind, UsageProviderId,
    UsageStatus,
};

const USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
const NOT_SIGNED_IN: &str =
    "No Claude Code subscription sign-in found on this computer \u{2014} run `claude login`.";
const UPDATES_NEXT_RUN: &str = "Claude usage updates the next time Claude runs.";
const KEYCHAIN_SERVICE: &str = "Claude Code-credentials";

/// `~/.claude/.credentials.json`, or the Keychain item macOS keeps it in.
pub(super) async fn read_credentials(dir: &std::path::Path) -> Option<Value> {
    let path = dir.join(".credentials.json");
    if let Some(value) = creds::read_json(&path) {
        return Some(value);
    }
    match read_keychain(KEYCHAIN_SERVICE, None).await {
        creds::KeychainRead::Secret(secret) => serde_json::from_str(&secret).ok(),
        _ => None,
    }
}

fn token_expires_at(oauth: &Value) -> Option<i64> {
    oauth.get("expiresAt").and_then(creds::to_epoch_ms)
}

/// The plan a Claude subscription type names.
pub(super) fn plan_type(subscription: Option<&str>) -> Option<String> {
    let subscription = subscription?;
    let name = match subscription {
        "max" => "Max",
        "pro" => "Pro",
        "team" => "Team",
        "enterprise" => "Enterprise",
        other => return (!other.is_empty()).then(|| other.to_string()),
    };
    Some(name.to_string())
}

/// The Fable weekly limit, which newer responses put under `limits`.
fn fable_weekly(body: &Value) -> Option<RateLimitWindow> {
    body.get("limits")?
        .as_array()?
        .iter()
        .find(|limit| {
            limit.get("kind").and_then(Value::as_str) == Some("weekly_scoped")
                && limit
                    .pointer("/scope/model/display_name")
                    .and_then(Value::as_str)
                    .is_some_and(|name| name.trim().eq_ignore_ascii_case("fable"))
        })
        .and_then(|limit| {
            Some(window(
                creds::number(limit.get("percent")?)?,
                10080,
                limit.get("resets_at").and_then(creds::to_epoch_ms),
            ))
        })
        .or_else(|| {
            window_from(body.get("fable_weekly"), 10080)
                .or_else(|| window_from(body.get("fable_seven_day"), 10080))
                .or_else(|| window_from(body.get("seven_day_fable"), 10080))
        })
}

/// Money as `amount_minor` with `exponent` decimals, or a plain number.
fn money(value: Option<&Value>) -> Option<f64> {
    let value = value?;
    if let Some(number) = creds::number(value) {
        return Some(number);
    }
    let minor = creds::number(value.get("amount_minor")?)?;
    let exponent = value.get("exponent").and_then(Value::as_u64).unwrap_or(2);
    (exponent <= 6).then(|| minor / 10f64.powi(exponent as i32))
}

fn currency_of(values: [Option<&Value>; 3]) -> String {
    values
        .into_iter()
        .flatten()
        .find_map(|value| value.get("currency").and_then(Value::as_str))
        .unwrap_or("USD")
        .to_string()
}

/// The new `spend` object, or the older `extra_usage` one.
pub(super) fn extra_usage(body: &Value) -> Option<ExtraUsageInfo> {
    spend_info(body.get("spend")).or_else(|| {
        let extra = body.get("extra_usage")?;
        let limit = money(extra.get("monthly_limit"))?;
        let spent = money(extra.get("used_credits"));
        Some(ExtraUsageInfo {
            balance: None,
            currency_code: Some(text(extra, "currency").unwrap_or("USD").to_string()),
            enabled: extra.get("is_enabled").and_then(Value::as_bool) == Some(true),
            disabled_reason: extra
                .get("disabled_reason")
                .and_then(Value::as_str)
                .map(str::to_string),
            spent,
            spend_limit: Some(limit),
            spent_percent: percent_of(spent, Some(limit))
                .or_else(|| creds::number(extra.get("utilization")?)),
            resets_at: None,
        })
    })
}

fn spend_info(spend: Option<&Value>) -> Option<ExtraUsageInfo> {
    let spend = spend?;
    let used = spend.get("used");
    let limit = spend.get("limit");
    let cap = spend.pointer("/cap/money");
    let spent = money(used);
    let spend_limit = money(limit).or_else(|| money(cap));
    let balance = money(spend.get("balance"));
    let percent = spend
        .get("percent")
        .and_then(creds::number)
        .or_else(|| percent_of(spent, spend_limit));
    (spend_limit.is_some() || balance.is_some()).then(|| ExtraUsageInfo {
        balance,
        currency_code: Some(currency_of([used, limit, cap])),
        enabled: spend.get("enabled").and_then(Value::as_bool) == Some(true),
        disabled_reason: spend
            .get("disabled_reason")
            .and_then(Value::as_str)
            .map(str::to_string),
        spent,
        spend_limit,
        spent_percent: percent,
        resets_at: None,
    })
}

/// Turn a `200` body into a reading.
pub(super) fn parse(body: &Value) -> ProviderUsageSnapshot {
    let now = now_ms();
    let mut snapshot = ok(UsageProviderId::Claude, now);
    snapshot.session = window_from(body.get("five_hour"), 300);
    snapshot.weekly = window_from(body.get("seven_day"), 10080);
    snapshot.fable_weekly = fable_weekly(body);
    snapshot.extra_usage = extra_usage(body);
    if snapshot.session.is_none() && snapshot.weekly.is_none() {
        snapshot.monthly = snapshot
            .extra_usage
            .as_ref()
            .filter(|extra| extra.currency_code.is_some() && extra.spent_percent.is_some())
            .map(|extra| window(extra.spent_percent.unwrap_or(0.0), 43200, None));
    }
    snapshot.metadata.source = Some("oauth".into());
    snapshot.metadata.last_successful_source = Some("oauth".into());
    snapshot
}

pub(super) async fn fetch(ctx: &FetchContext<'_>) -> ProviderUsageSnapshot {
    let now = now_ms();
    let dir = ctx.env.home_dir("CLAUDE_CONFIG_DIR", ".claude");
    let Some(credentials) = read_credentials(&dir).await else {
        return unavailable(
            UsageProviderId::Claude,
            now,
            NOT_SIGNED_IN,
            UsageFailureKind::MissingCredentials,
        );
    };
    let oauth = credentials.get("claudeAiOauth");
    let access_token = oauth.and_then(|oauth| text(oauth, "accessToken"));
    let has_refresh = oauth
        .and_then(|oauth| text(oauth, "refreshToken"))
        .is_some();
    let plan_type = plan_type(
        oauth
            .and_then(|oauth| oauth.get("subscriptionType"))
            .and_then(Value::as_str),
    );
    let Some(access_token) = access_token else {
        return failed(
            UsageProviderId::Claude,
            now,
            "Sign in again to use this account.",
            UsageFailureKind::MissingCredentials,
        );
    };
    let expired =
        token_expires_at(oauth.unwrap_or(&Value::Null)).is_some_and(|expires| expires <= now);
    if expired && !has_refresh {
        return failed(
            UsageProviderId::Claude,
            now,
            UPDATES_NEXT_RUN,
            UsageFailureKind::StaleToken,
        );
    }

    let response = send(
        ctx.client,
        ctx.client
            .get(USAGE_URL)
            .header("Authorization", format!("Bearer {access_token}"))
            .header("anthropic-beta", "oauth-2025-04-20")
            .header("User-Agent", "claude-code/2.1.0"),
    )
    .await;
    let mut snapshot = match response {
        Ok(reply) if reply.ok() => match reply.body.as_ref() {
            Some(body) => parse(body),
            None => failed(
                UsageProviderId::Claude,
                now,
                "Claude usage response could not be parsed.",
                UsageFailureKind::Parse,
            ),
        },
        Ok(reply) => {
            let kind = match reply.status {
                429 => UsageFailureKind::RateLimited,
                401 => UsageFailureKind::StaleToken,
                403 => {
                    if reply.text.contains("user:profile") {
                        UsageFailureKind::MissingScope
                    } else {
                        UsageFailureKind::StaleToken
                    }
                }
                500..=599 => UsageFailureKind::Server,
                _ => UsageFailureKind::UsageUnavailable,
            };
            let message = match kind {
                UsageFailureKind::StaleToken => UPDATES_NEXT_RUN.to_string(),
                UsageFailureKind::RateLimited => {
                    "Claude usage is rate limited right now.".to_string()
                }
                _ => "Claude usage is unavailable.".to_string(),
            };
            let mut snapshot = failed(UsageProviderId::Claude, now, message, kind);
            snapshot.metadata.retry_at_ms = reply.retry_at(now);
            snapshot
        }
        Err(HttpFailure::Network) => failed(
            UsageProviderId::Claude,
            now,
            "Claude usage is unavailable.",
            UsageFailureKind::Network,
        ),
        Err(_) => failed(
            UsageProviderId::Claude,
            now,
            "Claude usage is unavailable.",
            UsageFailureKind::Unknown,
        ),
    };
    snapshot.plan_type = plan_type;
    snapshot.metadata.auth_provenance = Some("system".to_string());
    snapshot
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_windows_fable_and_spend() {
        let body = json!({
            "five_hour": {"used_percentage": 42.5, "resets_at": "2030-03-17T10:00:00Z"},
            "seven_day": {"used_percentage": 18, "resets_at": 1900000000},
            "limits": [{"kind": "weekly_scoped", "percent": 7, "resets_at": 1900000000,
                        "scope": {"model": {"display_name": "Fable"}}}],
            "spend": {"used": {"amount_minor": 1250, "currency": "USD"},
                      "limit": {"amount_minor": 2000, "currency": "USD"}, "enabled": true}
        });
        let snapshot = parse(&body);
        assert_eq!(snapshot.status, UsageStatus::Ok);
        assert_eq!(snapshot.session.as_ref().unwrap().used_percent, 42.5);
        assert_eq!(snapshot.session.as_ref().unwrap().window_minutes, 300);
        assert_eq!(
            snapshot.session.as_ref().unwrap().resets_at,
            Some(1_899_972_000_000)
        );
        assert_eq!(
            snapshot.weekly.as_ref().unwrap().resets_at,
            Some(1_900_000_000_000)
        );
        assert_eq!(snapshot.fable_weekly.as_ref().unwrap().used_percent, 7.0);
        let extra = snapshot.extra_usage.as_ref().unwrap();
        assert_eq!(extra.spent, Some(12.5));
        assert_eq!(extra.spent_percent, Some(62.5));
        assert!(snapshot.monthly.is_none(), "windows win over spend");
    }

    #[test]
    fn legacy_extra_usage_becomes_the_monthly_window() {
        let body = json!({"extra_usage": {"monthly_limit": "100", "used_credits": "25.5",
                                           "decimal_places": 0, "currency": "usd", "is_enabled": true}});
        let snapshot = parse(&body);
        assert_eq!(snapshot.extra_usage.as_ref().unwrap().spent, Some(25.5));
        assert_eq!(
            snapshot.monthly.as_ref().map(|window| window.used_percent),
            Some(25.5),
            "without rate windows the extra-usage spend stands in for the month"
        );
    }

    #[test]
    fn plan_names_follow_the_subscription_type() {
        assert_eq!(plan_type(Some("max")).as_deref(), Some("Max"));
        assert_eq!(plan_type(Some("pro")).as_deref(), Some("Pro"));
        assert_eq!(
            plan_type(Some("custom-plan")).as_deref(),
            Some("custom-plan")
        );
        assert_eq!(plan_type(None), None);
    }

    #[test]
    fn an_empty_body_is_an_empty_but_successful_reading() {
        let snapshot = parse(&json!({}));
        assert_eq!(snapshot.status, UsageStatus::Ok);
        assert!(!snapshot.has_data());
        assert_eq!(snapshot.metadata.source.as_deref(), Some("oauth"));
        assert!(snapshot.metadata.failure_kind.is_none());
    }
}
