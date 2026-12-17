//! Wire and storage types for external harness account usage tracking
//! (Orca `rate-limit-types`, `usage-percentage-display`, `status-bar-usage-mode`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// One external harness whose account quota Autonomics can read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub enum UsageProviderId {
    Claude,
    Codex,
    Gemini,
    Antigravity,
    Copilot,
    Cursor,
    #[serde(rename = "opencode-go")]
    OpencodeGo,
    Kimi,
    Minimax,
    Deepseek,
    Grok,
    Zcode,
    Muse,
}

impl UsageProviderId {
    /// Every provider that can be tracked, in display order.
    pub const ALL: &'static [UsageProviderId] = &[
        UsageProviderId::Claude,
        UsageProviderId::Codex,
        UsageProviderId::Gemini,
        UsageProviderId::Antigravity,
        UsageProviderId::Copilot,
        UsageProviderId::Cursor,
        UsageProviderId::OpencodeGo,
        UsageProviderId::Kimi,
        UsageProviderId::Minimax,
        UsageProviderId::Deepseek,
        UsageProviderId::Grok,
        UsageProviderId::Zcode,
        UsageProviderId::Muse,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            UsageProviderId::Claude => "claude",
            UsageProviderId::Codex => "codex",
            UsageProviderId::Gemini => "gemini",
            UsageProviderId::Antigravity => "antigravity",
            UsageProviderId::Copilot => "copilot",
            UsageProviderId::Cursor => "cursor",
            UsageProviderId::OpencodeGo => "opencode-go",
            UsageProviderId::Kimi => "kimi",
            UsageProviderId::Minimax => "minimax",
            UsageProviderId::Deepseek => "deepseek",
            UsageProviderId::Grok => "grok",
            UsageProviderId::Zcode => "zcode",
            UsageProviderId::Muse => "muse",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.iter().find(|id| id.as_str() == value).copied()
    }

    pub fn display_name(&self) -> &'static str {
        match self {
            UsageProviderId::Claude => "Claude",
            UsageProviderId::Codex => "Codex",
            UsageProviderId::Gemini => "Gemini",
            UsageProviderId::Antigravity => "Antigravity",
            UsageProviderId::Copilot => "GitHub Copilot",
            UsageProviderId::Cursor => "Cursor",
            UsageProviderId::OpencodeGo => "OpenCode Go",
            UsageProviderId::Kimi => "Kimi Code",
            UsageProviderId::Minimax => "MiniMax",
            UsageProviderId::Deepseek => "DeepSeek",
            UsageProviderId::Grok => "Grok",
            UsageProviderId::Zcode => "GLM Coding Plan",
            UsageProviderId::Muse => "Muse",
        }
    }

    /// The harness sign-in or setup command shown when a provider is not
    /// available on this machine.
    pub fn setup_hint(&self) -> &'static str {
        match self {
            UsageProviderId::Claude => "claude login",
            UsageProviderId::Codex => "codex login",
            UsageProviderId::Gemini => "gemini login",
            UsageProviderId::Antigravity => "agy login",
            UsageProviderId::Copilot => "copilot login",
            UsageProviderId::Cursor => "cursor-agent login",
            UsageProviderId::OpencodeGo => "/connect in OpenCode",
            UsageProviderId::Kimi => "kimi login",
            UsageProviderId::Minimax => "MINIMAX_API_KEY",
            UsageProviderId::Deepseek => "DEEPSEEK_API_KEY",
            UsageProviderId::Grok => "grok login",
            UsageProviderId::Zcode => "API key",
            UsageProviderId::Muse => "muse login",
        }
    }

    /// The icon preset this provider reuses in the harness icon set.
    pub fn icon_preset(&self) -> &'static str {
        match self {
            UsageProviderId::Claude => "claude-code",
            UsageProviderId::Codex => "codex",
            UsageProviderId::Gemini => "gemini",
            UsageProviderId::Antigravity => "antigravity",
            UsageProviderId::Copilot => "copilot",
            UsageProviderId::Cursor => "cursor",
            UsageProviderId::OpencodeGo => "opencode",
            UsageProviderId::Kimi => "kimi",
            UsageProviderId::Minimax => "minimax-code",
            UsageProviderId::Deepseek => "deepseek",
            UsageProviderId::Grok => "grok",
            UsageProviderId::Zcode => "glm-acp-agent",
            UsageProviderId::Muse => "muse",
        }
    }

    /// Whether this provider takes an optional credential saved in the vault.
    pub fn supports_vault_credentials(&self) -> bool {
        matches!(
            self,
            UsageProviderId::Deepseek
                | UsageProviderId::Minimax
                | UsageProviderId::OpencodeGo
                | UsageProviderId::Zcode
        )
    }

    /// The provider behind a harness, from its preset slug or the basename
    /// of its command.
    pub fn from_harness(preset: Option<&str>, command: &str) -> Option<Self> {
        let command = command
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(command)
            .to_ascii_lowercase();
        let command = command
            .strip_suffix(".exe")
            .or_else(|| command.strip_suffix(".cmd"))
            .unwrap_or(&command);
        if let Some(preset) = preset {
            match preset {
                "claude-code" => return Some(UsageProviderId::Claude),
                "codex" => return Some(UsageProviderId::Codex),
                "gemini" => return Some(UsageProviderId::Gemini),
                "antigravity" => return Some(UsageProviderId::Antigravity),
                "copilot" => return Some(UsageProviderId::Copilot),
                "cursor" => return Some(UsageProviderId::Cursor),
                "opencode" | "opencode2" => return Some(UsageProviderId::OpencodeGo),
                "kimi" => return Some(UsageProviderId::Kimi),
                "minimax-code" => return Some(UsageProviderId::Minimax),
                "grok" => return Some(UsageProviderId::Grok),
                "glm-acp-agent" | "zcode" => return Some(UsageProviderId::Zcode),
                "muse" => return Some(UsageProviderId::Muse),
                _ => {}
            }
        }
        match command {
            "claude-agent-acp" | "claude" => Some(UsageProviderId::Claude),
            "codex-acp" | "codex" => Some(UsageProviderId::Codex),
            "gemini" => Some(UsageProviderId::Gemini),
            "agy" | "antigravity" => Some(UsageProviderId::Antigravity),
            "copilot" => Some(UsageProviderId::Copilot),
            "cursor-agent" | "cursor" => Some(UsageProviderId::Cursor),
            "opencode" | "opencode2" => Some(UsageProviderId::OpencodeGo),
            "kimi" => Some(UsageProviderId::Kimi),
            "minimax-code" => Some(UsageProviderId::Minimax),
            "deepseek" => Some(UsageProviderId::Deepseek),
            "grok" => Some(UsageProviderId::Grok),
            "zcode" | "glm-acp-agent" => Some(UsageProviderId::Zcode),
            "muse" => Some(UsageProviderId::Muse),
            _ => None,
        }
    }
}

