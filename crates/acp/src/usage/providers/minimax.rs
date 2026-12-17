//! MiniMax Coding Plan usage (Orca `fetchMiniMaxRateLimits`): a Coding Plan
//! API key, or a pasted browser session cookie, against
//! `/v1/api/openplatform/coding_plan/remains`.

use serde_json::Value;

use super::{FetchContext, failed, send, text, unavailable};
use crate::usage::credentials::{self as creds, now_ms};
use crate::usage::types::{
    ProviderUsageSnapshot, RateLimitWindow, UsageFailureKind, UsageProviderId, UsageStatus,
};

const REMAINS_PATH: &str = "/v1/api/openplatform/coding_plan/remains";
const OVERSEAS_ORIGIN: &str = "https://platform.minimax.io";
const CN_ORIGIN: &str = "https://www.minimaxi.com";
/// The China platform console (`platform.minimax.cn`) sends its API calls to
/// `www.minimax.cn`; `platform.minimax.cn` itself only serves the Next.js UI.
const CN_PLATFORM_API_ORIGIN: &str = "https://www.minimax.cn";
const CN_PLATFORM_REFERER_ORIGIN: &str = "https://platform.minimax.cn";
const CONSOLE_PATH: &str = "/console/usage";
const SESSION_MINUTES: u32 = 300;
const WEEK_MINUTES: u32 = 10080;
/// `base_resp.status_code` for an expired login.
const AUTH_EXPIRED: i64 = 1004;
/// The cookie names that carry a MiniMax login.
const AUTH_COOKIE: &str = "_token";
const GROUP_COOKIE: &str = "minimax_group_id_v2";
const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64; rv:152.0) Gecko/20100101 Firefox/152.0";

fn origin(mode: &str) -> &'static str {
    match mode {
        "cn" => CN_ORIGIN,
        "cn-platform" => CN_PLATFORM_API_ORIGIN,
        _ => OVERSEAS_ORIGIN,
    }
}

fn referer_origin(mode: &str) -> &'static str {
    match mode {
        "cn" => CN_ORIGIN,
        "cn-platform" => CN_PLATFORM_REFERER_ORIGIN,
        _ => OVERSEAS_ORIGIN,
    }
}

fn percent_round(used: f64) -> f64 {
    used.round().clamp(0.0, 100.0)
}

/// One model's allowances. `start_time` / `end_time` are epoch milliseconds.
fn model_usage(model: &Value) -> Option<(RateLimitWindow, Option<RateLimitWindow>)> {
    let remaining = creds::number(model.get("current_interval_remaining_percent")?)?;
    let end = creds::number(model.get("end_time")?)?;
    let session = RateLimitWindow {
        used_percent: percent_round(100.0 - remaining),
        window_minutes: SESSION_MINUTES,
        resets_at: Some(end as i64),
        reset_description: None,
    };
    let weekly_resets = model
        .get("weekly_remains_time")
        .and_then(creds::number)
        .map(|ms| now_ms() + ms as i64);
    let weekly = model
        .get("current_weekly_remaining_percent")
        .and_then(creds::number)
        .map(|remaining| RateLimitWindow {
            used_percent: percent_round(100.0 - remaining),
            window_minutes: WEEK_MINUTES,
            resets_at: weekly_resets,
            reset_description: None,
        });
    Some((session, weekly))
}

/// `model_remains` for the first of `models`, or the only model listed.
pub(super) fn parse(body: &Value, models: &[String], now: i64) -> Option<ProviderUsageSnapshot> {
    let remains = body.get("model_remains")?.as_array()?;
    let parsed: Vec<(String, RateLimitWindow, Option<RateLimitWindow>)> = remains
        .iter()
        .filter_map(|model| Some((text(model, "model_name")?.to_string(), model_usage(model)?)))
        .map(|(name, (session, weekly))| (name, session, weekly))
        .collect();
    let chosen = models
        .iter()
        .find_map(|wanted| parsed.iter().find(|(name, _, _)| name == wanted))
        .or_else(|| parsed.len().eq(&1).then(|| parsed.first()).flatten())?;
    let mut snapshot = ProviderUsageSnapshot::empty(UsageProviderId::Minimax, now);
    snapshot.status = UsageStatus::Ok;
    snapshot.session = Some(chosen.1.clone());
    snapshot.weekly = chosen.2.clone();
    snapshot.metadata.source = Some("web".into());
    snapshot.metadata.last_successful_source = Some("web".into());
    Some(snapshot)
}

