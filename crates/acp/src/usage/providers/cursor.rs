//! Cursor usage (Orca `fetchCursorRateLimits`): the Cursor sign-in — the
//! CLI's `auth.json` (or the OS keyring it points at), the macOS Keychain,
//! or the IDE's `state.vscdb` — against `cursor.com/api/usage-summary`.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::{FetchContext, HttpFailure, HttpReply, failed, percent_of, send, text, unavailable};
use crate::usage::credentials::{
    self as creds, KeychainRead, jwt_claims, now_ms, read_keychain, to_epoch_ms,
};
use crate::usage::types::{
    ProviderUsageSnapshot, RateLimitBucket, RateLimitWindow, UsageFailureKind, UsageProviderId,
    UsageStatus,
};

const ORIGIN: &str = "https://cursor.com";
const SUMMARY_URL: &str = "https://cursor.com/api/usage-summary";
const PERIOD_URL: &str = "https://cursor.com/api/dashboard/get-current-period-usage";
const LEGACY_URL: &str = "https://cursor.com/api/usage";
const MONTH_MINUTES: u32 = 43200;
/// A period longer than this (27 days) is not a monthly cycle.
const MAX_PERIOD_MINUTES: i64 = 38880;
const NOT_SIGNED_IN: &str =
    "No Cursor sign-in on this computer \u{2014} sign in with Cursor IDE or `cursor-agent login`";
const EXPIRED: &str = "Cursor sign-in expired \u{2014} run `cursor-agent login` again";
const CURSOR_MODELS: &str = "Cursor Models";
const OTHER_MODELS: &str = "Other Models";
const ON_DEMAND: &str = "On-demand";
const ENCRYPTED_PREFIX: &str = "cursor-safe-storage:v1:";

/// A Cursor sign-in: the access token and who it is for.
#[derive(Debug, Clone)]
pub(super) struct Session {
    pub raw: String,
    pub subject: String,
    pub expires_at: Option<i64>,
    /// `keychain`, `cli` or `desktop`: where the token was read from.
    pub source: &'static str,
}

/// Whether a token is a session: a JWT that names a subject.
pub(super) fn session_from(raw: &str, source: &'static str) -> Option<Session> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let claims = jwt_claims(raw)?;
    let subject = claims.get("sub")?.as_str()?.trim().to_string();
    (!subject.is_empty()).then(|| Session {
        raw: raw.to_string(),
        subject,
        expires_at: claims.get("exp").and_then(creds::to_epoch_ms),
        source,
    })
}

impl Session {
    fn expired(&self, now: i64) -> bool {
        self.expires_at.is_some_and(|at| at <= now)
    }

    /// The cookie cursor.com's dashboard sends: `<subject>::<token>`.
    fn cookie(&self) -> String {
        format!(
            "WorkosCursorSessionToken={}%3A%3A{}",
            creds::urlencode(&self.subject),
            creds::urlencode(&self.raw)
        )
    }

    fn provenance(&self) -> String {
        use sha2::Digest;
        let digest = sha2::Sha256::digest(self.subject.as_bytes());
        digest
            .iter()
            .take(6)
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }
}

/// A plan allowance: `used` / `limit`, with the percentages Cursor sends.
fn used_limit_percent(value: &Value, fallback_key: &str) -> Option<f64> {
    let used = creds::number(value.get("used")?)?;
    let limit = creds::number(value.get("limit")?)?;
    if limit > 0.0 {
        return Some(used / limit * 100.0);
    }
    creds::number(value.get(fallback_key)?)
}

fn cycle_minutes(start: i64, end: i64) -> u32 {
    if end <= start {
        MONTH_MINUTES
    } else {
        (((end - start) / 60_000).max(1)) as u32
    }
}

/// `Mar 17`, as a cycle end is shown.
fn day_label(at: Option<i64>) -> Option<String> {
    let at = chrono::DateTime::from_timestamp_millis(at?)?;
    Some(at.format("%b %-d").to_string())
}

