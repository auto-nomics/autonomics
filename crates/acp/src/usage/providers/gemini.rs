//! Gemini CLI usage (Orca `fetchGeminiRateLimits`): the OAuth sign-in in
//! `~/.gemini/oauth_creds.json` (or OpenCode's `auth.json`) against
//! `cloudcode-pa.googleapis.com`. Off unless the user turns it on: an
//! expired token is refreshed, and `oauth_creds.json` rewritten with it.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use serde_json::{Value, json};

use super::{FetchContext, failed, ok, send};
use crate::usage::credentials::{self as creds, now_ms, program_available, to_epoch_ms};
use crate::usage::types::{
    ProviderUsageSnapshot, RateLimitBucket, RateLimitWindow, UsageFailureKind, UsageProviderId,
    UsageStatus,
};

const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const LOAD_CODE_ASSIST: &str = "https://cloudcode-pa.googleapis.com/v1internal:loadCodeAssist";
const QUOTA_URL: &str = "https://cloudcode-pa.googleapis.com/v1internal:retrieveUserQuota";
const OAUTH2_JS: &str = "dist/src/code_assist/oauth2.js";
const DISABLED: &str = "Gemini CLI OAuth is disabled in settings";
const NOT_FOUND: &str = "Gemini CLI credentials not found";

fn quota_minutes() -> Duration {
    Duration::from_secs(10)
}

/// Short model names, as the CLI shows them.
const MODEL_LABELS: &[(&str, &str)] = &[
    ("gemini-3.1-pro", "3.1 Pro"),
    ("gemini-3.1-flash", "3.1 Flash"),
    ("gemini-3.1-flash-lite", "3.1 Flash Lite"),
    ("gemini-3.0-pro", "3.0 Pro"),
    ("gemini-3.0-flash", "3.0 Flash"),
    ("gemini-2.5-pro", "Pro"),
    ("gemini-2.5-flash", "Flash"),
    ("gemini-2.5-flash-lite", "Flash Lite"),
    ("gemini-2.0-pro", "2.0 Pro"),
    ("gemini-2.0-flash", "2.0 Flash"),
    ("gemini-2.0-flash-lite", "2.0 Flash Lite"),
    ("gemini-1.5-pro", "1.5 Pro"),
    ("gemini-1.5-flash", "1.5 Flash"),
    ("gemini-exp", "Exp"),
    ("gemini-experimental", "Exp"),
];

fn model_label(model_id: &str) -> String {
    if let Some((_, label)) = MODEL_LABELS.iter().find(|(id, _)| *id == model_id) {
        return (*label).to_string();
    }
    let name = model_id
        .trim_start_matches("gemini-")
        .split('-')
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    if name.is_empty() {
        model_id.to_string()
    } else {
        name
    }
}

fn is_known(model_id: &str) -> bool {
    MODEL_LABELS.iter().any(|(id, _)| *id == model_id)
}

/// One quota bucket per distinct usage, the best-known model naming it.
/// `session` is the most-used bucket, since every bucket is a one-hour
/// window.
pub(super) fn parse(buckets: &[Value]) -> ProviderUsageSnapshot {
    let now = now_ms();
    let mut snapshot = ok(UsageProviderId::Gemini, now);
    // `(known model, bucket)`: distinct usages collapse into one bucket.
    let mut merged: Vec<(bool, RateLimitBucket)> = Vec::new();
    for bucket in buckets {
        let (Some(model_id), Some(remaining), Some(reset_time)) = (
            bucket.get("modelId").and_then(Value::as_str),
            bucket.get("remainingFraction").and_then(Value::as_f64),
            bucket.get("resetTime"),
        ) else {
            continue;
        };
        if !remaining.is_finite() {
            continue;
        }
        let entry = RateLimitBucket {
            name: model_label(model_id),
            used_percent: ((1.0 - remaining) * 100.0).round().clamp(0.0, 100.0),
            window_minutes: 60,
            resets_at: to_epoch_ms(reset_time),
            ..Default::default()
        };
        let key = (entry.used_percent, entry.resets_at);
        match merged
            .iter_mut()
            .find(|(_, bucket)| (bucket.used_percent, bucket.resets_at) == key)
        {
            // A known model names the bucket; otherwise the shorter name.
            Some((known, bucket)) => {
                let known_model = is_known(model_id);
                let better = known_model && !*known
                    || known_model == *known && entry.name.len() < bucket.name.len();
                if better {
                    *known = known_model;
                    *bucket = entry;
                }
            }
            None => merged.push((is_known(model_id), entry)),
        }
    }
    snapshot.session = merged
        .iter()
        .map(|(_, bucket)| bucket)
        .max_by(|a, b| a.used_percent.total_cmp(&b.used_percent))
        .map(|bucket| RateLimitWindow {
            used_percent: bucket.used_percent,
            window_minutes: bucket.window_minutes,
            resets_at: bucket.resets_at,
            reset_description: None,
        });
    snapshot.buckets = merged.into_iter().map(|(_, bucket)| bucket).collect();
    snapshot.metadata.source = Some("web".into());
    snapshot.metadata.last_successful_source = Some("web".into());
    snapshot
}

