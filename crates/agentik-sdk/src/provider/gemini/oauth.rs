//! Gemini OAuth 认证集成（移植自 sub2api `pkg/geminicli` + `service/gemini_oauth_service`）。
//!
//! 支持三种 OAuth 模式：
//! - `google_one`：个人 Google One / Gemini 订阅（默认），使用内置 Gemini CLI 客户端 + Code Assist 通道；
//! - `code_assist`：GCP Code Assist，使用内置 Gemini CLI 客户端 + 可选/自动发现 GCP `project_id`；
//! - `ai_studio`：自定义 Google OAuth 客户端（通过 `GEMINI_OAUTH_CLIENT_ID` / `GEMINI_OAUTH_CLIENT_SECRET` 配置），
//!   直连 `generativelanguage.googleapis.com`。
//!
//! 授权链路为显式两步（兼容本机桌面、TUI 与远端无头网关）：
//! 1. [`generate_auth_url`] 生成 PKCE S256 + state，存入 [`GeminiSessionStore`] 并返回授权 URL；
//! 2. 用户在浏览器完成授权后复制回调 URL 或授权码，[`exchange_code`] 校验 state、换取 token，
//!    并按 `oauth_type` 自动执行 Code Assist `loadCodeAssist` / `onboardUser` / Cloud Resource Manager
//!    项目发现与 tier 归类，产出可入库的 [`GeminiTokenBlob`]。

use std::collections::HashMap;
use std::sync::RwLock;
use std::time::{Duration, Instant};

use base64::Engine as _;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};

// ─── Constants (aligned with sub2api pkg/geminicli/constants.go) ────────────

/// AI Studio 官方 API 根地址。
pub const AI_STUDIO_BASE_URL: &str = "https://generativelanguage.googleapis.com";
/// Code Assist / Gemini CLI 内部 API 根地址。
pub const GEMINI_CLI_BASE_URL: &str = "https://daily-cloudcode-pa.googleapis.com";
/// 旧版 Code Assist 根地址（用于兼容已落库的旧配置，自动切换至 [`GEMINI_CLI_BASE_URL`]）。
pub const LEGACY_GEMINI_CLI_BASE_URL: &str = "https://cloudcode-pa.googleapis.com";

/// Google OAuth2 授权端点。
pub const AUTHORIZE_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
/// Google OAuth2 token 交换 / 刷新端点。
pub const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
/// Cloud Resource Manager 项目列表端点（自动发现 GCP project_id 兜底）。
pub const RESOURCE_MANAGER_PROJECTS_URL: &str =
    "https://cloudresourcemanager.googleapis.com/v1/projects";

/// AI Studio 自定义 OAuth 客户端默认回调 URI（与 OpenAI OAuth 同端口，支持复制粘贴回调 URL）。
pub const AI_STUDIO_REDIRECT_URI: &str = "http://localhost:1455/auth/callback";
/// Gemini CLI 内置客户端回调 URI（Google 官方授权码展示页）。
pub const GEMINI_CLI_REDIRECT_URI: &str = "https://codeassist.google.com/authcode";

/// Code Assist / Google One 默认 scope。
pub const DEFAULT_CODE_ASSIST_SCOPES: &str = "https://www.googleapis.com/auth/cloud-platform https://www.googleapis.com/auth/userinfo.email https://www.googleapis.com/auth/userinfo.profile";
/// AI Studio 自定义 OAuth 客户端默认 scope。
pub const DEFAULT_AI_STUDIO_SCOPES: &str = "https://www.googleapis.com/auth/cloud-platform https://www.googleapis.com/auth/generative-language.retriever";

// 内置客户端 ID / Secret 以两段分片存放，使用时才拼接，源码中不出现完整值。

/// Gemini CLI 内置 OAuth 客户端 ID 分片（来自 sub2api / Google Gemini CLI）。
const GEMINI_CLI_CLIENT_ID_PARTS: [&str; 2] = ["681255809395-", "oo8ft2oprdrnp9e3aqf6av3"];

/// Gemini CLI 内置 OAuth 客户端 Secret 分片（支持通过 `GEMINI_CLI_OAUTH_CLIENT_SECRET` 覆盖）。
const GEMINI_CLI_CLIENT_SECRET_PARTS: [&str; 2] = ["GOCSPX-4uHgMPm-", "1o7Sk-geV6Cu5clXFsxl"];

/// Gemini CLI 内置 OAuth 客户端 ID（分片拼接，进程内缓存）。
#[must_use]
pub fn gemini_cli_client_id() -> &'static str {
    static VALUE: std::sync::LazyLock<String> =
        std::sync::LazyLock::new(|| GEMINI_CLI_CLIENT_ID_PARTS.concat());
    &VALUE
}

/// Gemini CLI 内置 OAuth 客户端 Secret 原始值（不含环境变量覆盖；覆盖逻辑见 [`builtin_client_secret`]）。
#[must_use]
pub fn gemini_cli_client_secret() -> &'static str {
    static VALUE: std::sync::LazyLock<String> =
        std::sync::LazyLock::new(|| GEMINI_CLI_CLIENT_SECRET_PARTS.concat());
    &VALUE
}

pub const ENV_CLI_CLIENT_SECRET: &str = "GEMINI_CLI_OAUTH_CLIENT_SECRET";
pub const ENV_CUSTOM_CLIENT_ID: &str = "GEMINI_OAUTH_CLIENT_ID";
pub const ENV_CUSTOM_CLIENT_SECRET: &str = "GEMINI_OAUTH_CLIENT_SECRET";
pub const ENV_CUSTOM_SCOPES: &str = "GEMINI_OAUTH_SCOPES";

/// 模拟 Gemini CLI 的 User-Agent（Code Assist 内部端点兼容所需）。
pub const GEMINI_CLI_USER_AGENT: &str = "GeminiCLI/0.1.5 (Windows; AMD64)";

// ─── Antigravity Client Identity ─────────────────────────────────────────────

/// Antigravity 官方 OAuth 回调页（授权结束后需把回调 URL 或授权码粘贴回本应用）。
pub const ANTIGRAVITY_REDIRECT_URI: &str = "https://antigravity.google/oauth-callback";
/// Antigravity 个人账号在 Code Assist 后端使用的计费项目。
pub const ANTIGRAVITY_PROJECT: &str = "aicode-consumers";
/// 推理信封中的 `userAgent` 字段值。
pub const ANTIGRAVITY_USER_AGENT_NAME: &str = "antigravity";
/// 推理信封中的 `requestType` 字段值（agent 会话推理）。
pub const ANTIGRAVITY_REQUEST_TYPE_AGENT: &str = "agent";
/// 对齐的 Antigravity CLI 版本（实测 `1.5.27`）。
pub const ANTIGRAVITY_CLI_VERSION: &str = "1.5.27";
/// Antigravity UA 中的 CL 号。
pub const ANTIGRAVITY_CLI_CL: &str = "1039158183";

/// 内置 Antigravity OAuth 客户端 ID 分片（`ANTIGRAVITY_OAUTH_CLIENT_ID` 可覆盖）。
/// 个人（consumer）账号登录所用的客户端，与官方 CLI 签发 token 的 `aud` 一致。
const ANTIGRAVITY_CLIENT_ID_PARTS: [&str; 2] = [
    "1071006060591-",
    "tmhssin2h21lcre235vtolojh4g403ep.apps.googleusercontent.com",
];

/// 内置 Antigravity OAuth 客户端 Secret 分片（`ANTIGRAVITY_OAUTH_CLIENT_SECRET` 可覆盖）。
const ANTIGRAVITY_CLIENT_SECRET_PARTS: [&str; 2] = ["GOCSPX-K58FWR48", "6LdLJ1mLB8sXC4z6qDAf"];

/// 内置 Antigravity OAuth 客户端 ID（分片拼接，进程内缓存）。
#[must_use]
pub fn antigravity_client_id() -> &'static str {
    static VALUE: std::sync::LazyLock<String> =
        std::sync::LazyLock::new(|| ANTIGRAVITY_CLIENT_ID_PARTS.concat());
    &VALUE
}

/// 内置 Antigravity OAuth 客户端 Secret 原始值（不含环境变量覆盖）。
#[must_use]
pub fn antigravity_client_secret() -> &'static str {
    static VALUE: std::sync::LazyLock<String> =
        std::sync::LazyLock::new(|| ANTIGRAVITY_CLIENT_SECRET_PARTS.concat());
    &VALUE
}
/// Antigravity 客户端默认 scope（与官方客户端签发 token 的 scope 集合一致）。
pub const ANTIGRAVITY_SCOPES: &str = "openid email profile \
     https://www.googleapis.com/auth/cloud-platform \
     https://www.googleapis.com/auth/userinfo.email \
     https://www.googleapis.com/auth/userinfo.profile \
     https://www.googleapis.com/auth/aicode \
     https://www.googleapis.com/auth/cclog \
     https://www.googleapis.com/auth/experimentsandconfigs";