/// Length of a quota window in minutes: 300 is the 5-hour session window,
/// 10080 the 7-day week, 43200 the 30-day month.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct RateLimitWindow {
    pub used_percent: f64,
    pub window_minutes: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_description: Option<String>,
}

/// One model or plan bucket inside a provider's quota.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct RateLimitBucket {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_name: Option<String>,
    pub used_percent: f64,
    pub window_minutes: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_description: Option<String>,
}

/// A money-denominated allowance (Claude's extra usage, OpenCode Go prepaid).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ExtraUsageInfo {
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub currency_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spent: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spend_limit: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spent_percent: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub balance: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct PrepaidBalanceEntry {
    pub currency_code: String,
    pub total: f64,
    pub granted: f64,
    pub topped_up: f64,
}

/// Prepaid credit left on an account, per currency.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct PrepaidBalance {
    pub available: bool,
    pub entries: Vec<PrepaidBalanceEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub enum UsageStatus {
    #[default]
    Idle,
    Fetching,
    Ok,
    Error,
    Unavailable,
}

/// Why a usage reading is not fresh (Orca `RateLimitFailureKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub enum UsageFailureKind {
    MissingCredentials,
    StaleToken,
    DelegatedRefreshRequired,
    MissingScope,
    NoSubscription,
    RateLimited,
    CliUnavailable,
    KeychainUnavailable,
    Network,
    Server,
    Parse,
    UsageUnavailable,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct UsageMetadata {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_successful_source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_source: Option<String>,
    /// Identifies the sign-in a reading came from. When it changes, the
    /// previous reading belongs to another account and is not kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_provenance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_kind: Option<UsageFailureKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stale: bool,
}