// ── credentials ────────────────────────────────────────────────────

#[derive(Debug, Clone)]
struct SignIn {
    access_token: String,
    refresh_token: String,
    /// Epoch milliseconds; `None` when unknown.
    expires_at: Option<i64>,
    /// The project id some OpenCode sign-ins carry inside the refresh token.
    embedded_project: Option<String>,
    /// Where `access_token` lives when it must be written back after a refresh.
    file: Option<PathBuf>,
}

async fn read_gemini_file(home: &Path) -> Option<SignIn> {
    let path = home.join(".gemini").join("oauth_creds.json");
    let value = creds::read_json(&path)?;
    Some(SignIn {
        access_token: value.get("access_token")?.as_str()?.to_string(),
        refresh_token: value
            .get("refresh_token")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        expires_at: value.get("expiry_date").and_then(to_epoch_ms),
        embedded_project: None,
        file: Some(path),
    })
}

fn read_opencode_file(path: &Path) -> Option<SignIn> {
    let value = creds::read_json(path)?;
    let google = value.get("google")?;
    if google.get("type").and_then(Value::as_str) != Some("oauth") {
        return None;
    }
    let refresh_token = google.get("refresh").and_then(Value::as_str)?.to_string();
    Some(SignIn {
        access_token: google.get("access")?.as_str()?.to_string(),
        refresh_token: refresh_token.clone(),
        expires_at: google.get("expires").and_then(to_epoch_ms),
        embedded_project: refresh_token
            .split('|')
            .nth(1)
            .or_else(|| refresh_token.split('|').nth(2))
            .filter(|part| !part.is_empty())
            .map(str::to_string),
        file: None,
    })
}

/// `OAUTH_CLIENT_ID` and `OAUTH_CLIENT_SECRET` from the installed
/// `@google/gemini-cli-core`. Without them an expired token stays expired.
#[derive(Clone)]
struct OAuthApp {
    client_id: String,
    client_secret: String,
}

fn read_oauth_app(path: &Path) -> Option<OAuthApp> {
    let text = std::fs::read_to_string(path).ok()?;
    let field = |name: &str| {
        text.match_indices(&format!("{name} = "))
            .find_map(|(at, _)| {
                let rest = &text[at + name.len() + 3..];
                let quote = rest.chars().next()?;
                (quote == '\'' || quote == '"').then(|| {
                    rest[1..]
                        .split(quote)
                        .next()
                        .unwrap_or_default()
                        .to_string()
                })
            })
    };
    Some(OAuthApp {
        client_id: field("OAUTH_CLIENT_ID")?,
        client_secret: field("OAUTH_CLIENT_SECRET")?,
    })
}

/// Where the `gemini` executable is, if it is on this machine.
fn gemini_binary() -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    for dir in std::env::split_paths(&path) {
        for candidate in [dir.join("gemini"), dir.join("gemini.exe")] {
            if candidate.is_file() {
                return Some(std::fs::canonicalize(&candidate).unwrap_or(candidate));
            }
        }
    }
    None
}

fn find_oauth_app() -> Option<OAuthApp> {
    let binary = gemini_binary()?;
    let prefix = binary.parent()?.parent()?;
    let core = Path::new("@google").join("gemini-cli-core");
    let candidates = [
        prefix
            .join("libexec/lib/node_modules/@google/gemini-cli/node_modules")
            .join(&core)
            .join(OAUTH2_JS),
        prefix
            .join("lib/node_modules/@google/gemini-cli/node_modules")
            .join(&core)
            .join(OAUTH2_JS),
        prefix
            .join("share/gemini-cli/node_modules")
            .join(&core)
            .join(OAUTH2_JS),
        prefix.join("..").join(&core).join(OAUTH2_JS),
        prefix.join("node_modules").join(&core).join(OAUTH2_JS),
    ];
    candidates.iter().find_map(|path| read_oauth_app(path))
}

static OAUTH_APP: Mutex<Option<Option<OAuthApp>>> = Mutex::new(None);

fn oauth_app() -> Option<OAuthApp> {
    let mut cache = OAUTH_APP
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(found) = cache.as_ref() {
        return found.clone();
    }
    let found = find_oauth_app();
    *cache = Some(found.clone());
    found
}

