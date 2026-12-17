//! Kimi Code usage (Orca `fetchKimiRateLimits`): the CLI's token in
//! `~/.kimi/credentials/<tokenName>.json` against `<base_url>/usages`.

use serde_json::Value;
use sha2::Digest;

use super::{FetchContext, failed, send, unavailable, window};
use crate::usage::credentials::{self as creds, now_ms, to_epoch_ms};
use crate::usage::types::{
    ProviderUsageSnapshot, RateLimitWindow, UsageFailureKind, UsageProviderId, UsageStatus,
};

const DEFAULT_BASE_URL: &str = "https://api.kimi.com/coding/v1";
const DEFAULT_OAUTH_HOST: &str = "https://auth.kimi.com";
const SESSION_MINUTES: u32 = 300;
const WEEK_MINUTES: u32 = 10080;
const MONTH_MINUTES: u32 = 43200;
const NOT_SIGNED_IN: &str = "Not signed in to Kimi Code";

/// Where a Kimi installation keeps its account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Endpoint {
    pub usage_url: String,
    /// The credentials file is named after how the endpoints were set.
    pub token_name: String,
}

fn trim_slashes(value: &str) -> &str {
    value.trim_end_matches('/')
}

fn base_url(config: Option<&str>, env_base: Option<&str>) -> String {
    match (env_base, config) {
        (Some(base), _) => trim_slashes(base).to_string(),
        (None, Some(base)) => trim_slashes(base).to_string(),
        (None, None) => DEFAULT_BASE_URL.to_string(),
    }
}

fn oauth_host(config: Option<&str>, env_host: Option<&str>, env_base: Option<&str>) -> String {
    match env_host {
        Some(host) => trim_slashes(host).to_string(),
        None if env_base.is_some() => DEFAULT_OAUTH_HOST.to_string(),
        None => config
            .map(trim_slashes)
            .unwrap_or(DEFAULT_OAUTH_HOST)
            .to_string(),
    }
}

/// The `managed:kimi-code` provider of `~/.kimi/config.toml`.
pub(super) fn managed_provider(config: &str) -> Option<(Option<String>, Option<String>)> {
    let value: toml::Value = toml::from_str(config).ok()?;
    let provider = value.get("providers")?.get("managed:kimi-code")?;
    let field = |name: &str| {
        provider
            .get(name)
            .and_then(toml::Value::as_str)
            .map(str::to_string)
    };
    Some((field("base_url"), field("oauth_host")))
}

/// Resolve the API and the credentials file name the way the CLI does: the
/// default pair is `kimi-code`; any other pair is named after its hash.
pub(super) fn endpoint(
    config: Option<&str>,
    env_base: Option<&str>,
    env_host: Option<&str>,
) -> Endpoint {
    let (config_base, config_host) = config.and_then(managed_provider).unwrap_or((None, None));
    let base = base_url(config_base.as_deref(), env_base);
    let host = oauth_host(config_host.as_deref(), env_host, env_base);
    let default_pair = host == DEFAULT_OAUTH_HOST && base == DEFAULT_BASE_URL;
    let token_name = if default_pair {
        "kimi-code".to_string()
    } else {
        let key = format!("{{\"oauthHost\":\"{host}\",\"baseUrl\":\"{base}\"}}");
        let digest = sha2::Sha256::digest(key.as_bytes());
        let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        format!("kimi-code-env-{}", &hex[..16])
    };
    Endpoint {
        usage_url: format!("{base}/usages"),
        token_name,
    }
}

/// `duration` + `timeUnit`, in minutes.
fn window_minutes(window: Option<&Value>) -> Option<u32> {
    let duration = creds::number(window?.get("duration")?)?;
    let unit = window?
        .get("timeUnit")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_ascii_uppercase();
    let minutes = if unit.contains("MINUTE") {
        duration
    } else if unit.contains("HOUR") {
        duration * 60.0
    } else if unit.contains("DAY") {
        duration * 60.0 * 24.0
    } else if unit.contains("SECOND") {
        (duration / 60.0).round()
    } else {
        duration
    };
    (minutes.is_finite() && minutes > 0.0).then_some(minutes as u32)
}