/// The usage summary as monthly + per-allowance buckets.
pub(super) fn parse_summary(body: &Value) -> Summary {
    let start = body.get("billingCycleStart").and_then(to_epoch_ms);
    let end = body.get("billingCycleEnd").and_then(to_epoch_ms);
    let minutes = match (start, end) {
        (Some(start), Some(end)) => cycle_minutes(start, end),
        _ => MONTH_MINUTES,
    };
    let resets_at = end.filter(|end| end > &0);
    let label = day_label(resets_at);
    let to_window = |used_percent: f64| RateLimitWindow {
        used_percent: creds::clamp_percent(used_percent),
        window_minutes: minutes,
        resets_at,
        reset_description: label.clone(),
    };
    let to_bucket = |name: &str, used_percent: f64| RateLimitBucket {
        name: name.to_string(),
        used_percent: creds::clamp_percent(used_percent),
        window_minutes: minutes,
        resets_at,
        reset_description: label.clone(),
        ..Default::default()
    };
    let individual = body.get("individualUsage");
    let plan = individual.and_then(|usage| usage.get("plan"));
    let overall = individual.and_then(|usage| usage.get("overall"));
    // The plan's numbers, unless the plan is off and the overall is not.
    let primary = match (plan, overall) {
        (Some(plan), Some(overall))
            if plan.get("enabled").and_then(Value::as_bool) == Some(false)
                && overall.get("enabled").and_then(Value::as_bool) == Some(true) =>
        {
            Some(overall)
        }
        (plan, overall) => plan.or(overall),
    };
    let primary_enabled =
        primary.is_some_and(|value| value.get("enabled").and_then(Value::as_bool) != Some(false));
    let mut buckets = Vec::new();
    if primary_enabled {
        if let Some(percent) =
            primary.and_then(|value| creds::number(value.get("autoPercentUsed")?))
        {
            buckets.push(to_bucket(CURSOR_MODELS, percent));
        }
        if let Some(percent) = primary.and_then(|value| creds::number(value.get("apiPercentUsed")?))
        {
            buckets.push(to_bucket(OTHER_MODELS, percent));
        }
    }
    let on_demand = individual.and_then(|usage| usage.get("onDemand"));
    if let Some(percent) = on_demand
        .filter(|value| value.get("enabled").and_then(Value::as_bool) == Some(true))
        .and_then(|value| used_limit_percent(value, "totalPercentUsed"))
    {
        buckets.push(to_bucket(ON_DEMAND, percent));
    }
    let monthly = if primary_enabled {
        primary
            .and_then(|value| creds::number(value.get("totalPercentUsed")?))
            .or_else(|| primary.and_then(|value| used_limit_percent(value, "totalPercentUsed")))
    } else {
        None
    };
    let period_minutes = if end.is_some_and(|end| start.is_some_and(|start| end > start)) {
        Some(minutes as i64)
    } else {
        None
    };
    Summary {
        monthly: monthly.map(to_window),
        buckets,
        plan_type: text(body, "membershipType").map(str::to_string),
        is_unlimited: body.get("isUnlimited").and_then(Value::as_bool) == Some(true),
        period_minutes,
    }
}

#[derive(Debug, Default)]
pub(super) struct Summary {
    pub monthly: Option<RateLimitWindow>,
    pub buckets: Vec<RateLimitBucket>,
    pub plan_type: Option<String>,
    pub is_unlimited: bool,
    /// `Some` only when the body named a real billing cycle.
    pub period_minutes: Option<i64>,
}

impl Summary {
    fn reading(&self, provider_at: i64) -> ProviderUsageSnapshot {
        let mut snapshot = ProviderUsageSnapshot::empty(UsageProviderId::Cursor, provider_at);
        snapshot.status = UsageStatus::Ok;
        snapshot.monthly = self.monthly.clone();
        snapshot.buckets = self.buckets.clone();
        snapshot.plan_type = self.plan_type.clone();
        snapshot
    }
}

/// `get-current-period-usage`: the plan's numbers for the billing cycle.
pub(super) fn parse_period(body: &Value) -> Option<Summary> {
    let start = body.get("billingCycleStart").and_then(to_epoch_ms)?;
    let end = body.get("billingCycleEnd").and_then(to_epoch_ms)?;
    (end > start).then(|| {
        let mut summary = parse_summary(&json!({
            "billingCycleStart": start,
            "billingCycleEnd": end,
            "individualUsage": {"plan": body.get("planUsage").cloned().unwrap_or(Value::Null)}
        }));
        summary.plan_type = None;
        summary
    })
}