async fn refresh(ctx: &FetchContext<'_>, sign_in: &SignIn) -> Result<SignIn, ()> {
    let Some(app) = oauth_app() else {
        return Err(());
    };
    let reply = send(
        ctx.client,
        ctx.client
            .post(TOKEN_URL)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body(creds::form_urlencode(&[
                ("client_id", app.client_id.as_str()),
                ("client_secret", app.client_secret.as_str()),
                ("refresh_token", sign_in.refresh_token.as_str()),
                ("grant_type", "refresh_token"),
            ])),
    )
    .await
    .map_err(|_| ())?;
    if !reply.ok() {
        return Err(());
    }
    let body = reply.body.ok_or(())?;
    let access_token = body
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|token| !token.is_empty())
        .ok_or(())?
        .to_string();
    let expires_in = body.get("expires_in").and_then(Value::as_u64);
    let next = SignIn {
        access_token,
        refresh_token: body
            .get("refresh_token")
            .and_then(Value::as_str)
            .unwrap_or(&sign_in.refresh_token)
            .to_string(),
        expires_at: expires_in
            .map(|secs| now_ms() + secs as i64 * 1000)
            .or(sign_in.expires_at),
        embedded_project: sign_in.embedded_project.clone(),
        file: sign_in.file.clone(),
    };
    write_back(&next);
    Ok(next)
}

/// Save a refreshed token into `oauth_creds.json`, keeping every other field.
fn write_back(sign_in: &SignIn) {
    let Some(path) = sign_in.file.as_ref() else {
        return;
    };
    let Some(mut value) = creds::read_json(path) else {
        return;
    };
    let Some(object) = value.as_object_mut() else {
        return;
    };
    object.insert(
        "access_token".into(),
        Value::String(sign_in.access_token.clone()),
    );
    object.insert(
        "refresh_token".into(),
        Value::String(sign_in.refresh_token.clone()),
    );
    if let Some(expires_at) = sign_in.expires_at {
        object.insert("expiry_date".into(), Value::from(expires_at));
    }
    let temp = path.with_extension("json.autonomics-tmp");
    let Ok(text) = serde_json::to_string_pretty(&value) else {
        return;
    };
    use std::io::Write;
    let Ok(mut file) = std::fs::File::create(&temp) else {
        return;
    };
    if file.write_all(text.as_bytes()).is_ok() && std::fs::rename(&temp, path).is_err() {
        let _ = std::fs::remove_file(&temp);
    }
}

async fn load_project(ctx: &FetchContext<'_>, access_token: &str) -> Option<String> {
    let reply = send(
        ctx.client,
        ctx.client
            .post(LOAD_CODE_ASSIST)
            .timeout(quota_minutes())
            .header("Content-Type", "application/json")
            .header("Authorization", format!("Bearer {access_token}"))
            .json(&json!({"metadata": {"ideType": "GEMINI CLI", "pluginType": "GEMINI"}})),
    )
    .await
    .ok()?;
    reply
        .body
        .as_ref()?
        .get("cloudaicompanionProject")
        .and_then(Value::as_str)
        .filter(|project| !project.is_empty())
        .map(str::to_string)
}

async fn read_quota(
    ctx: &FetchContext<'_>,
    access_token: &str,
    project: &str,
) -> Result<ProviderUsageSnapshot, bool> {
    let reply = match send(
        ctx.client,
        ctx.client
            .post(QUOTA_URL)
            .timeout(quota_minutes())
            .header("Content-Type", "application/json")
            .header("Authorization", format!("Bearer {access_token}"))
            .json(&json!({ "project": project })),
    )
    .await
    {
        Ok(reply) => reply,
        Err(_) => return Err(false),
    };
    if reply.status == 401 {
        return Err(true);
    }
    if !reply.ok() {
        return Err(false);
    }
    let buckets = reply
        .body
        .as_ref()
        .and_then(|body| match body {
            Value::Array(buckets) => Some(buckets.clone()),
            body => body.get("buckets").and_then(Value::as_array).cloned(),
        })
        .unwrap_or_default();
    Ok(parse(&buckets))
}

fn unavailable_now(message: &str, failure_kind: Option<UsageFailureKind>) -> ProviderUsageSnapshot {
    let mut snapshot = ProviderUsageSnapshot::empty(UsageProviderId::Gemini, now_ms());
    snapshot.status = UsageStatus::Unavailable;
    snapshot.error = Some(message.to_string());
    snapshot.metadata.failure_kind = failure_kind;
    snapshot
}