fn reset_time(value: &Value, keys: [&str; 2]) -> Option<i64> {
    keys.iter()
        .find_map(|key| value.get(key))
        .and_then(to_epoch_ms)
}

/// `limit` / `used` (or `limit - remaining`) in a `minutes` window.
fn used_over_limit(detail: Option<&Value>, minutes: u32) -> Option<RateLimitWindow> {
    let detail = detail?;
    let limit = creds::number(detail.get("limit")?)?;
    let used = detail.get("used").and_then(creds::number).or_else(|| {
        detail
            .get("remaining")
            .and_then(creds::number)
            .map(|remaining| limit - remaining)
    })?;
    (limit > 0.0).then(|| {
        window(
            used / limit * 100.0,
            minutes,
            reset_time(detail, ["resetTime", "resetAt"]),
        )
    })
}

fn ratio_window(value: Option<&Value>, minutes: u32) -> Option<RateLimitWindow> {
    let ratio = creds::number(value?.get("used_ratio")?)?;
    Some(window(
        ratio * 100.0,
        minutes,
        value
            .and_then(|v| v.get("reset_time"))
            .and_then(to_epoch_ms),
    ))
}

/// The `usages` body: a weekly allowance, the session limit closest to
/// five hours, and the monthly total when the plan has one.
pub(super) fn parse(body: &Value) -> ProviderUsageSnapshot {
    let now = now_ms();
    let mut snapshot = ProviderUsageSnapshot::empty(UsageProviderId::Kimi, now);
    snapshot.weekly = used_over_limit(body.get("usage"), WEEK_MINUTES);
    let mut best: Option<RateLimitWindow> = None;
    if let Some(limits) = body.get("limits").and_then(Value::as_array) {
        for limit in limits {
            let Some(minutes) = window_minutes(limit.get("window")) else {
                continue;
            };
            let Some(found) = used_over_limit(limit.get("detail"), minutes) else {
                continue;
            };
            let closer = best.as_ref().is_none_or(|best| {
                minutes.abs_diff(SESSION_MINUTES) < best.window_minutes.abs_diff(SESSION_MINUTES)
            });
            if closer {
                best = Some(found);
            }
        }
    }
    snapshot.session = best;
    snapshot.monthly = ratio_window(body.pointer("/usages/limit_month_total"), MONTH_MINUTES);
    snapshot.metadata.source = Some("oauth".into());
    if snapshot.has_data() {
        snapshot.status = UsageStatus::Ok;
        snapshot.metadata.last_successful_source = Some("oauth".into());
    } else {
        snapshot.status = UsageStatus::Error;
        snapshot.error = Some("Kimi usage response did not include quota windows".into());
        snapshot.metadata.failure_kind = Some(UsageFailureKind::Parse);
    }
    snapshot
}

