//! Host environment, credential-file and small decoding helpers shared by
//! the usage providers. Everything here only reads what the harnesses on
//! this machine already store; nothing is written back to them.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine;

/// Base64url as JWTs and the CLIs write it: padding optional, trailing
/// bits tolerated.
pub(crate) const B64: base64::engine::GeneralPurpose = base64::engine::GeneralPurpose::new(
    &base64::alphabet::URL_SAFE,
    base64::engine::GeneralPurposeConfig::new()
        .with_decode_allow_trailing_bits(true)
        .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent),
);
use serde_json::Value;

/// How long to wait on a helper process (`secret-tool`, `security`, a CLI
/// usage command) before giving up on it.
pub(crate) const CLI_TIMEOUT: Duration = Duration::from_secs(8);

/// Where a provider finds a harness's home directory and environment: the
/// environment the user gave a matching harness in Autonomics wins over the
/// daemon's own environment.
#[derive(Debug, Clone, Default)]
pub struct UsageEnv {
    /// Values from the `env` of every configured harness of one provider.
    pub overrides: BTreeMap<String, String>,
    pub home: PathBuf,
}

impl UsageEnv {
    pub fn get(&self, key: &str) -> Option<String> {
        if let Some(value) = self.overrides.get(key) {
            let value = value.trim();
            return (!value.is_empty()).then(|| value.to_string());
        }
        std::env::var(key)
            .ok()
            .filter(|value| !value.trim().is_empty())
    }

    /// `key` when it names an absolute directory, else `home/.default_name`.
    pub fn home_dir(&self, key: &str, default_name: &str) -> PathBuf {
        match self.get(key) {
            Some(value) if Path::new(&value).is_absolute() => PathBuf::from(value),
            _ => self.home.join(default_name),
        }
    }

    /// XDG-style config directory, honoring `xdg_key`.
    pub fn xdg_dir(&self, xdg_key: &str, name: &str) -> PathBuf {
        match self.get(xdg_key) {
            Some(value) if Path::new(&value).is_absolute() => Path::join(Path::new(&value), name),
            _ => self.home.join(".config").join(name),
        }
    }

    /// XDG-style data directory, honoring `xdg_key`.
    pub fn xdg_data_dir(&self, xdg_key: &str, name: &str) -> PathBuf {
        match self.get(xdg_key) {
            Some(value) if Path::new(&value).is_absolute() => Path::join(Path::new(&value), name),
            _ => self.home.join(".local").join("share").join(name),
        }
    }
}