async fn read_with(ctx: &FetchContext<'_>, sign_in: &SignIn) -> ProviderUsageSnapshot {
    let expired = sign_in.expires_at.is_none_or(|expires| expires <= now_ms());
    let mut access_token = sign_in.access_token.clone();
    if expired {
        match refresh(ctx, sign_in).await {
            Ok(next) => access_token = next.access_token,
            Err(()) => {
                return failed(
                    UsageProviderId::Gemini,
                    now_ms(),
                    "Token refresh failed",
                    UsageFailureKind::StaleToken,
                );
            }
        }
    }
    let project = load_project(ctx, &access_token)
        .await
        .or_else(|| sign_in.embedded_project.clone());
    let Some(project) = project else {
        return failed(
            UsageProviderId::Gemini,
            now_ms(),
            "Gemini project ID not found",
            UsageFailureKind::UsageUnavailable,
        );
    };
    match read_quota(ctx, &access_token, &project).await {
        Ok(snapshot) => snapshot,
        Err(true) => {
            // The saved token was refused: use a fresh one once.
            let Ok(next) = refresh(ctx, sign_in).await else {
                return failed(
                    UsageProviderId::Gemini,
                    now_ms(),
                    "Quota fetch failed (401)",
                    UsageFailureKind::StaleToken,
                );
            };
            let project = load_project(ctx, &next.access_token)
                .await
                .unwrap_or(project);
            match read_quota(ctx, &next.access_token, &project).await {
                Ok(snapshot) => snapshot,
                Err(true) => failed(
                    UsageProviderId::Gemini,
                    now_ms(),
                    "Quota fetch failed (401)",
                    UsageFailureKind::StaleToken,
                ),
                Err(false) => failed(
                    UsageProviderId::Gemini,
                    now_ms(),
                    "Quota fetch failed",
                    UsageFailureKind::Server,
                ),
            }
        }
        Err(false) => failed(
            UsageProviderId::Gemini,
            now_ms(),
            "Quota fetch failed",
            UsageFailureKind::Server,
        ),
    }
}

pub(super) async fn fetch(ctx: &FetchContext<'_>) -> ProviderUsageSnapshot {
    if !ctx.prefs.gemini_cli_oauth_enabled {
        return unavailable_now(DISABLED, None);
    }
    let opencode = [
        ctx.env
            .get("APPDATA")
            .map(|dir| PathBuf::from(dir).join("opencode").join("auth.json")),
        ctx.env
            .get("XDG_DATA_HOME")
            .map(|dir| PathBuf::from(dir).join("opencode").join("auth.json")),
        Some(ctx.env.home.join(".local/share/opencode/auth.json")),
        Some(
            ctx.env
                .home
                .join("Library/Application Support/opencode/auth.json"),
        ),
    ]
    .into_iter()
    .flatten()
    .find_map(|path| read_opencode_file(&path));
    let sign_in = match opencode {
        Some(sign_in) => sign_in,
        None => match read_gemini_file(&ctx.env.home).await {
            Some(sign_in) => sign_in,
            None => return unavailable_now(NOT_FOUND, Some(UsageFailureKind::MissingCredentials)),
        },
    };
    read_with(ctx, &sign_in).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buckets_merge_by_usage_and_keep_the_known_model_name() {
        let buckets = vec![
            json!({"modelId": "gemini-3-flash-preview", "remainingFraction": 0.25, "resetTime": "2030-03-17T10:00:00Z"}),
            json!({"modelId": "gemini-2.5-pro", "remainingFraction": 0.25, "resetTime": "2030-03-17T10:00:00Z"}),
            json!({"modelId": "gemini-2.5-flash", "remainingFraction": 0.9, "resetTime": 1900000000000i64}),
            json!({"modelId": "gemini-3-pro", "remainingFraction": 2.5}),
        ];
        let snapshot = parse(&buckets);
        assert_eq!(snapshot.buckets.len(), 2, "one bucket per distinct usage");
        assert_eq!(snapshot.buckets[0].name, "Pro", "known names win");
        assert_eq!(snapshot.buckets[0].used_percent, 75.0);
        assert_eq!(snapshot.buckets[1].used_percent, 10.0);
        assert_eq!(snapshot.buckets[1].resets_at, Some(1_900_000_000_000));
        assert_eq!(
            snapshot.session.as_ref().map(|w| w.used_percent),
            Some(75.0)
        );
    }

    #[test]
    fn model_names_follow_the_cli() {
        assert_eq!(model_label("gemini-2.5-flash-lite"), "Flash Lite");
        assert_eq!(model_label("gemini-9-ultra-max"), "9 Ultra Max");
    }

    #[test]
    fn oauth_app_is_read_from_the_cli_bundle() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("oauth2.js");
        std::fs::write(
            &file,
            "const x = 1;\nconst OAUTH_CLIENT_ID = 'abc.apps.googleusercontent.com';\n  OAUTH_CLIENT_SECRET = \"s3cr3t\";\n",
        )
        .unwrap();
        let app = read_oauth_app(&file).unwrap();
        assert_eq!(app.client_id, "abc.apps.googleusercontent.com");
        assert_eq!(app.client_secret, "s3cr3t");
        std::fs::write(&file, "nothing here").unwrap();
        assert!(read_oauth_app(&file).is_none());
    }
}