/// One provider's latest usage reading.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ProviderUsageSnapshot {
    pub provider: UsageProviderId,
    pub status: UsageStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<RateLimitWindow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weekly: Option<RateLimitWindow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fable_weekly: Option<RateLimitWindow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monthly: Option<RateLimitWindow>,
    #[serde(default)]
    pub buckets: Vec<RateLimitBucket>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_usage: Option<ExtraUsageInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prepaid_balance: Option<PrepaidBalance>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_type: Option<String>,
    pub updated_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default)]
    pub metadata: UsageMetadata,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub enum UsagePercentageDisplay {
    #[default]
    Used,
    Remaining,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub enum StatusBarUsageMode {
    #[default]
    Compact,
    Verbose,
}

/// Which quota window an account's status bar chip shows. Chosen per
/// account by clicking that window in the usage popover.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub enum UsageWindowPreference {
    /// The shortest window the account reports.
    #[default]
    Auto,
    Session,
    Weekly,
    Monthly,
    /// A named per-model allowance (Gemini, Antigravity, Copilot buckets).
    Bucket(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct AccountUsagePreferences {
    /// Missing entries mean "track if the account is found on this machine".
    #[serde(default)]
    pub enabled_providers: BTreeMap<UsageProviderId, bool>,
    /// Shown in the status bar; empty picks the accounts that have a reading.
    #[serde(default)]
    pub pinned_providers: Vec<UsageProviderId>,
    #[serde(default)]
    pub percentage_display: UsagePercentageDisplay,
    #[serde(default)]
    pub status_bar_mode: StatusBarUsageMode,
    /// Per account; a missing entry means the shortest window.
    #[serde(default)]
    pub status_bar_windows: BTreeMap<UsageProviderId, UsageWindowPreference>,
    #[serde(default = "default_poll_interval")]
    pub poll_interval_secs: u64,
    #[serde(default)]
    pub gemini_cli_oauth_enabled: bool,
    /// `overseas` (platform.minimax.io), `cn` (www.minimaxi.com) or
    /// `cn-platform` (platform.minimax.cn).
    #[serde(default = "default_minimax_endpoint_mode")]
    pub minimax_endpoint_mode: String,
    /// `zai` (api.z.ai) or `bigmodel` (open.bigmodel.cn).
    #[serde(default = "default_zcode_site")]
    pub zcode_site: String,
}

fn default_poll_interval() -> u64 {
    300
}
fn default_minimax_endpoint_mode() -> String {
    "overseas".into()
}
fn default_zcode_site() -> String {
    "zai".into()
}

pub const MIN_POLL_INTERVAL_SECS: u64 = 60;
pub const MAX_POLL_INTERVAL_SECS: u64 = 3600;

impl Default for AccountUsagePreferences {
    fn default() -> Self {
        Self {
            enabled_providers: BTreeMap::new(),
            pinned_providers: Vec::new(),
            percentage_display: UsagePercentageDisplay::Used,
            status_bar_mode: StatusBarUsageMode::Compact,
            status_bar_windows: BTreeMap::new(),
            poll_interval_secs: default_poll_interval(),
            gemini_cli_oauth_enabled: false,
            minimax_endpoint_mode: default_minimax_endpoint_mode(),
            zcode_site: default_zcode_site(),
        }
    }
}

impl AccountUsagePreferences {
    pub fn provider_enabled(&self, provider: UsageProviderId) -> bool {
        self.enabled_providers
            .get(&provider)
            .copied()
            .unwrap_or(true)
    }

    /// Clamp the stored values into their valid ranges.
    pub fn normalize(&mut self) {
        self.poll_interval_secs = self
            .poll_interval_secs
            .clamp(MIN_POLL_INTERVAL_SECS, MAX_POLL_INTERVAL_SECS);
        if !matches!(self.minimax_endpoint_mode.as_str(), "cn" | "cn-platform") {
            self.minimax_endpoint_mode = "overseas".into();
        }
        if self.zcode_site != "bigmodel" {
            self.zcode_site = "zai".into();
        }
        let mut seen = std::collections::BTreeSet::new();
        self.pinned_providers
            .retain(|id| UsageProviderId::parse(id.as_str()) == Some(*id) && seen.insert(*id));
    }
}

/// `PATCH /acp/usage/preferences`: every field is optional.
#[derive(Debug, Clone, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct UpdateUsagePreferencesRequest {
    #[serde(default)]
    pub enabled_providers: Option<BTreeMap<UsageProviderId, bool>>,
    #[serde(default)]
    pub pinned_providers: Option<Vec<UsageProviderId>>,
    #[serde(default)]
    pub percentage_display: Option<UsagePercentageDisplay>,
    #[serde(default)]
    pub status_bar_mode: Option<StatusBarUsageMode>,
    #[serde(default)]
    /// Merged into the saved choices; `auto` drops an account's entry.
    pub status_bar_windows: Option<BTreeMap<UsageProviderId, UsageWindowPreference>>,
    #[serde(default)]
    pub poll_interval_secs: Option<u64>,
    #[serde(default)]
    pub gemini_cli_oauth_enabled: Option<bool>,
    #[serde(default)]
    pub minimax_endpoint_mode: Option<String>,
    #[serde(default)]
    pub zcode_site: Option<String>,
}

/// `PUT /acp/usage/credentials/{provider}`: the fields to seal in the vault.
/// A field left out keeps its saved value; an empty string clears it.
#[derive(Debug, Clone, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct SaveUsageCredentialRequest {
    #[serde(default)]
    pub fields: BTreeMap<String, String>,
}