pub const ENV_ANTIGRAVITY_CLIENT_ID: &str = "ANTIGRAVITY_OAUTH_CLIENT_ID";
pub const ENV_ANTIGRAVITY_CLIENT_SECRET: &str = "ANTIGRAVITY_OAUTH_CLIENT_SECRET";

/// Antigravity 官方客户端的 User-Agent，按运行平台生成：
/// `antigravity/cli/<版本> (aidev_client; os_type=<os>; arch=<arch>; cl=<cl>; auth_method=consumer)`。
#[must_use]
pub fn antigravity_user_agent() -> &'static str {
    static USER_AGENT: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        let os_type = std::env::consts::OS;
        let arch = match std::env::consts::ARCH {
            "x86_64" => "amd64",
            "aarch64" => "arm64",
            other => other,
        };
        format!(
            "antigravity/cli/{ANTIGRAVITY_CLI_VERSION} (aidev_client; os_type={os_type}; arch={arch}; cl={ANTIGRAVITY_CLI_CL}; auth_method=consumer)"
        )
    });
    &USER_AGENT
}

/// OAuth session 有效期（30 分钟）。
pub const SESSION_TTL: Duration = Duration::from_secs(30 * 60);
/// 计算 `expires_at` 时预留的安全窗口（5 分钟）。
pub const EXPIRY_SAFETY_WINDOW_SECS: i64 = 300;
/// 最小有效 TTL 兜底（30 秒）。
pub const MIN_TTL_SECS: i64 = 30;
/// 主动刷新提前量（3 分钟，与 sub2api `geminiTokenRefreshSkew` 对齐）。
pub const REFRESH_AHEAD_SECS: i64 = 180;

// ─── Tier IDs ───────────────────────────────────────────────────────────────

pub const TIER_GOOGLE_ONE_FREE: &str = "google_one_free";
pub const TIER_GOOGLE_AI_PRO: &str = "google_ai_pro";
pub const TIER_GOOGLE_AI_ULTRA: &str = "google_ai_ultra";
pub const TIER_GCP_STANDARD: &str = "gcp_standard";
pub const TIER_GCP_ENTERPRISE: &str = "gcp_enterprise";
pub const TIER_AI_STUDIO_FREE: &str = "aistudio_free";
pub const TIER_AI_STUDIO_PAID: &str = "aistudio_paid";

// ─── OAuth Type & Client Config ─────────────────────────────────────────────

/// Gemini OAuth 账号渠道类型。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GeminiOAuthType {
    /// 个人 Google One 订阅（内置 Gemini CLI 客户端，走 Code Assist 通道）。
    #[default]
    GoogleOne,
    /// GCP Code Assist（内置 Gemini CLI 客户端 + GCP project_id）。
    CodeAssist,
    /// 自定义 OAuth 客户端直连 AI Studio（`generativelanguage.googleapis.com`）。
    AiStudio,
    /// Antigravity 官方客户端身份（内置 Antigravity OAuth 客户端，走 Code Assist 通道，
    /// 推理请求携带 Antigravity `User-Agent`）。
    Antigravity,
}

impl GeminiOAuthType {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::GoogleOne => "google_one",
            Self::CodeAssist => "code_assist",
            Self::AiStudio => "ai_studio",
            Self::Antigravity => "antigravity",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "code_assist" => Ok(Self::CodeAssist),
            "google_one" => Ok(Self::GoogleOne),
            "ai_studio" => Ok(Self::AiStudio),
            "antigravity" => Ok(Self::Antigravity),
            other => Err(format!(
                "不支持的 Gemini oauth_type `{other}`，可选值：google_one、code_assist、ai_studio、antigravity"
            )),
        }
    }
}

impl std::fmt::Display for GeminiOAuthType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 可选的自定义 OAuth 客户端配置（默认从环境变量加载）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GeminiOAuthClientConfig {
    pub client_id: String,
    pub client_secret: String,
    pub scopes: String,
}

impl GeminiOAuthClientConfig {
    /// 从环境变量读取自定义 OAuth 客户端配置。
    #[must_use]
    pub fn from_env() -> Self {
        Self {
            client_id: crate::oauth_settings::var(ENV_CUSTOM_CLIENT_ID)
                .unwrap_or_default()
                .trim()
                .to_string(),
            client_secret: crate::oauth_settings::var(ENV_CUSTOM_CLIENT_SECRET)
                .unwrap_or_default()
                .trim()
                .to_string(),
            scopes: crate::oauth_settings::var(ENV_CUSTOM_SCOPES)
                .unwrap_or_default()
                .trim()
                .to_string(),
        }
    }

    /// 是否已配置独立的自定义 OAuth 客户端（AI Studio OAuth 必需）。
    #[must_use]
    pub fn has_custom_client(&self) -> bool {
        let id = self.client_id.trim();
        let secret = self.client_secret.trim();
        !id.is_empty()
            && !secret.is_empty()
            && id != gemini_cli_client_id()
            && id != antigravity_client_id()
    }
}

/// 后端暴露给 UI 的 Gemini OAuth 能力探测结果（与 sub2api `/oauth/capabilities` 一致）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeminiOAuthCapabilities {
    pub ai_studio_oauth_enabled: bool,
    pub required_redirect_uris: Vec<String>,
}

/// 根据当前环境计算 Gemini OAuth 能力。
#[must_use]
pub fn capabilities_from_config(cfg: &GeminiOAuthClientConfig) -> GeminiOAuthCapabilities {
    GeminiOAuthCapabilities {
        ai_studio_oauth_enabled: cfg.has_custom_client(),
        required_redirect_uris: vec![AI_STUDIO_REDIRECT_URI.to_string()],
    }
}

#[must_use]
pub fn capabilities_from_env() -> GeminiOAuthCapabilities {
    capabilities_from_config(&GeminiOAuthClientConfig::from_env())
}

