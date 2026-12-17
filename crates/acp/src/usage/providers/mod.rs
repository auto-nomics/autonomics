//! The 13 provider fetchers (Orca `main-lazy-vault-usage`). Each reads the
//! account this machine is signed into, the way that harness's own CLI does.

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::Value;

use super::credentials::UsageEnv;
use super::types::{
    AccountUsagePreferences, ProviderUsageSnapshot, RateLimitWindow, UsageFailureKind,
    UsageProviderId, UsageStatus,
};

mod antigravity;
mod claude;
mod codex;
mod copilot;
mod cursor;
mod deepseek;
mod gemini;
mod grok;
mod kimi;
mod minimax;
mod muse;
mod opencode_go;
mod zcode;

/// One provider's inputs: the shared HTTP client, the host environment and
/// the optional secrets the user saved in the vault.
pub(crate) struct FetchContext<'a> {
    pub client: &'a reqwest::Client,
    pub env: &'a UsageEnv,
    pub prefs: &'a AccountUsagePreferences,
    pub secrets: &'a BTreeMap<String, String>,
}

impl FetchContext<'_> {
    /// A saved secret field; blank values count as absent.
    pub(crate) fn secret(&self, field: &str) -> Option<&str> {
        self.secrets
            .get(field)
            .map(String::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
    }
}

/// A response that arrived, whatever its status.
#[derive(Debug, Clone)]
pub(crate) struct HttpReply {
    pub status: u16,
    pub retry_after: Option<u64>,
    pub body: Option<Value>,
    pub text: String,
}

impl HttpReply {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// When a 429 says to come back, as epoch milliseconds.
    pub fn retry_at(&self, now: i64) -> Option<i64> {
        self.retry_after.map(|secs| now + secs as i64 * 1000)
    }
}

/// A request that did not produce a response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HttpFailure {
    Network,
    Parse,
}

impl HttpFailure {
    pub fn kind(self) -> UsageFailureKind {
        match self {
            HttpFailure::Network => UsageFailureKind::Network,
            HttpFailure::Parse => UsageFailureKind::Parse,
        }
    }
}

pub(crate) const HTTP_TIMEOUT: Duration = Duration::from_secs(15);

/// Send `request` and read a bounded body. A body that is not JSON still
/// answers with `text` set and `body` unset.
pub(crate) async fn send(
    _client: &reqwest::Client,
    request: reqwest::RequestBuilder,
) -> Result<HttpReply, HttpFailure> {
    let mut response = request
        .timeout(HTTP_TIMEOUT)
        .send()
        .await
        .map_err(|_| HttpFailure::Network)?;
    let status = response.status().as_u16();
    let retry_after = super::credentials::retry_after_secs(
        response
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok()),
    );
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| HttpFailure::Network)? {
        if bytes.len() + chunk.len() > MAX_BODY_BYTES {
            return Err(HttpFailure::Parse);
        }
        bytes.extend_from_slice(&chunk);
    }
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let body = serde_json::from_slice(&bytes).ok();
    Ok(HttpReply {
        status,
        retry_after,
        body,
        text,
    })
}

const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;

// ── snapshot constructors ──────────────────────────────────────────

pub(crate) fn ok(provider: UsageProviderId, now: i64) -> ProviderUsageSnapshot {
    let mut snapshot = ProviderUsageSnapshot::empty(provider, now);
    snapshot.status = UsageStatus::Ok;
    snapshot
}

/// The account is not usable here: not signed in, or nothing to read.
pub(crate) fn unavailable(
    provider: UsageProviderId,
    now: i64,
    error: impl Into<String>,
    failure_kind: UsageFailureKind,
) -> ProviderUsageSnapshot {
    let mut snapshot = failed(provider, now, error, failure_kind);
    snapshot.status = UsageStatus::Unavailable;
    snapshot
}

/// The account is there but the reading failed.
pub(crate) fn failed(
    provider: UsageProviderId,
    now: i64,
    error: impl Into<String>,
    failure_kind: UsageFailureKind,
) -> ProviderUsageSnapshot {
    let mut snapshot = ProviderUsageSnapshot::empty(provider, now);
    snapshot.status = UsageStatus::Error;
    snapshot.error = Some(super::credentials::redact(&error.into()));
    snapshot.metadata.failure_kind = Some(failure_kind);
    snapshot
}

pub(crate) fn window(
    used_percent: f64,
    window_minutes: u32,
    resets_at: Option<i64>,
) -> RateLimitWindow {
    RateLimitWindow {
        used_percent: super::credentials::clamp_percent(used_percent),
        window_minutes,
        resets_at: resets_at.filter(|at| *at > 0),
        reset_description: None,
    }
}

/// `window.used_percentage` with `window.resets_at`, in a `window_minutes`
/// long window. `None` when there is no percentage to show.
pub(crate) fn window_from(value: Option<&Value>, window_minutes: u32) -> Option<RateLimitWindow> {
    let value = value?;
    let used_percent = super::credentials::number(
        value
            .get("used_percentage")
            .or_else(|| value.get("used_percent"))?,
    )?;
    Some(window(
        used_percent,
        window_minutes,
        value
            .get("resets_at")
            .or_else(|| value.get("reset_at"))
            .and_then(super::credentials::to_epoch_ms),
    ))
}

/// Read one provider. Never panics on a malformed response; every failure
/// becomes a snapshot with a `failure_kind`.
pub(crate) async fn fetch(
    provider: UsageProviderId,
    ctx: &FetchContext<'_>,
) -> ProviderUsageSnapshot {
    match provider {
        UsageProviderId::Claude => claude::fetch(ctx).await,
        UsageProviderId::Codex => codex::fetch(ctx).await,
        UsageProviderId::Gemini => gemini::fetch(ctx).await,
        UsageProviderId::Antigravity => antigravity::fetch(ctx).await,
        UsageProviderId::Copilot => copilot::fetch(ctx).await,
        UsageProviderId::Cursor => cursor::fetch(ctx).await,
        UsageProviderId::OpencodeGo => opencode_go::fetch(ctx).await,
        UsageProviderId::Kimi => kimi::fetch(ctx).await,
        UsageProviderId::Minimax => minimax::fetch(ctx).await,
        UsageProviderId::Deepseek => deepseek::fetch(ctx).await,
        UsageProviderId::Grok => grok::fetch(ctx).await,
        UsageProviderId::Zcode => zcode::fetch(ctx).await,
        UsageProviderId::Muse => muse::fetch(ctx).await,
    }
}

/// A non-empty string field.
pub(crate) fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value
        .get(key)?
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

/// `a / b * 100` when both are numbers and `b > 0`.
pub(crate) fn percent_of(used: Option<f64>, limit: Option<f64>) -> Option<f64> {
    let used = used?;
    let limit = limit?;
    (limit > 0.0).then(|| used / limit * 100.0)
}
