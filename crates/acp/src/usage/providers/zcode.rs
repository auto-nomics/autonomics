//! GLM Coding Plan usage through ZCode (Orca `fetchZcodeRateLimits`): a
//! saved Coding Plan key against `<site>/api/monitor/usage/quota/limit`.

use serde_json::Value;

use super::{FetchContext, failed, send, unavailable, window};
use crate::usage::credentials::{self as creds, now_ms, to_epoch_ms};
use crate::usage::types::{
    ProviderUsageSnapshot, RateLimitWindow, UsageFailureKind, UsageProviderId,
};

const ZAI_ORIGIN: &str = "https://api.z.ai";
const BIGMODEL_ORIGIN: &str = "https://open.bigmodel.cn";
const QUOTA_PATH: &str = "/api/monitor/usage/quota/limit";
const NOT_CONFIGURED: &str = "GLM Coding Plan credentials are not configured";

fn text_or(value: Option<&Value>, fallback: &str) -> String {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .unwrap_or(fallback)
        .to_string()
}

fn origin(site: &str) -> &'static str {
    if site == "bigmodel" {
        BIGMODEL_ORIGIN
    } else {
        ZAI_ORIGIN
    }
}

/// A limit's length in minutes. `unit`: 1 day, 3 hour, 5 minute, 6 week.
fn limit_minutes(limit: &Value) -> Option<u32> {
    // A one-minute time limit is the whole month.
    if limit.get("type").and_then(Value::as_str) == Some("TIME_LIMIT")
        && limit.get("unit").and_then(Value::as_i64) == Some(5)
        && limit.get("number").and_then(Value::as_i64) == Some(1)
    {
        return Some(43200);
    }
    let per_unit = match limit.get("unit").and_then(Value::as_i64)? {
        1 => 1440,
        3 => 60,
        5 => 1,
        6 => 10080,
        _ => return None,
    };
    let number = limit.get("number").and_then(Value::as_i64)?;
    (number > 0).then_some((number * per_unit) as u32)
}

fn used_percent(limit: &Value) -> Option<f64> {
    let usage = limit.get("usage").and_then(creds::number);
    if let Some(usage) = usage.filter(|usage| *usage > 0.0) {
        let current = limit
            .get("currentValue")
            .and_then(creds::number)
            .or_else(|| {
                limit
                    .get("remaining")
                    .and_then(creds::number)
                    .map(|remaining| usage - remaining)
            });
        if let Some(current) = current {
            return Some((current / usage * 100.0).clamp(0.0, 100.0));
        }
    }
    limit
        .get("percentage")
        .and_then(creds::number)
        .map(|percent| percent.clamp(0.0, 100.0))
}

fn limit_window(limit: &Value) -> Option<RateLimitWindow> {
    let used_percent = used_percent(limit)?;
    let window_minutes = limit_minutes(limit)?;
    let resets_at = limit
        .get("nextResetTime")
        .and_then(to_epoch_ms)
        // A five-hour reset more than 30 days out is not a real reset.
        .filter(|at| !(window_minutes == 300 && *at > now_ms() + 1_806_000_000));
    Some(window(used_percent, window_minutes, resets_at))
}