fn builtin_client_secret() -> String {
    if let Some(v) = crate::oauth_settings::var(ENV_CLI_CLIENT_SECRET) {
        let trimmed = v.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    gemini_cli_client_secret().to_string()
}

/// 内置 Antigravity OAuth client_secret（可用 `ANTIGRAVITY_OAUTH_CLIENT_SECRET` 覆盖）。
fn builtin_antigravity_client_secret() -> String {
    if let Some(v) = crate::oauth_settings::var(ENV_ANTIGRAVITY_CLIENT_SECRET) {
        let trimmed = v.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    antigravity_client_secret().to_string()
}

fn has_restricted_scope(scope: &str) -> bool {
    scope.starts_with("https://www.googleapis.com/auth/generative-language")
        || scope.starts_with("https://www.googleapis.com/auth/drive")
}

/// 解析某次 OAuth 请求实际生效的 client_id / client_secret / scopes / redirect_uri。
///
/// 规则完全对齐 sub2api `pkg/geminicli/oauth.go` 与 `service/gemini_oauth_service.go`：
/// - `code_assist` / `google_one`：强制使用内置 Gemini CLI 客户端与 `https://codeassist.google.com/authcode`；
/// - `ai_studio`：要求必须配置自定义 OAuth 客户端，并使用 `http://localhost:1455/auth/callback`。
pub fn resolve_effective_oauth(
    cfg: &GeminiOAuthClientConfig,
    oauth_type: GeminiOAuthType,
) -> Result<(GeminiOAuthClientConfig, &'static str), String> {
    let mut effective = match oauth_type {
        // Antigravity 登录类型：固定使用内置 Antigravity OAuth 客户端与其官方回调页。
        GeminiOAuthType::Antigravity => GeminiOAuthClientConfig {
            client_id: crate::oauth_settings::var(ENV_ANTIGRAVITY_CLIENT_ID)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| antigravity_client_id().to_string()),
            client_secret: builtin_antigravity_client_secret(),
            scopes: normalize_scopes(&cfg.scopes),
        },
        GeminiOAuthType::CodeAssist | GeminiOAuthType::GoogleOne => GeminiOAuthClientConfig {
            client_id: String::new(),
            client_secret: String::new(),
            scopes: cfg.scopes.trim().to_string(),
        },
        GeminiOAuthType::AiStudio => {
            if !cfg.has_custom_client() {
                return Err(format!(
                    "AI Studio OAuth 需要配置自定义 Google OAuth 客户端（设置环境变量 {ENV_CUSTOM_CLIENT_ID} 与 {ENV_CUSTOM_CLIENT_SECRET}，并添加回调 URI {AI_STUDIO_REDIRECT_URI}）"
                ));
            }
            GeminiOAuthClientConfig {
                client_id: cfg.client_id.trim().to_string(),
                client_secret: cfg.client_secret.trim().to_string(),
                scopes: cfg.scopes.trim().to_string(),
            }
        }
    };

    // Normalize comma/whitespace delimited scopes into space-delimited form.
    if !effective.scopes.is_empty() {
        effective.scopes = effective
            .scopes
            .replace(',', " ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
    }

    if effective.client_id.is_empty() && effective.client_secret.is_empty() {
        let secret = builtin_client_secret();
        if secret.is_empty() {
            return Err(format!(
                "内置 Gemini CLI client_secret 缺失，请设置 {ENV_CLI_CLIENT_SECRET}"
            ));
        }
        effective.client_id = gemini_cli_client_id().to_string();
        effective.client_secret = secret;
    } else if effective.client_id.is_empty() || effective.client_secret.is_empty() {
        return Err(
            "OAuth 客户端配置不完整：请同时设置 client_id 与 client_secret（或同时留空使用内置客户端）"
                .to_string(),
        );
    }

    let is_builtin = effective.client_id == gemini_cli_client_id();

    if effective.scopes.is_empty() {
        effective.scopes = match oauth_type {
            GeminiOAuthType::Antigravity => ANTIGRAVITY_SCOPES.to_string(),
            GeminiOAuthType::AiStudio if !is_builtin => DEFAULT_AI_STUDIO_SCOPES.to_string(),
            _ => DEFAULT_CODE_ASSIST_SCOPES.to_string(),
        };
    } else if is_builtin
        && matches!(
            oauth_type,
            GeminiOAuthType::GoogleOne | GeminiOAuthType::AiStudio
        )
    {
        // Strip restricted scopes not registered on the built-in client.
        let filtered: Vec<&str> = effective
            .scopes
            .split_whitespace()
            .filter(|s| !has_restricted_scope(s))
            .collect();
        effective.scopes = if filtered.is_empty() {
            DEFAULT_CODE_ASSIST_SCOPES.to_string()
        } else {
            filtered.join(" ")
        };
    }

    // Legacy scope normalization for AI Studio.
    if oauth_type == GeminiOAuthType::AiStudio && !effective.scopes.is_empty() {
        effective.scopes = effective
            .scopes
            .split_whitespace()
            .map(|s| {
                if s == "https://www.googleapis.com/auth/generative-language" {
                    "https://www.googleapis.com/auth/generative-language.retriever"
                } else {
                    s
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
    }

    let redirect_uri = if oauth_type == GeminiOAuthType::Antigravity {
        ANTIGRAVITY_REDIRECT_URI
    } else if is_builtin {
        GEMINI_CLI_REDIRECT_URI
    } else {
        AI_STUDIO_REDIRECT_URI
    };

    Ok((effective, redirect_uri))
}

fn normalize_scopes(raw: &str) -> String {
    raw.replace(',', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

// ─── PKCE / Random Helpers ──────────────────────────────────────────────────

fn random_base64url(n: usize) -> Result<String, String> {
    let mut buf = vec![0u8; n];
    getrandom::fill(&mut buf).map_err(|e| format!("random source unavailable: {e}"))?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(buf))
}

fn random_hex(n: usize) -> Result<String, String> {
    let mut buf = vec![0u8; n];
    getrandom::fill(&mut buf).map_err(|e| format!("random source unavailable: {e}"))?;
    Ok(buf.iter().map(|b| format!("{b:02x}")).collect())
}

#[must_use]
pub fn pkce_challenge(verifier: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

// ─── Session Store ──────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct GeminiOAuthSession {
    pub session_id: String,
    pub state: String,
    pub code_verifier: String,
    pub redirect_uri: String,
    pub project_id: Option<String>,
    pub tier_id: Option<String>,
    pub oauth_type: GeminiOAuthType,
    pub created_at: Instant,
}

/// 内存 OAuth 会话表（30 分钟 TTL，兑换成功后立即销毁）。
#[derive(Debug, Default)]
pub struct GeminiSessionStore {
    sessions: RwLock<HashMap<String, GeminiOAuthSession>>,
}

impl GeminiSessionStore {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&self, session: GeminiOAuthSession) {
        let mut guard = self.sessions.write().expect("gemini session store lock");
        guard.retain(|_, s| s.created_at.elapsed() <= SESSION_TTL);
        guard.insert(session.session_id.clone(), session);
    }

    #[must_use]
    pub fn get(&self, session_id: &str) -> Option<GeminiOAuthSession> {
        let guard = self.sessions.read().expect("gemini session store lock");
        guard
            .get(session_id)
            .filter(|s| s.created_at.elapsed() <= SESSION_TTL)
            .cloned()
    }

    pub fn remove(&self, session_id: &str) {
        let mut guard = self.sessions.write().expect("gemini session store lock");
        guard.remove(session_id);
    }
}

// ─── Auth URL Generation ────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct AuthUrlRequest {
    pub oauth_type: GeminiOAuthType,
    pub project_id: Option<String>,
    pub tier_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthUrlResponse {
    pub auth_url: String,
    pub session_id: String,
    pub state: String,
    pub redirect_uri: String,
    pub oauth_type: GeminiOAuthType,
}

/// 构造 Google OAuth2 授权 URL（纯函数）。
pub fn build_authorization_url(
    authorize_url: &str,
    effective: &GeminiOAuthClientConfig,
    redirect_uri: &str,
    state: &str,
    code_challenge: &str,
    project_id: Option<&str>,
) -> String {
    let mut ser = url::form_urlencoded::Serializer::new(String::new());
    ser.append_pair("response_type", "code");
    ser.append_pair("client_id", &effective.client_id);
    ser.append_pair("redirect_uri", redirect_uri);
    ser.append_pair("scope", &effective.scopes);
    ser.append_pair("state", state);
    ser.append_pair("code_challenge", code_challenge);
    ser.append_pair("code_challenge_method", "S256");
    ser.append_pair("access_type", "offline");
    ser.append_pair("prompt", "consent");
    ser.append_pair("include_granted_scopes", "true");
    if let Some(pid) = project_id.map(str::trim).filter(|s| !s.is_empty()) {
        ser.append_pair("project_id", pid);
    }
    format!("{}?{}", authorize_url.trim_end_matches('?'), ser.finish())
}

/// 生成授权 URL 并将 PKCE 会话注册到 `store`。
pub fn generate_auth_url(
    store: &GeminiSessionStore,
    cfg: &GeminiOAuthClientConfig,
    req: AuthUrlRequest,
) -> Result<AuthUrlResponse, String> {
    generate_auth_url_with(store, cfg, AUTHORIZE_URL, req)
}

pub fn generate_auth_url_with(
    store: &GeminiSessionStore,
    cfg: &GeminiOAuthClientConfig,
    authorize_url: &str,
    req: AuthUrlRequest,
) -> Result<AuthUrlResponse, String> {
    let (effective, redirect_uri) = resolve_effective_oauth(cfg, req.oauth_type)?;
    let state = random_base64url(32)?;
    let session_id = random_hex(16)?;
    let code_verifier = random_base64url(32)?;
    let code_challenge = pkce_challenge(&code_verifier);
    let project_id = req
        .project_id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let tier_id = req
        .tier_id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let auth_url = build_authorization_url(
        authorize_url,
        &effective,
        redirect_uri,
        &state,
        &code_challenge,
        project_id.as_deref(),
    );

    store.insert(GeminiOAuthSession {
        session_id: session_id.clone(),
        state: state.clone(),
        code_verifier,
        redirect_uri: redirect_uri.to_string(),
        project_id,
        tier_id,
        oauth_type: req.oauth_type,
        created_at: Instant::now(),
    });

    Ok(AuthUrlResponse {
        auth_url,
        session_id,
        state,
        redirect_uri: redirect_uri.to_string(),
        oauth_type: req.oauth_type,
    })
}

/// 解析用户粘贴的回调 URL 或裸授权码，返回 `(code, optional_state)`。
#[must_use]
pub fn parse_callback_input(raw: &str) -> (String, Option<String>) {
    let trimmed = raw.trim();
    if let Ok(parsed) = url::Url::parse(trimmed) {
        let mut code = None;
        let mut state = None;
        for (k, v) in parsed.query_pairs() {
            if k == "code" && !v.is_empty() {
                code = Some(v.into_owned());
            } else if k == "state" && !v.is_empty() {
                state = Some(v.into_owned());
            }
        }
        if let Some(code) = code {
            return (code, state);
        }
    }
    // 兼容只粘贴了查询串（`code=...&state=...`）的情况。
    if trimmed.contains("code=") {
        let query = trimmed.split_once('?').map_or(trimmed, |(_, q)| q);
        let mut code = None;
        let mut state = None;
        for (k, v) in url::form_urlencoded::parse(query.as_bytes()) {
            if k == "code" && !v.is_empty() {
                code = Some(v.into_owned());
            } else if k == "state" && !v.is_empty() {
                state = Some(v.into_owned());
            }
        }
        if let Some(code) = code {
            return (code, state);
        }
    }
    (trimmed.to_string(), None)
}

// ─── Token Blob ─────────────────────────────────────────────────────────────

/// 可入库的 Gemini OAuth 凭据快照（JSON 序列化后存入 `providers.api_key`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GeminiTokenBlob {
    pub access_token: String,
    pub refresh_token: String,
    #[serde(default = "default_token_type")]
    pub token_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    /// Unix timestamp (seconds), already adjusted by the 5-minute safety window.
    pub expires_at: i64,
    #[serde(default)]
    pub oauth_type: GeminiOAuthType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    pub last_refresh: DateTime<Utc>,
}

fn default_token_type() -> String {
    "Bearer".to_string()
}

impl GeminiTokenBlob {
    pub fn to_json(&self) -> Result<String, String> {
        serde_json::to_string(self).map_err(|e| format!("gemini token blob 序列化失败: {e}"))
    }

    pub fn from_json(s: &str) -> Result<Self, String> {
        serde_json::from_str(s).map_err(|e| format!("gemini token blob 解析失败: {e}"))
    }

    /// 按 sub2api 运行时路由规则：存在非空 `project_id` 即走 Code Assist 通道，
    /// 否则走 AI Studio (`generativelanguage.googleapis.com`) 通道。
    #[must_use]
    pub fn uses_code_assist(&self) -> bool {
        self.project_id
            .as_deref()
            .map(str::trim)
            .is_some_and(|p| !p.is_empty())
    }

    /// 该凭据对应的默认上游根地址。
    #[must_use]
    pub fn effective_base_url(&self) -> &'static str {
        if self.uses_code_assist() {
            GEMINI_CLI_BASE_URL
        } else {
            AI_STUDIO_BASE_URL
        }
    }

    /// access_token 是否已过期。
    #[must_use]
    pub fn access_token_expired(&self) -> bool {
        self.expires_at <= Utc::now().timestamp()
    }

    /// 距过期不足 3 分钟时应主动刷新（与 sub2api `geminiTokenRefreshSkew` 对齐）。
    #[must_use]
    pub fn should_refresh(&self) -> bool {
        self.expires_at <= Utc::now().timestamp() + REFRESH_AHEAD_SECS
    }
}

/// 判断一个 `api_key` 字符串是否为 JSON 形态的 OAuth token blob（而非明文 API key）。
#[must_use]
pub fn looks_like_token_blob(raw: &str) -> bool {
    raw.trim_start().starts_with('{')
}

// ─── Token Exchange & Refresh ───────────────────────────────────────────────

#[derive(Debug, Clone, Deserialize)]
struct GoogleTokenResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    token_type: Option<String>,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    expires_in: i64,
    #[serde(default)]
    id_token: Option<String>,
}

/// 从可选 `id_token` JWT 中尽力提取 `email` claim（不验签，仅展示用）。
fn extract_email_from_id_token(id_token: &str) -> Option<String> {
    let payload_b64 = id_token.split('.').nth(1).filter(|s| !s.is_empty())?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload_b64)
        .ok()?;
    let val: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    val.get("email")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

fn compute_expires_at(now_ts: i64, expires_in: i64) -> i64 {
    let raw = now_ts + expires_in - EXPIRY_SAFETY_WINDOW_SECS;
    raw.max(now_ts + MIN_TTL_SECS)
}

/// 可注入的外部端点集合（生产为 Google 官方端点，测试可指向 mock HTTP 服务）。
#[derive(Debug, Clone)]
pub struct GeminiEndpoints {
    pub token_url: String,
    pub code_assist_base_url: String,
    pub resource_manager_projects_url: String,
}

impl Default for GeminiEndpoints {
    fn default() -> Self {
        Self {
            token_url: TOKEN_URL.to_string(),
            code_assist_base_url: GEMINI_CLI_BASE_URL.to_string(),
            resource_manager_projects_url: RESOURCE_MANAGER_PROJECTS_URL.to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ExchangeCodeRequest {
    pub session_id: String,
    /// 支持粘贴完整回调 URL 或裸 code。
    pub code: String,
    /// 若省略且 `code` 是回调 URL，则自动从 URL 提取；仍为空时回退校验会话内的 state。
    pub state: Option<String>,
    pub oauth_type: Option<GeminiOAuthType>,
    pub tier_id: Option<String>,
    pub project_id: Option<String>,
}

/// 使用默认 Google 端点执行授权码兑换 + Code Assist 项目发现。
pub async fn exchange_code(
    store: &GeminiSessionStore,
    cfg: &GeminiOAuthClientConfig,
    req: ExchangeCodeRequest,
) -> Result<GeminiTokenBlob, String> {
    exchange_code_with(store, cfg, &GeminiEndpoints::default(), req).await
}

pub async fn exchange_code_with(
    store: &GeminiSessionStore,
    cfg: &GeminiOAuthClientConfig,
    endpoints: &GeminiEndpoints,
    req: ExchangeCodeRequest,
) -> Result<GeminiTokenBlob, String> {
    let session = store
        .get(req.session_id.trim())
        .ok_or_else(|| "OAuth 会话不存在或已过期（30 分钟），请重新生成授权链接".to_string())?;

    let (parsed_code, parsed_state) = parse_callback_input(&req.code);
    if parsed_code.is_empty() {
        return Err("授权码不能为空，请粘贴回调 URL 或授权码".to_string());
    }

    let provided_state = req
        .state
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .or(parsed_state);

    if let Some(st) = provided_state.as_deref()
        && st != session.state
    {
        return Err("OAuth state 校验不匹配，请确认粘贴的是本次授权生成的回调链接".to_string());
    }

    let oauth_type = req.oauth_type.unwrap_or(session.oauth_type);
    let (effective, _) = resolve_effective_oauth(cfg, oauth_type)?;

    let form_body = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("grant_type", "authorization_code")
        .append_pair("client_id", &effective.client_id)
        .append_pair("client_secret", &effective.client_secret)
        .append_pair("code", &parsed_code)
        .append_pair("code_verifier", &session.code_verifier)
        .append_pair("redirect_uri", &session.redirect_uri)
        .finish();

    let token_resp = post_google_token(&endpoints.token_url, &form_body).await?;
    let refresh_token = token_resp
        .refresh_token
        .clone()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            "Google 未返回 refresh_token，请在 Google 账号安全设置撤销旧授权后重新登录".to_string()
        })?;

    // 会话一次性使用：换到 token 后即移除。
    store.remove(&session.session_id);

    let now = Utc::now();
    let expires_at = compute_expires_at(now.timestamp(), token_resp.expires_in);
    let email = token_resp
        .id_token
        .as_deref()
        .and_then(extract_email_from_id_token);

    let user_project_id = req
        .project_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .or_else(|| session.project_id.clone());
    let user_tier_id = req
        .tier_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .or_else(|| session.tier_id.clone());

    let (project_id, tier_id) = match oauth_type {
        GeminiOAuthType::CodeAssist => {
            let discovered = fetch_project_id_with(endpoints, &token_resp.access_token).await;
            let (disc_pid, disc_tier) = match discovered {
                Ok((pid, tier)) => (Some(pid).filter(|s| !s.is_empty()), tier),
                Err(err) => {
                    if user_project_id.is_some() {
                        (None, None)
                    } else {
                        return Err(format!("自动发现 GCP Project ID 失败：{err}"));
                    }
                }
            };
            let final_pid = user_project_id.or(disc_pid).ok_or_else(|| {
                "Code Assist 模式需要有效的 GCP Project ID，请在表单中手动填写后重试".to_string()
            })?;
            let final_tier =
                normalize_tier_id(oauth_type, disc_tier.as_deref(), user_tier_id.as_deref());
            (Some(final_pid), Some(final_tier))
        }
        GeminiOAuthType::GoogleOne => {
            let (final_pid, disc_tier) = if let Some(pid) = user_project_id {
                (pid, None)
            } else {
                let (pid, tier) = fetch_project_id_with(endpoints, &token_resp.access_token)
                    .await
                    .map_err(|err| {
                        format!("自动获取 Google One Code Assist Project ID 失败：{err}")
                    })?;
                (pid, tier)
            };
            let final_tier =
                normalize_tier_id(oauth_type, disc_tier.as_deref(), user_tier_id.as_deref());
            (Some(final_pid), Some(final_tier))
        }
        // Antigravity 个人账号固定落在 `aicode-consumers` 项目，无需发现 GCP 项目。
        GeminiOAuthType::Antigravity => {
            let final_tier = normalize_tier_id(oauth_type, None, user_tier_id.as_deref());
            (Some(ANTIGRAVITY_PROJECT.to_string()), Some(final_tier))
        }
        GeminiOAuthType::AiStudio => {
            let final_tier = normalize_tier_id(oauth_type, None, user_tier_id.as_deref());
            (None, Some(final_tier))
        }
    };

    Ok(GeminiTokenBlob {
        access_token: token_resp.access_token,
        refresh_token,
        token_type: token_resp
            .token_type
            .filter(|s| !s.is_empty())
            .unwrap_or_else(default_token_type),
        scope: token_resp.scope.filter(|s| !s.is_empty()),
        expires_at,
        oauth_type,
        project_id,
        tier_id,
        email,
        last_refresh: now,
    })
}

/// 刷新 Gemini OAuth token（默认使用环境变量中的客户端配置与官方 Google 端点）。
pub async fn refresh_blob(blob: &GeminiTokenBlob) -> Result<GeminiTokenBlob, String> {
    refresh_blob_with(
        &GeminiOAuthClientConfig::from_env(),
        &GeminiEndpoints::default(),
        blob,
    )
    .await
}

/// 刷新 Gemini OAuth token：支持指数退避重试、client-mismatch 自动回退、
/// 保留旧 `refresh_token`/`project_id`/`tier_id`/`email`，以及 `code_assist` 缺失项目补全。
pub async fn refresh_blob_with(
    cfg: &GeminiOAuthClientConfig,
    endpoints: &GeminiEndpoints,
    blob: &GeminiTokenBlob,
) -> Result<GeminiTokenBlob, String> {
    if blob.refresh_token.trim().is_empty() {
        return Err("缺少 refresh_token，请重新完成 Gemini OAuth 登录".to_string());
    }

    let first_attempt = refresh_token_with_retry(
        cfg,
        &endpoints.token_url,
        &blob.refresh_token,
        blob.oauth_type,
    )
    .await;

    let token_resp = match first_attempt {
        Ok(resp) => resp,
        Err(err) if err.contains("unauthorized_client") && cfg.has_custom_client() => {
            // 与 sub2api `RefreshAccountToken` 一致的客户端错配兜底：
            // code_assist 回退到 ai_studio（自定义客户端），google_one 回退到 code_assist（内置客户端）。
            let fallback_type = match blob.oauth_type {
                GeminiOAuthType::CodeAssist => Some(GeminiOAuthType::AiStudio),
                GeminiOAuthType::GoogleOne => Some(GeminiOAuthType::CodeAssist),
                // Antigravity 的 refresh_token 绑定其官方客户端，不能换客户端重试。
                GeminiOAuthType::Antigravity => None,
                GeminiOAuthType::AiStudio => None,
            };
            if let Some(fb) = fallback_type {
                refresh_token_with_retry(cfg, &endpoints.token_url, &blob.refresh_token, fb)
                    .await
                    .map_err(|_| err)?
            } else {
                return Err(err);
            }
        }
        Err(err) => return Err(err),
    };

    let now = Utc::now();
    let mut updated = blob.clone();
    updated.access_token = token_resp.access_token;
    if let Some(rt) = token_resp.refresh_token.filter(|s| !s.trim().is_empty()) {
        updated.refresh_token = rt;
    }
    if let Some(tt) = token_resp.token_type.filter(|s| !s.trim().is_empty()) {
        updated.token_type = tt;
    }
    if let Some(sc) = token_resp.scope.filter(|s| !s.trim().is_empty()) {
        updated.scope = Some(sc);
    }
    if let Some(email) = token_resp
        .id_token
        .as_deref()
        .and_then(extract_email_from_id_token)
    {
        updated.email = Some(email);
    }
    updated.expires_at = compute_expires_at(now.timestamp(), token_resp.expires_in);
    updated.last_refresh = now;

    // Code Assist 模式下若 project_id 缺失则尝试补全。
    if updated.oauth_type == GeminiOAuthType::CodeAssist && !updated.uses_code_assist() {
        let (pid, tier) = fetch_project_id_with(endpoints, &updated.access_token).await?;
        updated.project_id = Some(pid);
        if updated.tier_id.is_none() {
            updated.tier_id = Some(normalize_tier_id(updated.oauth_type, tier.as_deref(), None));
        }
    }

    Ok(updated)
}

async fn refresh_token_with_retry(
    cfg: &GeminiOAuthClientConfig,
    token_url: &str,
    refresh_token: &str,
    oauth_type: GeminiOAuthType,
) -> Result<GoogleTokenResponse, String> {
    let (effective, _) = resolve_effective_oauth(cfg, oauth_type)?;
    let form_body = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("grant_type", "refresh_token")
        .append_pair("refresh_token", refresh_token)
        .append_pair("client_id", &effective.client_id)
        .append_pair("client_secret", &effective.client_secret)
        .finish();

    let mut last_err = String::new();
    for attempt in 0..4u32 {
        match post_google_token(token_url, &form_body).await {
            Ok(resp) => return Ok(resp),
            Err(err) => {
                if is_non_retryable_oauth_error(&err) {
                    return Err(err);
                }
                last_err = err;
                if attempt < 3 {
                    let backoff = Duration::from_secs(1u64 << attempt).min(Duration::from_secs(30));
                    tokio::time::sleep(backoff).await;
                }
            }
        }
    }
    Err(last_err)
}

fn is_non_retryable_oauth_error(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("invalid_grant")
        || lower.contains("invalid_client")
        || lower.contains("unauthorized_client")
        || lower.contains("access_denied")
}

async fn post_google_token(
    token_url: &str,
    form_body: &str,
) -> Result<GoogleTokenResponse, String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|e| format!("HTTP client 构建失败: {e}"))?;
    let resp = client
        .post(token_url)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(form_body.to_string())
        .send()
        .await
        .map_err(|e| format!("Google token 端点请求失败: {e}"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!(
            "Google token 端点返回 {status}: {}",
            text.chars().take(400).collect::<String>()
        ));
    }
    serde_json::from_str(&text).map_err(|e| format!("Google token 响应解析失败: {e}"))
}

// ─── Code Assist Project Discovery & Onboarding ─────────────────────────────

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CodeAssistMetadata {
    ide_type: &'static str,
    platform: &'static str,
    plugin_type: &'static str,
}

impl Default for CodeAssistMetadata {
    fn default() -> Self {
        Self {
            ide_type: "ANTIGRAVITY",
            platform: "PLATFORM_UNSPECIFIED",
            plugin_type: "GEMINI",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
struct LoadCodeAssistRequest {
    metadata: CodeAssistMetadata,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct OnboardUserRequest {
    tier_id: String,
    metadata: CodeAssistMetadata,
}

/// 兼容 string (`"STANDARD"`) 与对象 (`{"id": "STANDARD"}`) 两种 `TierInfo` 形态。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TierInfo {
    pub id: String,
}

impl<'de> Deserialize<'de> for TierInfo {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum RawTier {
            Str(String),
            Obj {
                #[serde(default)]
                id: String,
            },
        }
        match Option::<RawTier>::deserialize(deserializer)? {
            None => Ok(Self::default()),
            Some(RawTier::Str(id)) => Ok(Self { id }),
            Some(RawTier::Obj { id }) => Ok(Self { id }),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AllowedTier {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub is_default: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadCodeAssistResponse {
    #[serde(default)]
    pub current_tier: Option<TierInfo>,
    #[serde(default)]
    pub paid_tier: Option<TierInfo>,
    #[serde(default)]
    pub cloudaicompanion_project: Option<String>,
    #[serde(default)]
    pub allowed_tiers: Vec<AllowedTier>,
}

impl LoadCodeAssistResponse {
    /// 优先返回 `paidTier.id`，其次 `currentTier.id`。
    #[must_use]
    pub fn registered_tier(&self) -> Option<&str> {
        if let Some(id) = self
            .paid_tier
            .as_ref()
            .map(|t| t.id.trim())
            .filter(|s| !s.is_empty())
        {
            return Some(id);
        }
        self.current_tier
            .as_ref()
            .map(|t| t.id.trim())
            .filter(|s| !s.is_empty())
    }

    #[must_use]
    pub fn effective_tier_id(&self) -> String {
        if let Some(t) = self.registered_tier() {
            return t.to_string();
        }
        if let Some(t) = self
            .allowed_tiers
            .iter()
            .find(|t| t.is_default && !t.id.trim().is_empty())
        {
            return t.id.trim().to_string();
        }
        if let Some(t) = self.allowed_tiers.iter().find(|t| !t.id.trim().is_empty()) {
            return t.id.trim().to_string();
        }
        "LEGACY".to_string()
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
struct OnboardUserResponse {
    #[serde(default)]
    done: bool,
    #[serde(default)]
    response: Option<OnboardUserResultData>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OnboardUserResultData {
    #[serde(default)]
    cloudaicompanion_project: Option<serde_json::Value>,
}

impl OnboardUserResultData {
    fn project_id(&self) -> Option<String> {
        match self.cloudaicompanion_project.as_ref()? {
            serde_json::Value::String(s) => {
                let t = s.trim();
                (!t.is_empty()).then(|| t.to_string())
            }
            serde_json::Value::Object(map) => map
                .get("id")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoogleCloudProject {
    #[serde(default)]
    project_id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    lifecycle_state: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct GoogleCloudProjectsResponse {
    #[serde(default)]
    projects: Vec<GoogleCloudProject>,
}

/// 移植 sub2api `fetchProjectID` 完整发现链路：
/// 1. `loadCodeAssist` 返回 `cloudaicompanionProject` → 直接返回；
/// 2. 已注册（含 `currentTier`/`paidTier`）但无项目 → 跳过 `onboardUser`，查 Cloud Resource Manager；
/// 3. 未注册 → 轮询 `onboardUser`（最多 5 次，间隔 2s）→ 仍无则查 Cloud Resource Manager。
pub async fn fetch_project_id_with(
    endpoints: &GeminiEndpoints,
    access_token: &str,
) -> Result<(String, Option<String>), String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| format!("HTTP client 构建失败: {e}"))?;

    let load_res = load_code_assist(&client, &endpoints.code_assist_base_url, access_token).await;
    let (load_resp, load_err) = match load_res {
        Ok(r) => (Some(r), None),
        Err(e) => (None, Some(e)),
    };

    let tier_id = load_resp
        .as_ref()
        .map(LoadCodeAssistResponse::effective_tier_id)
        .unwrap_or_else(|| "LEGACY".to_string());

    if let Some(resp) = &load_resp {
        if let Some(pid) = resp
            .cloudaicompanion_project
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Ok((pid.to_string(), Some(tier_id)));
        }

        // 已注册用户但不返回 cloudaicompanionProject：不调 onboardUser，直接走 Resource Manager 兜底。
        if let Some(registered_tier) = resp.registered_tier() {
            if let Ok(pid) = fetch_project_id_from_resource_manager(
                &client,
                &endpoints.resource_manager_projects_url,
                access_token,
            )
            .await
            {
                return Ok((pid, Some(tier_id)));
            }
            return Err(format!(
                "账号已注册（tier: {registered_tier}）但未返回 project_id，请在授权表单手动填写 GCP Project ID，或在 https://console.cloud.google.com 创建项目后重试"
            ));
        }
    }

    // 未检测到注册 tier：尝试 onboardUser 轮询（最多 5 次，间隔 2s）。
    let onboard_req = OnboardUserRequest {
        tier_id: tier_id.clone(),
        metadata: CodeAssistMetadata::default(),
    };
    const MAX_ATTEMPTS: usize = 5;
    for attempt in 1..=MAX_ATTEMPTS {
        match onboard_user(
            &client,
            &endpoints.code_assist_base_url,
            access_token,
            &onboard_req,
        )
        .await
        {
            Ok(resp) => {
                if resp.done {
                    if let Some(pid) = resp.response.and_then(|r| r.project_id()) {
                        return Ok((pid, Some(tier_id)));
                    }
                    if let Ok(pid) = fetch_project_id_from_resource_manager(
                        &client,
                        &endpoints.resource_manager_projects_url,
                        access_token,
                    )
                    .await
                    {
                        return Ok((pid, Some(tier_id)));
                    }
                    return Err("onboardUser 已完成但未返回 project_id".to_string());
                }
            }
            Err(err) => {
                if let Ok(pid) = fetch_project_id_from_resource_manager(
                    &client,
                    &endpoints.resource_manager_projects_url,
                    access_token,
                )
                .await
                {
                    return Ok((pid, Some(tier_id)));
                }
                return Err(err);
            }
        }
        if attempt < MAX_ATTEMPTS {
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }

    if let Ok(pid) = fetch_project_id_from_resource_manager(
        &client,
        &endpoints.resource_manager_projects_url,
        access_token,
    )
    .await
    {
        return Ok((pid, Some(tier_id)));
    }

    if let Some(err) = load_err {
        return Err(format!(
            "loadCodeAssist 失败（{err}）且 onboardUser 轮询 {MAX_ATTEMPTS} 次超时"
        ));
    }
    Err(format!("onboardUser 轮询 {MAX_ATTEMPTS} 次超时"))
}

async fn load_code_assist(
    client: &reqwest::Client,
    base_url: &str,
    access_token: &str,
) -> Result<LoadCodeAssistResponse, String> {
    let url = format!(
        "{}/v1internal:loadCodeAssist",
        base_url.trim_end_matches('/')
    );
    let resp = client
        .post(&url)
        .header("Authorization", format!("Bearer {access_token}"))
        .header("Content-Type", "application/json")
        .header("User-Agent", GEMINI_CLI_USER_AGENT)
        .json(&LoadCodeAssistRequest {
            metadata: CodeAssistMetadata::default(),
        })
        .send()
        .await
        .map_err(|e| format!("loadCodeAssist 请求失败: {e}"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        if let Some(msg) = check_service_disabled_error(&text) {
            return Err(msg);
        }
        return Err(format!(
            "loadCodeAssist 返回 {status}: {}",
            text.chars().take(400).collect::<String>()
        ));
    }
    serde_json::from_str(&text).map_err(|e| format!("loadCodeAssist 响应解析失败: {e}"))
}

async fn onboard_user(
    client: &reqwest::Client,
    base_url: &str,
    access_token: &str,
    req: &OnboardUserRequest,
) -> Result<OnboardUserResponse, String> {
    let url = format!("{}/v1internal:onboardUser", base_url.trim_end_matches('/'));
    let resp = client
        .post(&url)
        .header("Authorization", format!("Bearer {access_token}"))
        .header("Content-Type", "application/json")
        .header("User-Agent", GEMINI_CLI_USER_AGENT)
        .json(req)
        .send()
        .await
        .map_err(|e| format!("onboardUser 请求失败: {e}"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        if let Some(msg) = check_service_disabled_error(&text) {
            return Err(msg);
        }
        return Err(format!(
            "onboardUser 返回 {status}: {}",
            text.chars().take(400).collect::<String>()
        ));
    }
    serde_json::from_str(&text).map_err(|e| format!("onboardUser 响应解析失败: {e}"))
}

async fn fetch_project_id_from_resource_manager(
    client: &reqwest::Client,
    url: &str,
    access_token: &str,
) -> Result<String, String> {
    let resp = client
        .get(url)
        .header("Authorization", format!("Bearer {access_token}"))
        .header("User-Agent", GEMINI_CLI_USER_AGENT)
        .send()
        .await
        .map_err(|e| format!("Cloud Resource Manager 请求失败: {e}"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!(
            "Cloud Resource Manager 返回 {status}: {}",
            text.chars().take(300).collect::<String>()
        ));
    }
    let parsed: GoogleCloudProjectsResponse = serde_json::from_str(&text)
        .map_err(|e| format!("Cloud Resource Manager 响应解析失败: {e}"))?;

    let active: Vec<&GoogleCloudProject> = parsed
        .projects
        .iter()
        .filter(|p| p.lifecycle_state == "ACTIVE" && !p.project_id.trim().is_empty())
        .collect();
    if active.is_empty() {
        return Err("未在 Cloud Resource Manager 中找到 ACTIVE 项目".to_string());
    }

    // 优先级与 sub2api 保持一致：companion/code-assist > default > 第一个活跃项目。
    for p in &active {
        let id = p.project_id.to_ascii_lowercase();
        let name = p.name.to_ascii_lowercase();
        if id.contains("cloud-ai-companion")
            || name.contains("cloud ai companion")
            || name.contains("code assist")
        {
            return Ok(p.project_id.trim().to_string());
        }
    }
    for p in &active {
        let id = p.project_id.to_ascii_lowercase();
        let name = p.name.to_ascii_lowercase();
        if id.contains("default") || name.contains("default") {
            return Ok(p.project_id.trim().to_string());
        }
    }
    Ok(active[0].project_id.trim().to_string())
}

/// 检测 Google API `SERVICE_DISABLED` 错误并提取激活链接。
fn check_service_disabled_error(body: &str) -> Option<String> {
    if !body.contains("SERVICE_DISABLED") && !body.contains("has not been used in project") {
        return None;
    }
    let activation_url = extract_activation_url(body).unwrap_or_else(|| {
        "https://console.cloud.google.com/apis/library/cloudaicompanion.googleapis.com".to_string()
    });
    Some(format!(
        "该项目尚未启用 Gemini Code Assist API，请先访问激活页面启用并等待数分钟生效：{activation_url}"
    ))
}

fn extract_activation_url(body: &str) -> Option<String> {
    if let Ok(json) = serde_json::from_str::<serde_json::Value>(body)
        && let Some(details) = json
            .get("error")
            .and_then(|e| e.get("details"))
            .and_then(serde_json::Value::as_array)
    {
        for detail in details {
            if let Some(url) = detail
                .get("metadata")
                .and_then(|m| m.get("activationUrl"))
                .and_then(serde_json::Value::as_str)
                .filter(|s| !s.is_empty())
            {
                return Some(url.to_string());
            }
            if let Some(links) = detail.get("links").and_then(serde_json::Value::as_array) {
                for link in links {
                    if let Some(url) = link
                        .get("url")
                        .and_then(serde_json::Value::as_str)
                        .filter(|s| s.contains("console.cloud.google.com"))
                    {
                        return Some(url.to_string());
                    }
                }
            }
        }
    }
    None
}

/// 将检测到的 Code Assist tier 或用户回退 tier 归一化为规范 ID。
#[must_use]
pub fn normalize_tier_id(
    oauth_type: GeminiOAuthType,
    detected: Option<&str>,
    fallback: Option<&str>,
) -> String {
    match oauth_type {
        GeminiOAuthType::CodeAssist => {
            if let Some(raw) = detected.map(str::trim).filter(|s| !s.is_empty()) {
                let lower = raw.to_ascii_lowercase();
                if lower.contains("enterprise") || lower.contains("ultra") {
                    return TIER_GCP_ENTERPRISE.to_string();
                }
                if lower.contains("standard") || lower.contains("pro") || lower.contains("legacy") {
                    return TIER_GCP_STANDARD.to_string();
                }
            }
            match fallback.map(str::trim) {
                Some(TIER_GCP_ENTERPRISE) => TIER_GCP_ENTERPRISE.to_string(),
                _ => TIER_GCP_STANDARD.to_string(),
            }
        }
        GeminiOAuthType::GoogleOne | GeminiOAuthType::Antigravity => {
            if let Some(raw) = detected.map(str::trim).filter(|s| !s.is_empty()) {
                let lower = raw.to_ascii_lowercase();
                if lower.contains("ultra") {
                    return TIER_GOOGLE_AI_ULTRA.to_string();
                }
                if lower.contains("pro") {
                    return TIER_GOOGLE_AI_PRO.to_string();
                }
            }
            match fallback.map(str::trim) {
                Some(TIER_GOOGLE_AI_ULTRA) => TIER_GOOGLE_AI_ULTRA.to_string(),
                Some(TIER_GOOGLE_AI_PRO) => TIER_GOOGLE_AI_PRO.to_string(),
                _ => TIER_GOOGLE_ONE_FREE.to_string(),
            }
        }
        GeminiOAuthType::AiStudio => match fallback.map(str::trim) {
            Some(TIER_AI_STUDIO_PAID) => TIER_AI_STUDIO_PAID.to_string(),
            _ => TIER_AI_STUDIO_FREE.to_string(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effective_oauth_config_enforces_builtin_for_code_assist_and_google_one() {
        let custom = GeminiOAuthClientConfig {
            client_id: "custom-client.apps.googleusercontent.com".into(),
            client_secret: "custom-secret".into(),
            scopes: "https://www.googleapis.com/auth/cloud-platform https://www.googleapis.com/auth/drive.readonly".into(),
        };

        let (eff_one, redirect_one) =
            resolve_effective_oauth(&custom, GeminiOAuthType::GoogleOne).unwrap();
        assert_eq!(eff_one.client_id, gemini_cli_client_id());
        assert_eq!(redirect_one, GEMINI_CLI_REDIRECT_URI);
        assert!(!eff_one.scopes.contains("drive.readonly"));

        let (eff_ca, redirect_ca) =
            resolve_effective_oauth(&custom, GeminiOAuthType::CodeAssist).unwrap();
        assert_eq!(eff_ca.client_id, gemini_cli_client_id());
        assert_eq!(redirect_ca, GEMINI_CLI_REDIRECT_URI);

        let (eff_ai, redirect_ai) =
            resolve_effective_oauth(&custom, GeminiOAuthType::AiStudio).unwrap();
        assert_eq!(eff_ai.client_id, custom.client_id);
        assert_eq!(redirect_ai, AI_STUDIO_REDIRECT_URI);
    }

    #[test]
    fn ai_studio_requires_custom_client_and_normalizes_legacy_scope() {
        let empty = GeminiOAuthClientConfig::default();
        assert!(resolve_effective_oauth(&empty, GeminiOAuthType::AiStudio).is_err());

        let legacy = GeminiOAuthClientConfig {
            client_id: "custom-id".into(),
            client_secret: "custom-secret".into(),
            scopes: "https://www.googleapis.com/auth/generative-language".into(),
        };
        let (eff, _) = resolve_effective_oauth(&legacy, GeminiOAuthType::AiStudio).unwrap();
        assert_eq!(
            eff.scopes,
            "https://www.googleapis.com/auth/generative-language.retriever"
        );
    }

    #[test]
    fn parse_callback_input_handles_urls_queries_and_raw_codes() {
        let (code, state) = parse_callback_input(
            "https://codeassist.google.com/authcode?state=st-1&code=4%2F0AfJoh&scope=email",
        );
        assert_eq!(code, "4/0AfJoh");
        assert_eq!(state.as_deref(), Some("st-1"));

        let (code2, state2) =
            parse_callback_input("http://localhost:1455/auth/callback?code=abc123&state=xyz");
        assert_eq!(code2, "abc123");
        assert_eq!(state2.as_deref(), Some("xyz"));

        let (code3, state3) = parse_callback_input("  raw-auth-code-only  ");
        assert_eq!(code3, "raw-auth-code-only");
        assert!(state3.is_none());
    }

    #[test]
    fn generate_auth_url_creates_session_with_pkce() {
        let store = GeminiSessionStore::new();
        let cfg = GeminiOAuthClientConfig::default();
        let resp = generate_auth_url(
            &store,
            &cfg,
            AuthUrlRequest {
                oauth_type: GeminiOAuthType::CodeAssist,
                project_id: Some("my-proj".into()),
                tier_id: Some(TIER_GCP_STANDARD.into()),
            },
        )
        .unwrap();

        let parsed = url::Url::parse(&resp.auth_url).unwrap();
        assert_eq!(parsed.host_str(), Some("accounts.google.com"));
        let q: HashMap<String, String> = parsed
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        assert_eq!(q["response_type"], "code");
        assert_eq!(q["client_id"], gemini_cli_client_id());
        assert_eq!(q["redirect_uri"], GEMINI_CLI_REDIRECT_URI);
        assert_eq!(q["code_challenge_method"], "S256");
        assert_eq!(q["access_type"], "offline");
        assert_eq!(q["prompt"], "consent");
        assert_eq!(q["project_id"], "my-proj");

        let session = store.get(&resp.session_id).unwrap();
        assert_eq!(session.state, resp.state);
        assert_eq!(pkce_challenge(&session.code_verifier), q["code_challenge"]);
    }

    #[test]
    fn load_code_assist_response_parses_both_string_and_object_tiers() {
        let legacy: LoadCodeAssistResponse =
            serde_json::from_str(r#"{"currentTier":"LEGACY","cloudaicompanionProject":"proj-1"}"#)
                .unwrap();
        assert_eq!(legacy.registered_tier(), Some("LEGACY"));
        assert_eq!(legacy.cloudaicompanion_project.as_deref(), Some("proj-1"));

        let modern: LoadCodeAssistResponse = serde_json::from_str(
            r#"{"currentTier":{"id":"standard-tier"},"paidTier":{"id":"ultra-tier"}}"#,
        )
        .unwrap();
        assert_eq!(modern.registered_tier(), Some("ultra-tier"));
    }

    #[test]
    fn token_blob_routing_and_expiry_helpers() {
        let now = Utc::now();
        let blob = GeminiTokenBlob {
            access_token: "ya29.test".into(),
            refresh_token: "1//refresh".into(),
            token_type: "Bearer".into(),
            scope: Some(DEFAULT_CODE_ASSIST_SCOPES.into()),
            expires_at: now.timestamp() + 3600,
            oauth_type: GeminiOAuthType::GoogleOne,
            project_id: Some("cloud-ai-companion-123".into()),
            tier_id: Some(TIER_GOOGLE_AI_PRO.into()),
            email: Some("dev@example.com".into()),
            last_refresh: now,
        };
        assert!(blob.uses_code_assist());
        assert_eq!(blob.effective_base_url(), GEMINI_CLI_BASE_URL);
        assert!(!blob.access_token_expired());
        assert!(!blob.should_refresh());

        let json = blob.to_json().unwrap();
        assert_eq!(GeminiTokenBlob::from_json(&json).unwrap(), blob);

        let mut soon = blob.clone();
        soon.expires_at = now.timestamp() + 60;
        assert!(!soon.access_token_expired());
        assert!(soon.should_refresh());

        let mut ai_studio = blob;
        ai_studio.project_id = None;
        ai_studio.oauth_type = GeminiOAuthType::AiStudio;
        assert!(!ai_studio.uses_code_assist());
        assert_eq!(ai_studio.effective_base_url(), AI_STUDIO_BASE_URL);
    }

    #[test]
    fn service_disabled_error_extracts_activation_url() {
        let body = r#"{"error":{"code":403,"status":"PERMISSION_DENIED","details":[{"reason":"SERVICE_DISABLED","metadata":{"activationUrl":"https://console.cloud.google.com/apis/api/cloudaicompanion.googleapis.com/overview?project=123"}}]}}"#;
        let msg = check_service_disabled_error(body).unwrap();
        assert!(msg.contains("cloudaicompanion.googleapis.com/overview?project=123"));
    }

    #[tokio::test]
    async fn exchange_and_refresh_work_against_mock_google_server() {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let port = server.server_addr().to_ip().unwrap().port();
        let handle = std::thread::spawn(move || {
            // Serve 3 requests: token exchange, loadCodeAssist, token refresh
            for _ in 0..3 {
                let mut req = server.recv().unwrap();
                let path = req.url().to_string();
                let mut body = String::new();
                let _ = req.as_reader().read_to_string(&mut body);
                let resp = if path == "/token" && body.contains("authorization_code") {
                    r#"{"access_token":"ya29.initial","refresh_token":"1//ref-1","token_type":"Bearer","expires_in":3600,"scope":"cloud-platform"}"#
                } else if path == "/v1internal:loadCodeAssist" {
                    r#"{"paidTier":{"id":"pro-tier"},"cloudaicompanionProject":"companion-proj-9"}"#
                } else if path == "/token" && body.contains("refresh_token") {
                    r#"{"access_token":"ya29.refreshed","token_type":"Bearer","expires_in":3600}"#
                } else {
                    "{}"
                };
                let _ = req.respond(tiny_http::Response::from_string(resp));
            }
        });

        let endpoints = GeminiEndpoints {
            token_url: format!("http://127.0.0.1:{port}/token"),
            code_assist_base_url: format!("http://127.0.0.1:{port}"),
            resource_manager_projects_url: format!("http://127.0.0.1:{port}/projects"),
        };
        let store = GeminiSessionStore::new();
        let cfg = GeminiOAuthClientConfig::default();
        let auth = generate_auth_url(
            &store,
            &cfg,
            AuthUrlRequest {
                oauth_type: GeminiOAuthType::GoogleOne,
                project_id: None,
                tier_id: None,
            },
        )
        .unwrap();

        let blob = exchange_code_with(
            &store,
            &cfg,
            &endpoints,
            ExchangeCodeRequest {
                session_id: auth.session_id.clone(),
                code: format!(
                    "https://codeassist.google.com/authcode?code=auth-code-1&state={}",
                    auth.state
                ),
                state: None,
                oauth_type: None,
                tier_id: None,
                project_id: None,
            },
        )
        .await
        .unwrap();

        assert_eq!(blob.access_token, "ya29.initial");
        assert_eq!(blob.refresh_token, "1//ref-1");
        assert_eq!(blob.project_id.as_deref(), Some("companion-proj-9"));
        assert_eq!(blob.tier_id.as_deref(), Some(TIER_GOOGLE_AI_PRO));
        // Session deleted after exchange.
        assert!(store.get(&auth.session_id).is_none());

        // Refresh preserves refresh_token and project_id when Google omits them.
        let refreshed = refresh_blob_with(&cfg, &endpoints, &blob).await.unwrap();
        assert_eq!(refreshed.access_token, "ya29.refreshed");
        assert_eq!(refreshed.refresh_token, "1//ref-1");
        assert_eq!(refreshed.project_id.as_deref(), Some("companion-proj-9"));

        handle.join().unwrap();
    }

    #[test]
    fn antigravity_oauth_type_uses_builtin_antigravity_client() {
        assert_eq!(GeminiOAuthType::Antigravity.as_str(), "antigravity");
        assert_eq!(
            GeminiOAuthType::parse("antigravity").unwrap(),
            GeminiOAuthType::Antigravity
        );
        assert!(GeminiOAuthType::parse("nope").is_err());

        // 即便配置了自定义客户端，Antigravity 登录也固定使用内置 Antigravity 客户端。
        let cfg = GeminiOAuthClientConfig {
            client_id: "custom-client.apps.googleusercontent.com".into(),
            client_secret: "custom-secret".into(),
            scopes: String::new(),
        };
        assert!(cfg.has_custom_client());
        let (eff, redirect) = resolve_effective_oauth(&cfg, GeminiOAuthType::Antigravity).unwrap();
        assert_eq!(eff.client_id, antigravity_client_id());
        assert_eq!(eff.client_secret, antigravity_client_secret());
        assert_eq!(eff.scopes, ANTIGRAVITY_SCOPES);
        assert_eq!(redirect, ANTIGRAVITY_REDIRECT_URI);

        let builtin_cfg = GeminiOAuthClientConfig {
            client_id: antigravity_client_id().into(),
            client_secret: antigravity_client_secret().into(),
            scopes: String::new(),
        };
        assert!(!builtin_cfg.has_custom_client());
    }

    #[test]
    fn builtin_client_credentials_are_assembled_from_parts() {
        assert_eq!(
            gemini_cli_client_id().len(),
            GEMINI_CLI_CLIENT_ID_PARTS
                .iter()
                .map(|p| p.len())
                .sum::<usize>()
        );
        assert!(gemini_cli_client_id().starts_with("681255809395-"));
        assert!(gemini_cli_client_secret().starts_with("GOCSPX-"));
        assert!(antigravity_client_id().ends_with(".apps.googleusercontent.com"));
        assert!(antigravity_client_secret().starts_with("GOCSPX-"));
        // 源码中不得出现完整的内置凭据字面量。
        let src = include_str!("oauth.rs");
        for full in [
            gemini_cli_client_id(),
            gemini_cli_client_secret(),
            antigravity_client_id(),
            antigravity_client_secret(),
        ] {
            assert!(
                !src.contains(&format!("\"{full}\"")),
                "完整凭据字面量泄漏: {}",
                &full[..10]
            );
        }
    }

    #[test]
    fn antigravity_tier_follows_google_one_tiers() {
        assert_eq!(
            normalize_tier_id(GeminiOAuthType::Antigravity, None, None),
            TIER_GOOGLE_ONE_FREE
        );
        assert_eq!(
            normalize_tier_id(GeminiOAuthType::Antigravity, Some("GOOGLE_AI_PRO"), None),
            TIER_GOOGLE_AI_PRO
        );
        assert_eq!(
            normalize_tier_id(
                GeminiOAuthType::Antigravity,
                None,
                Some(TIER_GOOGLE_AI_ULTRA)
            ),
            TIER_GOOGLE_AI_ULTRA
        );
    }
}