/// The legacy per-model usage table: one bucket, the largest allowance.
pub(super) fn parse_legacy(body: &Value) -> Option<RateLimitWindow> {
    let mut best: Option<(f64, f64)> = None;
    if let Some(models) = body.as_object() {
        for value in models.values() {
            let (Some(limit), Some(used)) = (
                value.get("maxRequestUsage").and_then(creds::number),
                value.get("numRequests").and_then(creds::number),
            ) else {
                continue;
            };
            if limit <= 0.0 {
                continue;
            }
            if best.is_none_or(|(_, best_limit)| limit > best_limit) {
                best = Some((used, limit));
            }
        }
    }
    let (used, limit) = best?;
    let start_of_month = body.get("startOfMonth").and_then(to_epoch_ms)?;
    let reset = chrono::DateTime::from_timestamp_millis(start_of_month)?;
    // The same day in the next month, clipped to its length.
    let next = reset
        .checked_add_months(chrono::Months::new(1))
        .unwrap_or(reset);
    Some(RateLimitWindow {
        used_percent: creds::clamp_percent(used / limit * 100.0),
        window_minutes: MONTH_MINUTES,
        resets_at: Some(next.timestamp_millis()),
        reset_description: day_label(Some(next.timestamp_millis())),
    })
}

async fn request(
    ctx: &FetchContext<'_>,
    session: &Session,
    url: &str,
    post: bool,
) -> Result<HttpReply, HttpFailure> {
    let mut request = ctx
        .client
        .request(
            if post {
                reqwest::Method::POST
            } else {
                reqwest::Method::GET
            },
            url,
        )
        .header("Cookie", session.cookie())
        .header("Accept", "application/json")
        .header("Origin", ORIGIN)
        .header("Referer", format!("{ORIGIN}/dashboard"));
    if post {
        request = request
            .header("Content-Type", "application/json")
            .body("{}");
    }
    send(ctx.client, request).await
}

fn reply_failure(session: &Session, reply: &HttpReply, now: i64) -> Option<ProviderUsageSnapshot> {
    let kind = match reply.status {
        401 => UsageFailureKind::StaleToken,
        429 => UsageFailureKind::RateLimited,
        _ => UsageFailureKind::Server,
    };
    if !matches!(reply.status, 401 | 429 | 500..=599) {
        return None;
    }
    let message = match kind {
        UsageFailureKind::StaleToken => EXPIRED.to_string(),
        UsageFailureKind::RateLimited => "Cursor usage is rate limited right now".to_string(),
        _ => format!("Cursor usage request failed (HTTP {})", reply.status),
    };
    let mut snapshot = failed(UsageProviderId::Cursor, now, message, kind);
    if kind == UsageFailureKind::RateLimited {
        snapshot.metadata.retry_at_ms = reply.retry_at(now);
    }
    Some(with_session(snapshot, session))
}

fn with_session(mut snapshot: ProviderUsageSnapshot, session: &Session) -> ProviderUsageSnapshot {
    snapshot.metadata.source = Some(
        if session.source == "desktop" {
            "web"
        } else {
            "cli"
        }
        .into(),
    );
    snapshot.metadata.credential_source = Some(session.source.to_string());
    snapshot.metadata.auth_provenance = Some(session.provenance());
    snapshot
}

enum Read {
    Missing,
    Expired(Session),
    Error(String),
    Ok(Session),
}