pub(crate) fn read_json(path: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

/// The outcome of one helper process.
#[derive(Debug, Clone)]
pub(crate) struct CommandOutput {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
}

impl CommandOutput {
    pub fn success(&self) -> bool {
        self.code == Some(0) && !self.timed_out
    }
}

/// Run `program` to completion with stdin closed, and give up on it after
/// `timeout`. `None`: it could not be started.
pub(crate) async fn run_command(
    program: &str,
    args: &[&str],
    env: &[(String, String)],
    timeout: Duration,
) -> Option<CommandOutput> {
    let mut command = tokio::process::Command::new(program);
    command
        .args(args)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    for (key, value) in env {
        command.env(key, value);
    }
    let output = tokio::time::timeout(timeout, command.output()).await;
    match output {
        Ok(Ok(output)) => Some(CommandOutput {
            code: output.status.code(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            timed_out: false,
        }),
        Ok(Err(_)) => None,
        Err(_) => Some(CommandOutput {
            code: None,
            stdout: String::new(),
            stderr: String::new(),
            timed_out: true,
        }),
    }
}

/// Whether `program` can be started from the daemon's `PATH`.
pub(crate) fn program_available(program: &str) -> bool {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).any(|dir| {
        let direct = dir.join(program);
        direct.is_file() || dir.join(format!("{program}.exe")).is_file()
    })
}

/// A secret from the OS keyring: the macOS Keychain (`security
/// find-generic-password`) or a freedesktop Secret Service (`secret-tool`).
/// A locked or missing keyring answers `None` without blocking the caller.
pub(crate) async fn read_keychain(service: &str, account: Option<&str>) -> KeychainRead {
    #[cfg(target_os = "macos")]
    {
        let mut args = vec![
            "find-generic-password".to_string(),
            "-s".to_string(),
            service.to_string(),
        ];
        if let Some(account) = account {
            args.push("-a".to_string());
            args.push(account.to_string());
        }
        args.push("-w".to_string());
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        return match run_command("security", &refs, &[], CLI_TIMEOUT).await {
            None => KeychainRead::Unavailable,
            Some(output) if output.timed_out => KeychainRead::Unavailable,
            Some(output) if output.success() => {
                KeychainRead::Secret(output.stdout.trim().to_string())
            }
            // `security` answers 44 when the item is not there.
            Some(_) => KeychainRead::Missing,
        };
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if !program_available("secret-tool") {
            return KeychainRead::ToolMissing;
        }
        let mut args = vec![
            "search".to_string(),
            "service".to_string(),
            service.to_string(),
        ];
        if let Some(account) = account {
            args.push("account".to_string());
            args.push(account.to_string());
        }
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        return match run_command("secret-tool", &refs, &[], CLI_TIMEOUT).await {
            None => KeychainRead::Unavailable,
            Some(output) if output.timed_out => KeychainRead::Unavailable,
            Some(output) if output.success() => output
                .stdout
                .lines()
                .find_map(|line| line.strip_prefix("secret = "))
                .map(|secret| KeychainRead::Secret(secret.trim().to_string()))
                .unwrap_or(KeychainRead::Missing),
            Some(_) => KeychainRead::Unavailable,
        };
    }
    #[cfg(not(unix))]
    {
        let _ = (service, account);
        KeychainRead::ToolMissing
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum KeychainRead {
    Secret(String),
    Missing,
    Unavailable,
    ToolMissing,
}

/// The payload of an unverified JWT: its `exp` (seconds) and `sub` claims.
pub(crate) fn jwt_claims(token: &str) -> Option<Value> {
    let payload = token.split('.').nth(1)?;
    let bytes = B64.decode(payload).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// When a JWT stops being valid, in epoch milliseconds.
pub(crate) fn jwt_expiry_ms(token: &str) -> Option<i64> {
    jwt_claims(token)?
        .get("exp")?
        .as_f64()
        .filter(|exp| exp.is_finite())
        .map(|exp| (exp * 1000.0) as i64)
}

/// A number, an epoch in seconds or milliseconds, or an RFC 3339 / HTTP
/// date, as epoch milliseconds.
pub(crate) fn to_epoch_ms(value: &Value) -> Option<i64> {
    if let Some(number) = value.as_f64() {
        if !number.is_finite() {
            return None;
        }
        return Some(if number > 1e12 {
            number as i64
        } else {
            (number * 1000.0) as i64
        });
    }
    let text = value.as_str()?.trim();
    if text.is_empty() {
        return None;
    }
    if let Ok(number) = text.parse::<f64>() {
        return Some(if number > 1e12 {
            number as i64
        } else {
            (number * 1000.0) as i64
        });
    }
    chrono::DateTime::parse_from_rfc3339(text)
        .or_else(|_| chrono::DateTime::parse_from_rfc2822(text))
        .ok()
        .map(|time| time.timestamp_millis())
}

/// `Retry-After`, as seconds from now: either a number of seconds or an
/// HTTP date. A missing or unusable header answers `None`.
pub(crate) fn retry_after_secs(value: Option<&str>) -> Option<u64> {
    let text = value?.trim();
    if text.is_empty() {
        return None;
    }
    if let Ok(secs) = text.parse::<u64>() {
        return Some(secs.min(MAX_RETRY_AFTER_SECS));
    }
    chrono::DateTime::parse_from_rfc2822(text).ok().map(|at| {
        let secs = (at.timestamp_millis() - now_ms()) / 1000;
        secs.clamp(0, MAX_RETRY_AFTER_SECS as i64) as u64
    })
}

/// A day: the longest `Retry-After` this monitor honors (Orca `su`).
pub(crate) const MAX_RETRY_AFTER_SECS: u64 = 86_400;

pub(crate) fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Replace long opaque tokens and e-mail addresses in an error that came
/// from a remote service before it is shown or logged.
pub(crate) fn redact(text: &str) -> String {
    fn flush(out: &mut String, word: &mut String) {
        let secret = word.len() >= 32 || (word.contains('@') && word.contains('.'));
        out.push_str(if secret { "[redacted]" } else { word });
        word.clear();
    }
    let mut out = String::with_capacity(text.len());
    let mut word = String::new();
    for c in text.chars() {
        if c.is_ascii_alphanumeric() || "_-.@".contains(c) {
            word.push(c);
        } else {
            flush(&mut out, &mut word);
            out.push(c);
        }
    }
    flush(&mut out, &mut word);
    out.chars().take(300).collect()
}

/// Percent-encode everything but the unreserved characters.
pub(crate) fn urlencode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// `application/x-www-form-urlencoded` for `pairs`.
pub(crate) fn form_urlencode(pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .map(|(key, value)| format!("{}={}", urlencode(key), urlencode(value)))
        .collect::<Vec<_>>()
        .join("&")
}

/// Clamp a percentage into `0..=100`.
pub(crate) fn clamp_percent(value: f64) -> f64 {
    value.clamp(0.0, 100.0)
}

/// A finite number field, or `None`.
pub(crate) fn number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
        .filter(|number| number.is_finite())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn token(payload: &str) -> String {
        format!(
            "{}.{}.sig",
            B64.encode(b"{\"alg\":\"none\"}"),
            B64.encode(payload)
        )
    }

    #[test]
    fn jwt_expiry_is_read_without_verifying() {
        let jwt = token(r#"{"sub":"user_123","exp":1900000000}"#);
        assert_eq!(jwt_expiry_ms(&jwt), Some(1_900_000_000_000));
        assert_eq!(jwt_claims(&jwt).unwrap()["sub"], json!("user_123"));
        assert_eq!(jwt_expiry_ms("not-a-jwt"), None);
    }

    #[test]
    fn epoch_values_in_every_shape_become_milliseconds() {
        assert_eq!(
            to_epoch_ms(&json!(1_900_000_000_000_i64)),
            Some(1_900_000_000_000)
        );
        assert_eq!(
            to_epoch_ms(&json!(1_900_000_000_i64)),
            Some(1_900_000_000_000)
        );
        assert_eq!(to_epoch_ms(&json!("1900000000")), Some(1_900_000_000_000));
        assert_eq!(
            to_epoch_ms(&json!("2030-03-17T10:00:00Z")),
            Some(1_899_972_000_000)
        );
        assert_eq!(to_epoch_ms(&json!("")), None);
        assert_eq!(to_epoch_ms(&json!(null)), None);
    }

    #[test]
    fn retry_after_accepts_seconds_and_http_dates() {
        assert_eq!(retry_after_secs(Some("120")), Some(120));
        assert_eq!(
            retry_after_secs(Some("999999999")),
            Some(MAX_RETRY_AFTER_SECS)
        );
        assert_eq!(retry_after_secs(Some("nonsense")), None);
        assert_eq!(retry_after_secs(None), None);
        let past = (chrono::Utc::now() - chrono::Duration::hours(1))
            .format("%a, %d %b %Y %H:%M:%S GMT")
            .to_string();
        assert_eq!(retry_after_secs(Some(&past)), Some(0));
    }

    #[test]
    fn redaction_removes_tokens_and_emails() {
        let text = "request failed for someone@example.com with sk-abcdefghijklmnopqrstuvwxyz0123";
        let out = redact(text);
        assert!(!out.contains("example.com"));
        assert!(!out.contains("abcdefghijklmnopqrstuvwxyz0123"));
        assert!(out.contains("request failed"));
    }

    #[test]
    fn harness_environment_wins_over_the_daemon_environment() {
        let mut env = UsageEnv {
            overrides: BTreeMap::from([("CLAUDE_CONFIG_DIR".to_string(), " ".to_string())]),
            home: PathBuf::from("/home/me"),
        };
        assert_eq!(
            env.home_dir("CLAUDE_CONFIG_DIR", ".claude"),
            Path::new("/home/me/.claude")
        );
        env.overrides.insert(
            "CLAUDE_CONFIG_DIR".to_string(),
            "/elsewhere/claude".to_string(),
        );
        assert_eq!(
            env.home_dir("CLAUDE_CONFIG_DIR", ".claude"),
            Path::new("/elsewhere/claude")
        );
    }
}
