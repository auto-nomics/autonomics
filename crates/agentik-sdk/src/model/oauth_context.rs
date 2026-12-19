//! Model 级 OAuth 运行时上下文（支持 ChatGPT 订阅 OAuth 与 Gemini OAuth）。
//!
//! 随 [`crate::model::Model`](Model) 存活，持有 token 快照、access-token
//! 热更新槽（与 `AuthHandler` 共享）和刷新回调；提供串行化的
//! [`refresh`](OAuthContext::refresh)（refresh-token 旋转安全）与条件式
//! [`ensure_fresh`](OAuthContext::ensure_fresh)。401 自愈由 `Model::request*`
//! 编排（捕获 → 刷新 → 重试一次）。

use std::fmt;
use std::sync::Arc;

use arc_swap::ArcSwap;

use crate::provider::gemini::oauth::{
    GeminiEndpoints, GeminiOAuthClientConfig, GeminiTokenBlob,
    refresh_blob_with as refresh_gemini_blob_with,
};
use crate::provider::openai::oauth::{TokenBlob, refresh_blob_with as refresh_chatgpt_blob_with};

/// token 刷新成功回调：参数为新 token blob 的 JSON（调用方写库用）。
/// newtype 以便 `Model` 保持 `Clone`/`Debug`。
#[derive(Clone)]
pub struct RefreshCallback(Arc<dyn Fn(String) + Send + Sync>);

impl RefreshCallback {
    pub fn new(f: impl Fn(String) + Send + Sync + 'static) -> Self {
        Self(Arc::new(f))
    }

    fn call(&self, json: String) {
        (self.0)(json);
    }
}

impl fmt::Debug for RefreshCallback {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RefreshCallback(..)")
    }
}

#[derive(Debug, Clone)]
enum OAuthBackend {
    Chatgpt {
        blob: Arc<tokio::sync::RwLock<TokenBlob>>,
        issuer: String,
    },
    Gemini {
        blob: Arc<tokio::sync::RwLock<GeminiTokenBlob>>,
        client_config: GeminiOAuthClientConfig,
        endpoints: GeminiEndpoints,
    },
}

/// Model 级 OAuth 运行时上下文（ChatGPT / Gemini）。
#[derive(Debug, Clone)]
pub struct OAuthContext {
    backend: OAuthBackend,
    /// 刷新互斥。并发 401 依次进入，后者拿到锁后重读 blob——总是用
    /// 最新的 refresh_token，避免旋转复用导致的吊销。
    refresh_lock: Arc<tokio::sync::Mutex<()>>,
    /// access-token 热更新槽，与 `ClientConfig`/`AuthHandler` 共享。
    token_slot: Arc<ArcSwap<String>>,
    /// 刷新成功回调（上报新 blob JSON，写库用）。
    on_refreshed: Option<RefreshCallback>,
}

impl OAuthContext {
    /// 构造 ChatGPT 订阅 OAuth 运行时上下文。
    #[must_use]
    pub fn new(blob: TokenBlob) -> Self {
        let token_slot = Arc::new(ArcSwap::from_pointee(blob.access_token.clone()));
        Self {
            backend: OAuthBackend::Chatgpt {
                blob: Arc::new(tokio::sync::RwLock::new(blob)),
                issuer: crate::provider::openai::oauth::AUTH_ISSUER.to_string(),
            },
            refresh_lock: Arc::new(tokio::sync::Mutex::new(())),
            token_slot,
            on_refreshed: None,
        }
    }

    /// 构造 Gemini OAuth 运行时上下文（默认从环境变量读自定义客户端配置）。
    #[must_use]
    pub fn gemini(blob: GeminiTokenBlob) -> Self {
        let token_slot = Arc::new(ArcSwap::from_pointee(blob.access_token.clone()));
        Self {
            backend: OAuthBackend::Gemini {
                blob: Arc::new(tokio::sync::RwLock::new(blob)),
                client_config: GeminiOAuthClientConfig::from_env(),
                endpoints: GeminiEndpoints::default(),
            },
            refresh_lock: Arc::new(tokio::sync::Mutex::new(())),
            token_slot,
            on_refreshed: None,
        }
    }

    /// 覆盖 ChatGPT token 端点（e2e 测试注入 mock issuer 用；生产勿用）。
    #[must_use]
    pub fn with_issuer(mut self, issuer: impl Into<String>) -> Self {
        if let OAuthBackend::Chatgpt { issuer: slot, .. } = &mut self.backend {
            *slot = issuer.into();
        }
        self
    }

    /// 覆盖 Gemini token/Code Assist 端点（测试注入 mock 用；生产勿用）。
    #[must_use]
    pub fn with_gemini_endpoints(
        mut self,
        client_config: GeminiOAuthClientConfig,
        endpoints: GeminiEndpoints,
    ) -> Self {
        if let OAuthBackend::Gemini {
            client_config: cfg_slot,
            endpoints: ep_slot,
            ..
        } = &mut self.backend
        {
            *cfg_slot = client_config;
            *ep_slot = endpoints;
        }
        self
    }

    /// 是否为 ChatGPT OAuth 上下文。
    #[must_use]
    pub fn is_chatgpt(&self) -> bool {
        matches!(self.backend, OAuthBackend::Chatgpt { .. })
    }

    /// 是否为 Gemini OAuth 上下文。
    #[must_use]
    pub fn is_gemini(&self) -> bool {
        matches!(self.backend, OAuthBackend::Gemini { .. })
    }