/// `base_resp` reports a failed call: the cookie expired, or another error.
fn base_failure(body: &Value) -> Option<ProviderUsageSnapshot> {
    let code = body
        .pointer("/base_resp/status_code")
        .and_then(Value::as_i64)?;
    (code != 0).then(|| {
        if code == AUTH_EXPIRED {
            failed(
                UsageProviderId::Minimax,
                now_ms(),
                "MiniMax session cookie expired. Replace it in settings.",
                UsageFailureKind::StaleToken,
            )
        } else {
            failed(
                UsageProviderId::Minimax,
                now_ms(),
                body.pointer("/base_resp/status_msg")
                    .and_then(Value::as_str)
                    .unwrap_or("MiniMax returned an error"),
                UsageFailureKind::UsageUnavailable,
            )
        }
    })
}

/// Cookie `name=value` pairs out of a pasted header.
fn cookie_values(cookie: &str) -> Vec<(String, String)> {
    cookie
        .split(';')
        .filter_map(|part| part.trim().strip_prefix("Cookie:").or(Some(part.trim())))
        .filter_map(|part| part.split_once('='))
        .map(|(name, value)| {
            (
                name.trim().to_string(),
                value.trim().trim_matches('"').to_string(),
            )
        })
        .filter(|(name, value)| !name.is_empty() && !value.is_empty())
        .collect()
}

fn cookie_value<'a>(cookies: &'a [(String, String)], name: &str) -> Option<&'a str> {
    cookies
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

/// Turn a pasted header into the `name=value; ...` request form.
pub(super) fn normalize_cookie(raw: &str) -> String {
    cookie_values(raw)
        .into_iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join("; ")
}

pub(super) async fn fetch(ctx: &FetchContext<'_>) -> ProviderUsageSnapshot {
    let now = now_ms();
    let mode = ctx.prefs.minimax_endpoint_mode.as_str();
    let endpoint = format!("{}{REMAINS_PATH}", origin(mode));
    // The plan reports one allowance per model; `general` names the plan's.
    let models = ["general".to_string()];
    let api_key = ctx
        .secret("api_key")
        .map(str::to_string)
        .or_else(|| ctx.env.get("MINIMAX_API_KEY"));
    if let Some(api_key) = api_key {
        let request = ctx
            .client
            .get(&endpoint)
            .header("Authorization", format!("Bearer {api_key}"))
            .header("Accept", "application/json");
        return read(ctx, request, &models, now, "API key").await;
    }
    let Some(cookie) = ctx
        .secret("cookie")
        .map(normalize_cookie)
        .filter(|cookie| !cookie.is_empty())
    else {
        return unavailable(
            UsageProviderId::Minimax,
            now,
            "MiniMax session cookie not configured",
            UsageFailureKind::MissingCredentials,
        );
    };
    let cookies = cookie_values(&cookie);
    let Some(_token) = cookie_value(&cookies, AUTH_COOKIE) else {
        return failed(
            UsageProviderId::Minimax,
            now,
            "MiniMax auth cookie not found \u{2014} paste a Cookie header with _token",
            UsageFailureKind::MissingCredentials,
        );
    };
    let group_id = ctx
        .secret("group_id")
        .map(str::to_string)
        .or_else(|| cookie_value(&cookies, GROUP_COOKIE).map(str::to_string));
    let mut request = ctx.client.get(&endpoint).header("Cookie", &cookie);
    let referer = format!("{}{CONSOLE_PATH}", referer_origin(mode));
    request = request
        .header("Accept", "application/json, text/plain, */*")
        .header("Accept-Language", "en-US,en;q=0.9")
        .header("Referer", referer)
        .header("User-Agent", USER_AGENT);
    if let Some(group_id) = group_id {
        request = request.header("X-Group-Id", group_id);
    }
    read(ctx, request, &models, now, "session cookie").await
}