/// The desktop IDE's token, from a copy of its `state.vscdb`.
async fn desktop_token(db_path: &Path) -> Result<Option<String>, String> {
    if !db_path.is_file() {
        return Ok(None);
    }
    let scratch = std::env::temp_dir().join(format!("autonomics-cursor-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&scratch).map_err(|e| format!("copy Cursor state: {e}"))?;
    let copy = scratch.join("state.vscdb");
    let outcome = async {
        std::fs::copy(db_path, &copy).map_err(|e| format!("copy Cursor state: {e}"))?;
        // A WAL beside the database holds its newest rows.
        let wal_path = PathBuf::from(format!("{}-wal", db_path.display()));
        if wal_path.is_file() {
            std::fs::copy(&wal_path, scratch.join("state.vscdb-wal"))
                .map_err(|e| format!("copy Cursor state: {e}"))?;
        }
        let db_path = copy.display().to_string();
        let db = turso::Builder::new_local(&db_path)
            .build()
            .await
            .map_err(|e| format!("open Cursor state: {e}"))?;
        let conn = db
            .connect()
            .map_err(|e| format!("open Cursor state: {e}"))?;
        let mut rows = conn
            .query(
                "SELECT value FROM ItemTable WHERE key = 'cursorAuth/accessToken'",
                (),
            )
            .await
            .map_err(|e| format!("read Cursor state: {e}"))?;
        match rows
            .next()
            .await
            .map_err(|e| format!("read Cursor state: {e}"))?
        {
            Some(row) => Ok(row.get_value(0).ok().and_then(|value| match value {
                turso::Value::Text(text) => Some(text),
                _ => None,
            })),
            None => Ok(None),
        }
    }
    .await;
    let _ = std::fs::remove_dir_all(&scratch);
    outcome
}

fn stored_access_token(auth: &Value) -> Option<String> {
    auth.get("accessToken")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .map(str::to_string)
}

async fn read_session(ctx: &FetchContext<'_>) -> Read {
    let now = now_ms();
    let mut expired: Option<Session> = None;
    let mut errors = Vec::new();
    let config_dir = ctx.env.xdg_dir("CURSOR_CONFIG_DIR", "cursor");
    let cli_auth = config_dir.join("auth.json");
    let cli_auth = creds::read_json(&cli_auth).or_else(|| {
        let alt = ctx
            .env
            .xdg_dir("CURSOR_CONFIG_DIR", "Cursor")
            .join("auth.json");
        creds::read_json(&alt)
    });
    let auth = cli_auth.as_ref().and_then(auth_entry);
    // 1. The CLI's own file, plain.
    if let Some(token) = auth.as_ref().and_then(stored_access_token) {
        if let Some(session) = session_from(&token, "cli") {
            if !session.expired(now) {
                return Read::Ok(session);
            }
            expired = Some(session);
        }
    }
    // 2. The token the CLI keeps in the OS keyring.
    if auth.as_ref().is_some_and(|value| {
        value.get("storedIn").and_then(Value::as_str) == Some("os-secret-store")
    }) {
        match read_keychain("cursor-credentials", Some("cursor-user")).await {
            KeychainRead::Secret(secret) => {
                let token = serde_json::from_str::<Value>(&secret)
                    .ok()
                    .and_then(|value| stored_access_token(&value))
                    .unwrap_or(secret);
                if let Some(session) = session_from(&token, "cli") {
                    if session.expired(now) {
                        expired = Some(session);
                    } else {
                        return Read::Ok(session);
                    }
                }
            }
            KeychainRead::Unavailable => {
                errors.push("Unable to read the Cursor login from your Linux keyring".to_string())
            }
            KeychainRead::Missing | KeychainRead::ToolMissing => {}
        }
    }
    // 3. The macOS Keychain.
    #[cfg(target_os = "macos")]
    match read_keychain("cursor-access-token", Some("cursor-user")).await {
        KeychainRead::Secret(token) => {
            if let Some(session) = session_from(&token, "keychain") {
                if !session.expired(now) {
                    return Read::Ok(session);
                }
                expired = Some(session);
            }
        }
        KeychainRead::Unavailable => {
            errors.push("Unable to read the Cursor login from the macOS Keychain".to_string())
        }
        KeychainRead::Missing | KeychainRead::ToolMissing => {}
    }
    // 4. The desktop IDE.
    let state_db = if cfg!(target_os = "macos") {
        ctx.env
            .home
            .join("Library/Application Support/Cursor/User/globalStorage/state.vscdb")
    } else {
        ctx.env
            .xdg_dir("XDG_CONFIG_HOME", "Cursor")
            .join("User/globalStorage/state.vscdb")
    };
    match desktop_token(&state_db).await {
        Ok(Some(stored)) if stored.starts_with(ENCRYPTED_PREFIX) => {
            return Read::Error(
                "Unable to read the Cursor IDE login: it is protected by Windows DPAPI".to_string(),
            );
        }
        Ok(Some(stored)) => {
            let token = serde_json::from_str::<Value>(&stored)
                .ok()
                .and_then(|value| stored_access_token(&value))
                .unwrap_or(stored);
            if let Some(session) = session_from(&token, "desktop") {
                if !session.expired(now) {
                    return Read::Ok(session);
                }
                expired = Some(session);
            }
        }
        Ok(None) => {}
        Err(error) => return Read::Error(error),
    }
    if let Some(session) = expired {
        return Read::Expired(session);
    }
    match errors.into_iter().next() {
        Some(error) => Read::Error(error),
        None => Read::Missing,
    }
}

/// A Cursor CLI `auth.json`: it holds a token, or says the keyring does.
fn auth_entry(value: &Value) -> Option<Value> {
    (value.get("accessToken").is_some() || value.get("storedIn").is_some()).then(|| value.clone())
}

pub(super) async fn fetch(ctx: &FetchContext<'_>) -> ProviderUsageSnapshot {
    let now = now_ms();
    let session = match read_session(ctx).await {
        Read::Ok(session) => session,
        Read::Missing => {
            return unavailable(
                UsageProviderId::Cursor,
                now,
                NOT_SIGNED_IN,
                UsageFailureKind::MissingCredentials,
            );
        }
        Read::Expired(session) => {
            return with_session(
                failed(
                    UsageProviderId::Cursor,
                    now,
                    EXPIRED,
                    UsageFailureKind::StaleToken,
                ),
                &session,
            );
        }
        Read::Error(message) => {
            return failed(
                UsageProviderId::Cursor,
                now,
                message,
                UsageFailureKind::KeychainUnavailable,
            );
        }
    };
    let summary = match request(ctx, &session, SUMMARY_URL, false).await {
        Ok(reply) if reply.ok() => reply.body.as_ref().map(parse_summary).unwrap_or_default(),
        Ok(reply) => {
            if let Some(snapshot) = reply_failure(&session, &reply, now) {
                return snapshot;
            }
            return with_session(
                failed(
                    UsageProviderId::Cursor,
                    now,
                    "Cursor usage request failed",
                    UsageFailureKind::Server,
                ),
                &session,
            );
        }
        Err(_) => {
            return with_session(
                failed(
                    UsageProviderId::Cursor,
                    now,
                    "Cursor usage request failed",
                    UsageFailureKind::Network,
                ),
                &session,
            );
        }
    };
    let unified = summary
        .plan_type
        .as_deref()
        .is_some_and(|plan| plan.starts_with("unified_"));
    let rate_buckets: Vec<_> = summary
        .buckets
        .iter()
        .filter(|bucket| bucket.name != ON_DEMAND)
        .collect();
    let untouched = !summary.is_unlimited
        && !rate_buckets.is_empty()
        && rate_buckets.iter().all(|bucket| bucket.used_percent == 0.0);
    let mut reading = summary.reading(now);
    if unified || untouched {
        if let Ok(reply) = request(ctx, &session, PERIOD_URL, true).await {
            if reply.ok() {
                if let Some(period) = reply.body.as_ref().and_then(parse_period) {
                    if unified
                        || period
                            .period_minutes
                            .is_some_and(|minutes| minutes < MAX_PERIOD_MINUTES)
                    {
                        reading.monthly = period.monthly.or(reading.monthly);
                        reading.buckets = period
                            .buckets
                            .into_iter()
                            .chain(
                                summary
                                    .buckets
                                    .iter()
                                    .filter(|b| b.name == ON_DEMAND)
                                    .cloned(),
                            )
                            .collect();
                    }
                }
            } else if let Some(snapshot) = reply_failure(&session, &reply, now) {
                return snapshot;
            }
        }
    }
    if reading.monthly.is_none() && reading.buckets.is_empty() {
        let url = format!("{LEGACY_URL}?user={}", creds::urlencode(&session.subject));
        match request(ctx, &session, &url, false).await {
            Ok(reply) if reply.ok() => {
                reading.monthly = reply.body.as_ref().and_then(parse_legacy);
            }
            Ok(reply) => {
                if let Some(snapshot) = reply_failure(&session, &reply, now) {
                    return snapshot;
                }
            }
            Err(_) => {}
        }
    }
    if !reading.has_data() && !summary.is_unlimited {
        let mut snapshot = unavailable(
            UsageProviderId::Cursor,
            now,
            "Cursor reported no usage allowance for this account",
            UsageFailureKind::UsageUnavailable,
        );
        snapshot.plan_type = summary.plan_type;
        return with_session(snapshot, &session);
    }
    with_session(reading, &session)
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;

    fn summary_body() -> Value {
        json!({
            "billingCycleStart": "2030-03-01T00:00:00Z",
            "billingCycleEnd": "2030-04-01T00:00:00Z",
            "membershipType": "pro",
            "individualUsage": {
                "plan": {"enabled": true, "autoPercentUsed": 62.5, "apiPercentUsed": 10, "totalPercentUsed": 55},
                "onDemand": {"enabled": true, "used": 3, "limit": 30}
            }
        })
    }

    #[test]
    fn usage_summary_becomes_buckets_and_a_month() {
        let summary = parse_summary(&summary_body());
        assert_eq!(summary.plan_type.as_deref(), Some("pro"));
        let names: Vec<&str> = summary.buckets.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(names, vec!["Cursor Models", "Other Models", "On-demand"]);
        assert_eq!(summary.buckets[2].used_percent, 10.0);
        assert_eq!(summary.monthly.as_ref().unwrap().used_percent, 55.0);
        assert_eq!(
            summary
                .monthly
                .as_ref()
                .unwrap()
                .reset_description
                .as_deref(),
            Some("Apr 1")
        );
        assert_eq!(summary.period_minutes, Some(31 * 24 * 60));
    }

    #[test]
    fn a_disabled_plan_falls_back_to_the_overall_numbers() {
        let mut body = summary_body();
        body["individualUsage"]["plan"]["enabled"] = json!(false);
        body["individualUsage"]["overall"] =
            json!({"enabled": true, "totalPercentUsed": 12, "autoPercentUsed": 4});
        let summary = parse_summary(&body);
        let names: Vec<&str> = summary.buckets.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(names, vec!["Cursor Models", "On-demand"]);
        assert_eq!(summary.buckets[0].used_percent, 4.0);
        assert_eq!(summary.monthly.as_ref().unwrap().used_percent, 12.0);
    }

    #[test]
    fn period_and_legacy_answers_parse() {
        let period = parse_period(&json!({
            "billingCycleStart": 1900000000000i64, "billingCycleEnd": 1900000000000i64 + 86_400_000 * 30,
            "planUsage": {"enabled": true, "totalPercentUsed": 21}
        }))
        .unwrap();
        assert_eq!(period.monthly.as_ref().unwrap().used_percent, 21.0);
        assert!(parse_period(&json!({"planUsage": {}})).is_none());
        let legacy = parse_legacy(&json!({
            "startOfMonth": 1900000000000i64,
            "gpt-4": {"numRequests": 10, "maxRequestUsage": 50},
            "gpt-3.5": {"numRequests": 5, "maxRequestUsage": 500}
        }))
        .unwrap();
        assert_eq!(legacy.used_percent, 1.0, "the widest allowance stands in");
        assert!(legacy.resets_at.unwrap() > 1900000000000);
    }

    #[test]
    fn sessions_need_a_subject_and_cookies_encode_it() {
        let token = format!(
            "h.{}.s",
            creds::B64.encode(br#"{"sub":"user#1","exp":1900000000}"#)
        );
        let session = session_from(&token, "cli").unwrap();
        assert_eq!(session.subject, "user#1");
        assert!(
            session
                .cookie()
                .starts_with("WorkosCursorSessionToken=user%231%3A%3Ah.")
        );
        assert!(session.expired(1_900_000_000_001));
        assert!(!session.expired(1));
        assert!(session_from("no-json-here", "cli").is_none());
        assert!(session_from("", "cli").is_none());
    }
}