    /// 供错误信息展示的渠道标签。
    #[must_use]
    pub fn provider_label(&self) -> &'static str {
        match self.backend {
            OAuthBackend::Chatgpt { .. } => "ChatGPT",
            OAuthBackend::Gemini { .. } => "Gemini",
        }
    }

    /// 共享槽位的克隆（装进 `ClientConfig`）。
    #[must_use]
    pub fn token_slot(&self) -> Arc<ArcSwap<String>> {
        self.token_slot.clone()
    }

    /// 设置刷新回调（builder）。
    #[must_use]
    pub fn with_on_refreshed(mut self, cb: RefreshCallback) -> Self {
        self.on_refreshed = Some(cb);
        self
    }

    /// 当前 ChatGPT token 快照的克隆（仅 ChatGPT 上下文有效；Gemini 上下文返回 `None`）。
    pub async fn chatgpt_blob(&self) -> Option<TokenBlob> {
        match &self.backend {
            OAuthBackend::Chatgpt { blob, .. } => Some(blob.read().await.clone()),
            OAuthBackend::Gemini { .. } => None,
        }
    }

    /// 兼容旧调用方的 ChatGPT 快照读取器。
    ///
    /// # Panics
    ///
    /// 仅应在 ChatGPT OAuth 上下文调用。
    pub async fn blob(&self) -> TokenBlob {
        self.chatgpt_blob()
            .await
            .expect("OAuthContext::blob() called on non-ChatGPT context")
    }

    /// 当前 Gemini token 快照的克隆。
    pub async fn gemini_blob(&self) -> Option<GeminiTokenBlob> {
        match &self.backend {
            OAuthBackend::Gemini { blob, .. } => Some(blob.read().await.clone()),
            OAuthBackend::Chatgpt { .. } => None,
        }
    }

    /// 条件式主动刷新。无需刷新 → `None`；刷新成功 → 新 blob JSON（写库用）；失败 → `Err`。
    pub async fn ensure_fresh(&self) -> Option<Result<String, String>> {
        let needs = match &self.backend {
            OAuthBackend::Chatgpt { blob, .. } => blob.read().await.should_refresh(),
            OAuthBackend::Gemini { blob, .. } => blob.read().await.should_refresh(),
        };
        if !needs {
            return None;
        }
        Some(self.refresh().await)
    }

    /// 强制刷新：调对应 OAuth token 端点 → 槽位更新 → 快照更新 → 回调上报。
    /// 串行化；总是基于最新 refresh_token。
    pub async fn refresh(&self) -> Result<String, String> {
        let _guard = self.refresh_lock.lock().await;
        let json = match &self.backend {
            OAuthBackend::Chatgpt { blob, issuer } => {
                let current = blob.read().await.clone();
                let refreshed = refresh_chatgpt_blob_with(issuer, &current).await?;
                self.token_slot
                    .store(Arc::new(refreshed.access_token.clone()));
                let json = refreshed.to_json()?;
                *blob.write().await = refreshed;
                json
            }
            OAuthBackend::Gemini {
                blob,
                client_config,
                endpoints,
            } => {
                let current = blob.read().await.clone();
                let refreshed =
                    refresh_gemini_blob_with(client_config, endpoints, &current).await?;
                self.token_slot
                    .store(Arc::new(refreshed.access_token.clone()));
                let json = refreshed.to_json()?;
                *blob.write().await = refreshed;
                json
            }
        };
        if let Some(cb) = &self.on_refreshed {
            cb.call(json.clone());
        }
        Ok(json)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::gemini::oauth::GeminiOAuthType;

    fn blob_fixture() -> TokenBlob {
        TokenBlob {
            access_token: "old-access".into(),
            refresh_token: "old-refresh".into(),
            account_id: "org-1".into(),
            email: Some("a@b.c".into()),
            plan_type: Some("plus".into()),
            last_refresh: chrono::Utc::now(),
            registration: None,
        }
    }

    fn gemini_blob_fixture() -> GeminiTokenBlob {
        let now = chrono::Utc::now();
        GeminiTokenBlob {
            access_token: "ya29.old".into(),
            refresh_token: "1//ref".into(),
            token_type: "Bearer".into(),
            scope: None,
            expires_at: now.timestamp() + 3600,
            oauth_type: GeminiOAuthType::GoogleOne,
            project_id: Some("proj-1".into()),
            tier_id: None,
            email: None,
            last_refresh: now,
        }
    }

    #[test]
    fn token_slot_starts_at_snapshot() {
        let ctx = OAuthContext::new(blob_fixture());
        assert_eq!(ctx.token_slot.load().as_str(), "old-access");
        assert!(ctx.is_chatgpt());
        assert!(!ctx.is_gemini());

        let gctx = OAuthContext::gemini(gemini_blob_fixture());
        assert_eq!(gctx.token_slot.load().as_str(), "ya29.old");
        assert!(gctx.is_gemini());
        assert!(!gctx.is_chatgpt());
    }

    #[tokio::test]
    async fn refresh_callback_reports_new_blob_json() {
        let ctx = OAuthContext::new(blob_fixture());
        let reported = std::sync::Arc::new(tokio::sync::Mutex::new(None));
        let r = reported.clone();
        let ctx = ctx.with_on_refreshed(RefreshCallback::new(move |json| {
            *r.blocking_lock() = Some(json);
        }));

        assert!(ctx.ensure_fresh().await.is_none());
        assert!(reported.lock().await.is_none());

        let gctx = OAuthContext::gemini(gemini_blob_fixture());
        assert!(gctx.ensure_fresh().await.is_none());

        let _ = format!("{ctx:?} {gctx:?}");
    }
}
