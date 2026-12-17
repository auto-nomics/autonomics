//! Grok usage (Orca `fetchGrokRateLimits`): the Grok CLI sign-in in
//! `$GROK_HOME/auth.json` against `cli-chat-proxy.grok.com/v1/billing`.

use serde_json::{Value, json};

use super::{FetchContext, failed, ok, send, text, unavailable};
use crate::usage::credentials::{self as creds, now_ms, to_epoch_ms};
use crate::usage::types::{
    ProviderUsageSnapshot, RateLimitWindow, UsageFailureKind, UsageProviderId, UsageStatus,
};

const DEFAULT_PROXY: &str = "https://cli-chat-proxy.grok.com/v1";
const AUTH_HOST: &str = "https://auth.x.ai";
const CURSOR_SESSION_KEY: &str = "cursor::session";
const TOKEN_AUTH: &str = "xai-grok-cli";
const WEEK_MINUTES: u32 = 10080;
const MONTH_MINUTES: u32 = 43200;
const NOT_SIGNED_IN: &str = "Not signed in to Grok \u{2014} run grok login";
const COUNTERS: [&str; 5] = [
    "onDemandCap",
    "onDemandUsed",
    "prepaidBalance",
    "monthlyLimit",
    "used",
];

/// One entry of `auth.json`.
#[derive(Debug, Clone)]
pub(super) struct SignIn {
    pub key: String,
    pub user_id: Option<String>,
    pub email: Option<String>,
    pub expires_at: Option<i64>,
}

impl SignIn {
    fn fresh(&self, now: i64) -> bool {
        self.expires_at.is_none_or(|at| at > now)
    }
}

fn entry(value: &Value) -> Option<SignIn> {
    Some(SignIn {
        key: text(value, "key")?.to_string(),
        user_id: value
            .get("user_id")
            .and_then(Value::as_str)
            .map(str::to_string),
        email: value
            .get("email")
            .and_then(Value::as_str)
            .map(str::to_string),
        expires_at: value.get("expires_at").and_then(to_epoch_ms),
    })
}

/// The sign-in to use: a live `auth.x.ai` entry first, then any other
/// `auth.x.ai` entry, then — when the file has none — the first live other
/// entry. The bool is set for a Grok Build 2.0 cursor session, which has no
/// usage endpoint yet.
pub(super) fn choose(auth: &Value, now: i64) -> Option<(SignIn, bool)> {
    let mut auth_host: Option<SignIn> = None;
    let mut other: Option<SignIn> = None;
    let mut cursor: Option<SignIn> = None;
    let mut saw_auth_host = false;
    for (name, value) in auth.as_object()?.iter() {
        let on_auth_host = name == AUTH_HOST || name.starts_with(&format!("{AUTH_HOST}::"));
        saw_auth_host |= on_auth_host;
        let Some(found) = entry(value) else {
            continue;
        };
        if name == CURSOR_SESSION_KEY {
            cursor = Some(found);
        } else if on_auth_host {
            if found.fresh(now) {
                return Some((found, false));
            }
            auth_host = auth_host.or(Some(found));
        } else {
            other = other.or(Some(found));
        }
    }
    auth_host
        .or(if saw_auth_host { None } else { other })
        .map(|found| (found, false))
        .or_else(|| cursor.map(|found| (found, true)))
}

/// `value.val`, as a number.
fn val(value: Option<&Value>) -> Option<f64> {
    let value = value?;
    match value.get("val") {
        Some(inner) => creds::number(inner),
        None => creds::number(value),
    }
}

fn has_counter(billing: &Value) -> bool {
    COUNTERS.iter().any(|key| val(billing.get(key)).is_some())
}

fn has_zero_counter(billing: &Value) -> bool {
    COUNTERS
        .iter()
        .any(|key| val(billing.get(key)) == Some(0.0))
}

fn spent_something(billing: &Value) -> bool {
    ["onDemandUsed", "used"]
        .iter()
        .any(|key| val(billing.get(key)).is_some_and(|n| n > 0.0))
}