/// `data.limits`: the five-hour, weekly and monthly limits, when present.
pub(super) fn parse(body: &Value) -> Result<ProviderUsageSnapshot, String> {
    let ok = body.get("success").and_then(Value::as_bool) == Some(true);
    let code = body.get("code").and_then(Value::as_i64).unwrap_or(0);
    if !ok || !matches!(code, 0 | 200) {
        return Err(text_or(body.get("msg"), "Invalid ZCode quota response"));
    }
    let data = body.get("data").filter(|data| data.is_object());
    let Some(limits) = data
        .and_then(|data| data.get("limits"))
        .and_then(Value::as_array)
    else {
        return Err("Invalid ZCode quota response".into());
    };
    let limits: Vec<&Value> = limits.iter().filter(|limit| limit.is_object()).collect();
    let rated: Vec<RateLimitWindow> = limits
        .iter()
        .filter(|limit| {
            matches!(
                limit.get("type").and_then(Value::as_str),
                Some("TOKENS_LIMIT") | Some("CREDIT_LIMIT")
            )
        })
        .filter_map(|limit| limit_window(limit))
        .collect();
    let of_length = |minutes: u32| {
        rated
            .iter()
            .find(|window| window.window_minutes == minutes)
            .cloned()
    };
    let session = of_length(300);
    let weekly = of_length(10080);
    let monthly = limits
        .iter()
        .find(|limit| limit.get("type").and_then(Value::as_str) == Some("TIME_LIMIT"))
        .and_then(|limit| limit_window(limit));
    if session.is_none() && weekly.is_none() && monthly.is_none() {
        return Err("ZCode quota response contained no usable limits".into());
    }
    let mut snapshot = super::ok(UsageProviderId::Zcode, now_ms());
    snapshot.session = session;
    snapshot.weekly = weekly;
    snapshot.monthly = monthly;
    snapshot.plan_type = data
        .and_then(|data| data.get("level"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|level| !level.is_empty())
        .map(str::to_string);
    snapshot.metadata.source = Some("web".into());
    snapshot.metadata.last_successful_source = Some("web".into());
    Ok(snapshot)
}

pub(super) async fn fetch(ctx: &FetchContext<'_>) -> ProviderUsageSnapshot {
    let now = now_ms();
    let Some(api_key) = ctx.secret("api_key") else {
        return unavailable(
            UsageProviderId::Zcode,
            now,
            NOT_CONFIGURED,
            UsageFailureKind::MissingCredentials,
        );
    };
    let url = format!("{}{QUOTA_PATH}", origin(&ctx.prefs.zcode_site));
    let reply = match send(
        ctx.client,
        ctx.client
            .get(&url)
            .header("Authorization", api_key)
            .header("Accept-Language", "en-US,en")
            .header("Content-Type", "application/json"),
    )
    .await
    {
        Ok(reply) => reply,
        Err(failure) => {
            return failed(
                UsageProviderId::Zcode,
                now,
                "ZCode quota request failed",
                failure.kind(),
            );
        }
    };
    let auth_provenance = Some(creds::redact(&format!(
        "zcode:{}",
        &api_key[api_key.len().saturating_sub(4)..]
    )));
    let finish = |mut snapshot: ProviderUsageSnapshot| {
        snapshot.metadata.credential_source = Some("api-key".into());
        snapshot.metadata.auth_provenance = auth_provenance.clone();
        snapshot
    };
    if !reply.ok() {
        let kind = match reply.status {
            401 | 403 => UsageFailureKind::StaleToken,
            429 => UsageFailureKind::RateLimited,
            _ => UsageFailureKind::Server,
        };
        let mut snapshot = failed(
            UsageProviderId::Zcode,
            now,
            format!("ZCode quota request failed ({})", reply.status),
            kind,
        );
        snapshot.metadata.retry_at_ms = reply.retry_at(now);
        return finish(snapshot);
    }
    let Some(body) = reply.body else {
        return finish(failed(
            UsageProviderId::Zcode,
            now,
            "Could not parse ZCode quota response",
            UsageFailureKind::Parse,
        ));
    };
    finish(match parse(&body) {
        Ok(snapshot) => snapshot,
        Err(message) => failed(
            UsageProviderId::Zcode,
            now,
            message.replace(api_key, "[redacted]"),
            UsageFailureKind::Parse,
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_map_to_session_weekly_and_monthly() {
        let body = serde_json::json!({"success": true, "code": 200, "data": {"level": "Lite", "limits": [
            {"type": "TOKENS_LIMIT", "unit": 3, "number": 5, "usage": 100, "remaining": 40, "nextResetTime": 1900000000000i64},
            {"type": "TOKENS_LIMIT", "unit": 6, "number": 1, "usage": 1000, "currentValue": 250},
            {"type": "TIME_LIMIT", "unit": 5, "number": 1, "percentage": 10}
        ]}});
        let snapshot = parse(&body).unwrap();
        assert_eq!(snapshot.plan_type.as_deref(), Some("Lite"));
        assert_eq!(snapshot.session.as_ref().unwrap().used_percent, 60.0);
        assert_eq!(snapshot.session.as_ref().unwrap().window_minutes, 300);
        assert_eq!(snapshot.weekly.as_ref().unwrap().used_percent, 25.0);
        assert_eq!(snapshot.monthly.as_ref().unwrap().window_minutes, 43200);
        assert_eq!(snapshot.monthly.as_ref().unwrap().used_percent, 10.0);
    }

    #[test]
    fn failed_and_empty_answers_are_errors() {
        let message = parse(&serde_json::json!({"success": false, "code": 401, "msg": "bad key"}))
            .unwrap_err();
        assert!(message.contains("bad key"));
        assert!(parse(&serde_json::json!({"success": true, "data": {"limits": []}})).is_err());
        assert!(
            parse(&serde_json::json!({"success": true, "data": {"limits": [
                {"type": "TOKENS_LIMIT", "unit": 99, "number": 1, "percentage": 5}
            ]}}))
            .is_err()
        );
    }
}