/// Which optional credential fields are saved, plus masked previews for display.
/// Full values never leave the daemon.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ProviderCredentialStatus {
    pub provider: UsageProviderId,
    pub configured_in_vault: bool,
    pub saved_fields: Vec<String>,
    #[serde(default)]
    pub masked_fields: BTreeMap<String, String>,
    pub supports_vault_credentials: bool,
}

/// Produce a non-reversible masked preview of a saved credential value
/// (e.g. `sk-••••cdef`), or fixed bullets for short secrets.
pub fn mask_credential_value(value: &str) -> String {
    let chars: Vec<char> = value.trim().chars().collect();
    if chars.len() >= 10 {
        let head: String = chars[..3].iter().collect();
        let tail: String = chars[chars.len() - 4..].iter().collect();
        format!("{head}\u{2022}\u{2022}\u{2022}\u{2022}{tail}")
    } else {
        "\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}".to_string()
    }
}

/// Everything the status bar and its popover need.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct AccountUsageState {
    pub providers: BTreeMap<UsageProviderId, ProviderUsageSnapshot>,
    pub preferences: AccountUsagePreferences,
    pub credentials: BTreeMap<UsageProviderId, ProviderCredentialStatus>,
    pub refreshing: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_full_refresh_at: Option<i64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct RefreshUsageRequest {
    #[serde(default)]
    pub provider: Option<UsageProviderId>,
    #[serde(default)]
    pub force: bool,
}