fn period_end(billing: &Value) -> Option<&str> {
    billing
        .pointer("/currentPeriod/end")
        .or_else(|| billing.get("billingPeriodEnd"))
        .and_then(Value::as_str)
}

fn same_instant(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a.and_then(to_epoch_ms), b.and_then(to_epoch_ms)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

fn is_weekly_period(billing: &Value) -> bool {
    billing
        .pointer("/currentPeriod/type")
        .and_then(Value::as_str)
        == Some("USAGE_PERIOD_TYPE_WEEKLY")
        && same_instant(
            billing.pointer("/currentPeriod/start"),
            billing.get("billingPeriodStart"),
        )
        && same_instant(
            billing.pointer("/currentPeriod/end"),
            billing.get("billingPeriodEnd"),
        )
}

fn to_window(used_percent: f64, minutes: u32, end: Option<&str>) -> RateLimitWindow {
    RateLimitWindow {
        used_percent: creds::clamp_percent(used_percent),
        window_minutes: minutes,
        resets_at: end
            .and_then(|end| chrono::DateTime::parse_from_rfc3339(end).ok())
            .map(|at| at.timestamp_millis()),
        reset_description: reset_description(end),
    }
}

/// `14:30` for a reset today, `Wed 14:30` for one on another day.
fn reset_description(end: Option<&str>) -> Option<String> {
    let at = chrono::DateTime::parse_from_rfc3339(end?).ok()?;
    let local = at.with_timezone(&chrono::Local);
    let today = chrono::Local::now().date_naive() == local.date_naive();
    Some(
        local
            .format(if today { "%H:%M" } else { "%a %H:%M" })
            .to_string(),
    )
}

/// The weekly credit percentage (Orca `fm`). An account with no percentage
/// and no counters on a weekly period has simply spent nothing.
pub(super) fn credit_window(billing: &Value) -> Option<RateLimitWindow> {
    match billing.get("creditUsagePercent") {
        Some(percent) => creds::number(percent)
            .map(|percent| to_window(percent, WEEK_MINUTES, period_end(billing))),
        None if !has_zero_counter(billing) && monthly_window(billing).is_none() => {
            is_weekly_period(billing).then(|| to_window(0.0, WEEK_MINUTES, period_end(billing)))
        }
        None => None,
    }
}

/// `used / monthlyLimit` (Orca `mm`), the month of a billing-period plan.
pub(super) fn monthly_window(billing: &Value) -> Option<RateLimitWindow> {
    let limit = val(billing.get("monthlyLimit"))?;
    let used = val(billing.get("used"))?;
    (limit > 0.0).then(|| to_window(used / limit * 100.0, MONTH_MINUTES, period_end(billing)))
}

/// The billing object of a response: its `config`, or the body itself when
/// it holds the billing fields.
pub(super) fn billing(body: &Value) -> Option<&Value> {
    match body.get("config") {
        Some(config) => Some(config),
        None => body
            .as_object()
            .filter(|object| {
                COUNTERS
                    .iter()
                    .chain(["creditUsagePercent", "currentPeriod", "subscriptionTier"].iter())
                    .any(|key| object.contains_key(*key))
            })
            .map(|_| body),
    }
}

/// Combine the `credits` and plain `billing` answers into a reading.
pub(super) fn reading(credits: &Value, plain: &Value, sign_in: &SignIn) -> ProviderUsageSnapshot {
    let now = now_ms();
    let tier = credits
        .get("subscriptionTier")
        .or_else(|| plain.get("subscriptionTier"))
        .and_then(Value::as_str);
    let account = sign_in.email.as_deref().unwrap_or("Grok account");
    let mut snapshot = ok(UsageProviderId::Grok, now);
    snapshot.metadata.source = Some("oauth".into());
    snapshot.metadata.auth_provenance = Some(match tier {
        Some(tier) => format!("{account} ({tier})"),
        None => account.to_string(),
    });
    snapshot.plan_type = tier.map(str::to_string);

    let weekly = credit_window(credits);
    snapshot.weekly = weekly.clone();
    if weekly.is_none() {
        snapshot.monthly = monthly_window(credits);
    }
    if !snapshot.has_data() {
        // Neither answer from the credits call: the plain billing call's
        // month, and a weekly percentage out of its on-demand counters.
        let month = monthly_window(plain);
        let mut merged = credits.clone();
        for key in ["onDemandCap", "used"] {
            if let Some(value) = plain.get(key) {
                merged[key] = value.clone();
            }
        }
        let weekly = if month.is_some() || spent_something(plain) {
            None
        } else {
            credit_window(&merged)
        };
        if month.is_some() || weekly.is_some() {
            snapshot.monthly = month;
            snapshot.weekly = weekly;
        }
    }
    if snapshot.has_data() {
        return snapshot;
    }
    snapshot.status = UsageStatus::Unavailable;
    snapshot.error = Some(
        if has_counter(credits) || has_counter(plain) {
            "Grok did not report a usage percentage for this account"
        } else {
            "Grok billing response did not include credit usage"
        }
        .to_string(),
    );
    snapshot.metadata.failure_kind = Some(UsageFailureKind::UsageUnavailable);
    snapshot
}

async fn get(
    ctx: &FetchContext<'_>,
    proxy: &str,
    sign_in: &SignIn,
    path: &str,
) -> Result<Value, ProviderUsageSnapshot> {
    let mut request = ctx
        .client
        .get(format!("{proxy}{path}"))
        .header("Authorization", format!("Bearer {}", sign_in.key))
        .header("X-XAI-Token-Auth", TOKEN_AUTH)
        .header("Accept", "application/json");
    if let Some(user_id) = &sign_in.user_id {
        request = request.header("x-userid", user_id);
    }
    let reply = send(ctx.client, request).await.map_err(|failure| {
        failed(
            UsageProviderId::Grok,
            now_ms(),
            "Grok usage request failed",
            failure.kind(),
        )
    })?;
    if !reply.ok() {
        return Err(failed(
            UsageProviderId::Grok,
            now_ms(),
            format!(
                "Grok usage request {} (HTTP {})",
                if matches!(reply.status, 401 | 403) {
                    "unauthorized"
                } else {
                    "failed"
                },
                reply.status
            ),
            if matches!(reply.status, 401 | 403) {
                UsageFailureKind::StaleToken
            } else {
                UsageFailureKind::Server
            },
        ));
    }
    Ok(reply.body.unwrap_or(Value::Object(Default::default())))
}

pub(super) async fn fetch(ctx: &FetchContext<'_>) -> ProviderUsageSnapshot {
    let now = now_ms();
    let home = ctx.env.home_dir("GROK_HOME", ".grok");
    let Some(auth) = creds::read_json(&home.join("auth.json")) else {
        return unavailable(
            UsageProviderId::Grok,
            now,
            NOT_SIGNED_IN,
            UsageFailureKind::MissingCredentials,
        );
    };
    let Some((sign_in, cursor_issued)) = choose(&auth, now) else {
        return unavailable(
            UsageProviderId::Grok,
            now,
            NOT_SIGNED_IN,
            UsageFailureKind::MissingCredentials,
        );
    };
    if cursor_issued {
        return unavailable(
            UsageProviderId::Grok,
            now,
            "Grok usage is not available yet for Grok Build 2.0 sign-ins",
            UsageFailureKind::UsageUnavailable,
        );
    }
    let proxy = ctx
        .env
        .get("GROK_CLI_CHAT_PROXY_BASE_URL")
        .map(|base| base.trim_end_matches('/').to_string())
        .unwrap_or_else(|| DEFAULT_PROXY.to_string());
    let credits = match get(ctx, &proxy, &sign_in, "/billing?format=credits").await {
        Ok(body) => body,
        Err(snapshot) => return snapshot,
    };
    let Some(credits) = billing(&credits) else {
        return unavailable(
            UsageProviderId::Grok,
            now,
            "Grok billing response did not include config",
            UsageFailureKind::Parse,
        );
    };
    let plain = if credit_window(credits).is_some() || monthly_window(credits).is_some() {
        Value::Object(Default::default())
    } else {
        get(ctx, &proxy, &sign_in, "/billing")
            .await
            .ok()
            .and_then(|body| billing(&body).cloned())
            .unwrap_or(Value::Object(Default::default()))
    };
    reading(credits, &plain, &sign_in)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sign_in() -> SignIn {
        SignIn {
            key: "k".into(),
            user_id: Some("u1".into()),
            email: Some("me@example.com".into()),
            expires_at: None,
        }
    }

    #[test]
    fn a_live_auth_entry_is_chosen_first() {
        let now = 1_900_000_000_000;
        let auth = json!({
            "https://other.example": {"key": "live-other"},
            "https://auth.x.ai": {"key": "stale", "expires_at": "2020-01-01T00:00:00Z"},
            "https://auth.x.ai::team": {"key": "live"}
        });
        assert_eq!(choose(&auth, now).unwrap().0.key, "live");
        let stale = json!({
            "https://other.example": {"key": "live-other"},
            "https://auth.x.ai": {"key": "stale", "expires_at": "2020-01-01T00:00:00Z"}
        });
        assert_eq!(
            choose(&stale, now).unwrap().0.key,
            "stale",
            "an auth.x.ai entry wins even when stale"
        );
        assert_eq!(
            choose(&json!({"other": {"key": "x"}}), now).unwrap().0.key,
            "x"
        );
        let (cursor, issued) = choose(&json!({"cursor::session": {"key": "c"}}), now).unwrap();
        assert_eq!(cursor.key, "c");
        assert!(issued);
        assert!(choose(&json!({"junk": 1}), now).is_none());
    }

    #[test]
    fn credit_usage_is_the_week() {
        let credits = json!({"creditUsagePercent": 30, "subscriptionTier": "SuperGrok",
            "currentPeriod": {"end": "2030-03-17T10:00:00Z"}});
        let snapshot = reading(&credits, &json!({}), &sign_in());
        assert_eq!(snapshot.weekly.as_ref().unwrap().used_percent, 30.0);
        assert!(snapshot.monthly.is_none());
        assert_eq!(snapshot.plan_type.as_deref(), Some("SuperGrok"));
        assert_eq!(
            snapshot.metadata.auth_provenance.as_deref(),
            Some("me@example.com (SuperGrok)")
        );
    }

    #[test]
    fn spend_limits_are_the_month() {
        let monthly = json!({"used": "25", "monthlyLimit": "100", "billingPeriodEnd": "2030-04-01T00:00:00Z"});
        let snapshot = reading(&monthly, &json!({}), &sign_in());
        assert!(snapshot.weekly.is_none());
        assert_eq!(snapshot.monthly.as_ref().unwrap().used_percent, 25.0);
        // Only the plain call knows the month: it is asked for.
        let snapshot = reading(&json!({}), &monthly, &sign_in());
        assert_eq!(snapshot.monthly.as_ref().unwrap().used_percent, 25.0);
        assert!(snapshot.weekly.is_none());
    }

    #[test]
    fn a_weekly_plan_with_nothing_spent_reads_zero() {
        let quiet = json!({"currentPeriod": {"type": "USAGE_PERIOD_TYPE_WEEKLY", "start": "2030-03-10T00:00:00Z",
                                              "end": "2030-03-17T00:00:00Z"},
                          "billingPeriodStart": "2030-03-10T00:00:00Z", "billingPeriodEnd": "2030-03-17T00:00:00Z"});
        assert_eq!(credit_window(&quiet).unwrap().used_percent, 0.0);
        let counters = json!({"used": 0, "monthlyLimit": 100});
        assert!(
            credit_window(&counters).is_none(),
            "a zero counter means a spend plan"
        );
    }

    #[test]
    fn an_account_without_allowance_is_unavailable() {
        let snapshot = reading(&json!({"used": 5}), &json!({}), &sign_in());
        assert_eq!(snapshot.status, UsageStatus::Unavailable);
        assert_eq!(
            snapshot.metadata.failure_kind,
            Some(UsageFailureKind::UsageUnavailable)
        );
        assert!(snapshot.error.unwrap().contains("did not report"));
        assert!(billing(&json!({"config": {"used": 1}})).is_some());
        assert!(billing(&json!({"unrelated": true})).is_none());
    }
}