pub(super) async fn fetch(ctx: &FetchContext<'_>) -> ProviderUsageSnapshot {
    let now = now_ms();
    let home = ctx.env.home_dir("KIMI_HOME", ".kimi");
    let config = std::fs::read_to_string(home.join("config.toml")).ok();
    let endpoint = endpoint(
        config.as_deref(),
        ctx.env.get("KIMI_CODE_BASE_URL").as_deref(),
        ctx.env
            .get("KIMI_CODE_OAUTH_HOST")
            .or_else(|| ctx.env.get("KIMI_OAUTH_HOST"))
            .as_deref(),
    );
    let credentials_path = home
        .join("credentials")
        .join(format!("{}.json", endpoint.token_name));
    if !credentials_path.is_file() {
        return unavailable(
            UsageProviderId::Kimi,
            now,
            NOT_SIGNED_IN,
            UsageFailureKind::MissingCredentials,
        );
    }
    let parse_credentials = || -> Option<(String, i64)> {
        let value = creds::read_json(&credentials_path)?;
        let token = value.get("access_token")?.as_str()?.to_string();
        let expires = value.get("expires_at")?.as_i64()?;
        Some((token, expires))
    };
    let Some((access_token, expires_at)) = parse_credentials() else {
        return failed(
            UsageProviderId::Kimi,
            now,
            "Kimi credentials file is invalid",
            UsageFailureKind::Parse,
        );
    };
    // The CLI refreshes its token itself; an expired one waits for that.
    if expires_at - now / 1000 <= 5 {
        return failed(
            UsageProviderId::Kimi,
            now,
            "Kimi session expired \u{2014} run kimi on this computer, then retry usage.",
            UsageFailureKind::DelegatedRefreshRequired,
        );
    }
    let reply = match send(
        ctx.client,
        ctx.client
            .get(&endpoint.usage_url)
            .header("Authorization", format!("Bearer {access_token}"))
            .header("Accept", "application/json"),
    )
    .await
    {
        Ok(reply) => reply,
        Err(failure) => {
            return failed(
                UsageProviderId::Kimi,
                now,
                "Kimi usage request failed",
                failure.kind(),
            );
        }
    };
    if reply.status == 401 || reply.status == 403 {
        return failed(
            UsageProviderId::Kimi,
            now,
            format!("Kimi usage request unauthorized (HTTP {})", reply.status),
            UsageFailureKind::StaleToken,
        );
    }
    if !reply.ok() {
        return failed(
            UsageProviderId::Kimi,
            now,
            format!("Kimi usage request failed (HTTP {})", reply.status),
            UsageFailureKind::Server,
        );
    }
    let Some(body) = reply.body else {
        return failed(
            UsageProviderId::Kimi,
            now,
            "Kimi usage response could not be parsed",
            UsageFailureKind::Parse,
        );
    };
    parse(&body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_endpoints_use_the_plain_token_name() {
        let found = endpoint(None, None, None);
        assert_eq!(found.token_name, "kimi-code");
        assert_eq!(found.usage_url, "https://api.kimi.com/coding/v1/usages");
    }

    #[test]
    fn custom_endpoints_are_named_after_their_hash() {
        let found = endpoint(
            None,
            Some("https://proxy.example/v1/"),
            Some("https://auth.example"),
        );
        assert_eq!(found.usage_url, "https://proxy.example/v1/usages");
        assert!(found.token_name.starts_with("kimi-code-env-"));
        assert_eq!(found.token_name.len(), "kimi-code-env-".len() + 16);
        // Same inputs, same file: the name is stable.
        assert_eq!(
            found,
            endpoint(
                None,
                Some("https://proxy.example/v1"),
                Some("https://auth.example")
            )
        );
        // The environment wins over the config file.
        let config =
            "[providers.\"managed:kimi-code\"]\nbase_url = \"https://config.example/v1\"\n";
        assert_eq!(
            endpoint(Some(config), Some("https://env.example/v1"), None).usage_url,
            "https://env.example/v1/usages"
        );
        assert_eq!(
            endpoint(Some(config), None, None).usage_url,
            "https://config.example/v1/usages"
        );
    }

    #[test]
    fn usage_response_windows_parse() {
        let body = serde_json::json!({
            "usage": {"limit": 1000, "remaining": 800},
            "limits": [
                {"window": {"duration": 5, "timeUnit": "HOUR"}, "detail": {"limit": 100, "used": 50, "resetTime": 1900000000}},
                {"window": {"duration": 7, "timeUnit": "DAY"}, "detail": {"limit": 100, "used": 90}}
            ],
            "usages": {"limit_month_total": {"used_ratio": 0.25}}
        });
        let snapshot = parse(&body);
        assert_eq!(snapshot.status, UsageStatus::Ok);
        assert_eq!(snapshot.weekly.as_ref().unwrap().used_percent, 20.0);
        assert_eq!(snapshot.session.as_ref().unwrap().window_minutes, 300);
        assert_eq!(
            snapshot.session.as_ref().unwrap().resets_at,
            Some(1_900_000_000_000)
        );
        assert_eq!(snapshot.monthly.as_ref().unwrap().used_percent, 25.0);
        let empty = parse(&serde_json::json!({}));
        assert_eq!(empty.status, UsageStatus::Error);
        assert!(!empty.has_data());
    }
}