impl ProviderUsageSnapshot {
    /// A reading with no data, as shown before anything was fetched.
    pub fn empty(provider: UsageProviderId, now: i64) -> Self {
        Self {
            provider,
            status: UsageStatus::Idle,
            session: None,
            weekly: None,
            fable_weekly: None,
            monthly: None,
            buckets: Vec::new(),
            extra_usage: None,
            prepaid_balance: None,
            plan_type: None,
            updated_at: now,
            error: None,
            metadata: UsageMetadata::default(),
        }
    }

    /// Whether the reading holds anything worth showing.
    pub fn has_data(&self) -> bool {
        self.session.is_some()
            || self.weekly.is_some()
            || self.fable_weekly.is_some()
            || self.monthly.is_some()
            || !self.buckets.is_empty()
            || self.prepaid_balance.is_some()
    }

    /// The percentage a compact status-bar segment shows, if any: the
    /// shortest window first.
    pub fn headline_percent(&self) -> Option<f64> {
        let windows = self
            .session
            .iter()
            .chain(&self.fable_weekly)
            .chain(&self.weekly)
            .chain(&self.monthly)
            .map(|window| window.used_percent);
        windows
            .chain(self.buckets.iter().map(|bucket| bucket.used_percent))
            .next()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_ids_round_trip_as_kebab_case() {
        for id in UsageProviderId::ALL {
            let text = serde_json::to_string(id).unwrap();
            assert_eq!(text, format!("\"{}\"", id.as_str()));
            assert_eq!(UsageProviderId::parse(id.as_str()), Some(*id));
        }
        assert_eq!(
            serde_json::from_str::<UsageProviderId>("\"opencode-go\"").unwrap(),
            UsageProviderId::OpencodeGo
        );
        assert_eq!(UsageProviderId::parse("nope"), None);
    }

    #[test]
    fn harnesses_map_to_providers() {
        assert_eq!(
            UsageProviderId::from_harness(Some("claude-code"), "claude-agent-acp"),
            Some(UsageProviderId::Claude)
        );
        assert_eq!(
            UsageProviderId::from_harness(None, "/usr/bin/CODEX-ACP.EXE"),
            Some(UsageProviderId::Codex)
        );
        assert_eq!(
            UsageProviderId::from_harness(Some("opencode2"), "npx"),
            Some(UsageProviderId::OpencodeGo)
        );
        assert_eq!(UsageProviderId::from_harness(Some("dsh"), "dsh"), None);
    }

    #[test]
    fn preferences_default_and_normalize() {
        let mut prefs: AccountUsagePreferences = serde_json::from_str(
            r#"{"poll_interval_secs":5,"minimax_endpoint_mode":"cn","zcode_site":"nope",
                "pinned_providers":["claude","claude","muse"]}"#,
        )
        .unwrap();
        assert!(!prefs.gemini_cli_oauth_enabled);
        assert_eq!(prefs.minimax_endpoint_mode, "cn");
        for mode in ["cn-platform", "overseas"] {
            let mut prefs = AccountUsagePreferences::default();
            prefs.minimax_endpoint_mode = mode.into();
            prefs.normalize();
            assert_eq!(prefs.minimax_endpoint_mode, mode);
        }
        // Stored values are clamped into range when they are used.
        prefs.normalize();
        assert_eq!(prefs.poll_interval_secs, MIN_POLL_INTERVAL_SECS);
        assert_eq!(prefs.zcode_site, "zai");
        assert_eq!(
            prefs.pinned_providers,
            vec![UsageProviderId::Claude, UsageProviderId::Muse]
        );
    }

    #[test]
    fn snapshots_omit_absent_fields() {
        let text =
            serde_json::to_string(&ProviderUsageSnapshot::empty(UsageProviderId::Muse, 7)).unwrap();
        assert_eq!(
            text,
            "{\"provider\":\"muse\",\"status\":\"idle\",\"buckets\":[],\"updated_at\":7,\"metadata\":{}}"
        );
    }
}