/// Read a `remains` answer and turn refusals into readings.
async fn read(
    ctx: &FetchContext<'_>,
    request: reqwest::RequestBuilder,
    models: &[String],
    now: i64,
    transport: &str,
) -> ProviderUsageSnapshot {
    let not_found = || {
        failed(
            UsageProviderId::Minimax,
            now,
            "MiniMax usage data for the configured model was not found",
            UsageFailureKind::UsageUnavailable,
        )
    };
    let expired = || {
        failed(
            UsageProviderId::Minimax,
            now,
            format!("MiniMax {transport} expired. Replace it in settings."),
            UsageFailureKind::StaleToken,
        )
    };
    let reply = match send(ctx.client, request).await {
        Ok(reply) => reply,
        Err(failure) => {
            return failed(
                UsageProviderId::Minimax,
                now,
                "MiniMax usage request failed",
                failure.kind(),
            );
        }
    };
    if matches!(reply.status, 401 | 403) {
        return expired();
    }
    if reply.status == 429 {
        let mut snapshot = failed(
            UsageProviderId::Minimax,
            now,
            "MiniMax usage fetch was rate-limited",
            UsageFailureKind::RateLimited,
        );
        snapshot.metadata.retry_at_ms = reply.retry_at(now);
        return snapshot;
    }
    if !reply.ok() {
        return failed(
            UsageProviderId::Minimax,
            now,
            format!("MiniMax usage fetch failed ({})", reply.status),
            UsageFailureKind::Server,
        );
    }
    let Some(body) = reply.body.as_ref() else {
        return failed(
            UsageProviderId::Minimax,
            now,
            "Invalid MiniMax usage response",
            UsageFailureKind::Parse,
        );
    };
    if let Some(failure) = base_failure(body) {
        return failure;
    }
    match parse(body, models, now) {
        Some(mut snapshot) => {
            snapshot.metadata.credential_source = Some(transport.to_string());
            snapshot
        }
        None => not_found(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body() -> Value {
        serde_json::json!({"model_remains": [
            {"model_name": "MiniMax-M2.7", "current_interval_remaining_percent": "58.4",
             "start_time": 1900000000000i64, "end_time": 1900003600000i64,
             "current_weekly_remaining_percent": 81.5, "weekly_remains_time": "3600000"},
            {"model_name": "general", "current_interval_remaining_percent": 10,
             "start_time": 1, "end_time": 2}
        ]})
    }

    #[test]
    fn every_site_resolves_to_its_own_origin() {
        assert_eq!(origin("overseas"), OVERSEAS_ORIGIN);
        assert_eq!(origin("cn"), CN_ORIGIN);
        assert_eq!(origin("cn-platform"), CN_PLATFORM_API_ORIGIN);
        assert_eq!(referer_origin("cn-platform"), CN_PLATFORM_REFERER_ORIGIN);
        assert_eq!(origin("unknown"), OVERSEAS_ORIGIN);
    }

    #[test]
    fn the_configured_model_is_reported() {
        let snapshot = parse(&body(), &["general".to_string()], 1).unwrap();
        assert_eq!(snapshot.session.as_ref().unwrap().used_percent, 90.0);
        assert!(snapshot.weekly.is_none());
        let snapshot = parse(&body(), &["MiniMax-M2.7".to_string()], 1_000).unwrap();
        assert_eq!(snapshot.session.as_ref().unwrap().used_percent, 42.0);
        // The week resets some time from now.
        let resets = snapshot.weekly.as_ref().unwrap().resets_at.unwrap();
        assert!(resets > 3_600_000);
        assert!(parse(&body(), &["other".to_string()], 1).is_none());
    }

    #[test]
    fn a_single_model_is_used_without_being_named() {
        let single = serde_json::json!({"model_remains": [{"model_name": "m", "current_interval_remaining_percent": 50, "start_time": 1, "end_time": 2}]});
        assert!(parse(&single, &["general".to_string()], 1).is_some());
    }

    #[test]
    fn pasted_cookies_normalize() {
        assert_eq!(
            normalize_cookie("Cookie: _token=abc; other=1"),
            "_token=abc; other=1"
        );
        assert_eq!(normalize_cookie("  a=b "), "a=b");
        let cookies = cookie_values("_token=t1; minimax_group_id_v2=g9");
        assert_eq!(cookie_value(&cookies, "_token"), Some("t1"));
        assert_eq!(cookie_value(&cookies, "minimax_group_id_v2"), Some("g9"));
    }
}
