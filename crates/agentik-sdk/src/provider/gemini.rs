//! Google Gemini provider preset（支持 OAuth 订阅 / Code Assist / AI Studio OAuth 与 API Key）。
//!
//! - OAuth 模式：通过 [`oauth`] 完成 Google OAuth2（Google One / GCP Code Assist / AI Studio），
//!   产出的 [`oauth::GeminiTokenBlob`] JSON 持久化在 `ProviderConfig::api_key` 中，由 `Model::new`
//!   自动按 `project_id` 路由至 Code Assist (`daily-cloudcode-pa.googleapis.com/v1internal`) 或
//!   AI Studio (`generativelanguage.googleapis.com/v1beta`)，并启用 401 自动刷新自愈。
//! - API Key 模式：直接填入 AI Studio API Key（`AIza...`），走 `x-goog-api-key` 头访问 `v1beta`。
//! - Antigravity 模式（[`oauth::GeminiOAuthType::Antigravity`]）：使用 Antigravity 官方 OAuth
//!   客户端登录，推理请求携带 Antigravity `User-Agent` 与信封字段。后端只接受带推理档位
//!   后缀的 Gemini 4 模型 ID（如 `gemini-4-neon-high`）。

pub mod oauth;

use crate::http::auth::AuthMethod;
use crate::model::model_info::ModelInfoBuilder;
use crate::model::{ModelInfo, ProviderType};
use crate::provider::ProviderPreset;
use crate::types::ReasoningEffort;
use crate::wire::WireProtocolKind;

pub const MODEL_GEMINI_4_NEON: &str = "gemini-4-neon";
pub const MODEL_GEMINI_4_HYDROGEN: &str = "gemini-4-hydrogen";
pub const MODEL_GEMINI_4_CARBON: &str = "gemini-4-carbon";
pub const MODEL_GEMINI_2_5_PRO: &str = "gemini-2.5-pro";
pub const MODEL_GEMINI_2_5_FLASH: &str = "gemini-2.5-flash";
pub const MODEL_GEMINI_3_FLASH: &str = "gemini-3-flash";
pub const MODEL_GEMINI_3_1_PRO_PREVIEW: &str = "gemini-3.1-pro-preview";
pub const MODEL_GEMINI_3_5_FLASH: &str = "gemini-3.5-flash";

const GEMINI_CONTEXT_WINDOW: u64 = 1_048_576;
const GEMINI_MAX_OUTPUT_TOKENS: u64 = 65_536;

/// 默认走 Code Assist 根地址（与 OAuth 默认模式对齐；AI Studio 模式在 `Model::new` 自动切换）。
pub const DEFAULT_BASE_URL: &str = oauth::GEMINI_CLI_BASE_URL;

pub struct GeminiProvider;

impl ProviderPreset for GeminiProvider {
    fn provider_type() -> ProviderType {
        ProviderType::Gemini
    }

    fn preset_models() -> Vec<ModelInfo> {
        Self::model_definitions()
    }

    fn default_base_url() -> &'static str {
        DEFAULT_BASE_URL
    }

    fn known_base_urls() -> Vec<&'static str> {
        vec![oauth::GEMINI_CLI_BASE_URL, oauth::AI_STUDIO_BASE_URL]
    }

    fn default_auth_method() -> AuthMethod {
        AuthMethod::GeminiOAuth
    }

    fn wire_protocol() -> WireProtocolKind {
        WireProtocolKind::Gemini
    }
}

impl GeminiProvider {
    pub fn preset_models() -> Vec<ModelInfo> {
        <Self as ProviderPreset>::preset_models()
    }

    fn model_definitions() -> Vec<ModelInfo> {
        let mut models = vec![
            entry_with_effort(
                MODEL_GEMINI_4_NEON,
                GEMINI_CONTEXT_WINDOW,
                Some(ReasoningEffort::Xhigh),
            ),
            entry_with_effort(
                MODEL_GEMINI_4_HYDROGEN,
                GEMINI_CONTEXT_WINDOW,
                Some(ReasoningEffort::Xhigh),
            ),
            entry(MODEL_GEMINI_2_5_PRO, GEMINI_CONTEXT_WINDOW, true),
            entry(MODEL_GEMINI_2_5_FLASH, GEMINI_CONTEXT_WINDOW, true),
            entry(MODEL_GEMINI_3_FLASH, GEMINI_CONTEXT_WINDOW, true),
            entry("gemini-3-flash-preview", GEMINI_CONTEXT_WINDOW, true),
            entry(MODEL_GEMINI_3_1_PRO_PREVIEW, GEMINI_CONTEXT_WINDOW, true),
            entry("gemini-3.1-flash-lite", GEMINI_CONTEXT_WINDOW, true),
            entry(MODEL_GEMINI_3_5_FLASH, GEMINI_CONTEXT_WINDOW, true),
            entry("gemini-3.5-flash-lite", GEMINI_CONTEXT_WINDOW, true),
            entry("gemini-2.0-flash", GEMINI_CONTEXT_WINDOW, false),
        ];
        // Antigravity 后端只接受带推理档位后缀的 Gemini 4 模型 ID
        // （如 `gemini-4-neon-high`；不带后缀的 ID 返回 404）。档位由模型 ID 自带，
        // 请求里不再发送 `thinkingConfig`。
        models.extend(tiered_entries(MODEL_GEMINI_4_NEON, &TIERS_WITH_XHIGH));
        models.extend(tiered_entries(MODEL_GEMINI_4_CARBON, &TIERS_STANDARD));
        models.extend(tiered_entries(MODEL_GEMINI_4_HYDROGEN, &TIERS_WITH_XHIGH));
        models
    }
}

const TIERS_WITH_XHIGH: [&str; 4] = ["low", "medium", "high", "xhigh"];
const TIERS_STANDARD: [&str; 3] = ["low", "medium", "high"];

fn tiered_entries(base: &str, tiers: &[&str]) -> Vec<ModelInfo> {
    tiers
        .iter()
        .map(|tier| entry(&format!("{base}-{tier}"), GEMINI_CONTEXT_WINDOW, false))
        .collect()
}

fn entry(name: &str, context_length: u64, thinking: bool) -> ModelInfo {
    entry_with_effort(
        name,
        context_length,
        thinking.then_some(ReasoningEffort::High),
    )
}

fn entry_with_effort(
    name: &str,
    context_length: u64,
    max_effort: Option<ReasoningEffort>,
) -> ModelInfo {
    let thinking = max_effort.is_some();
    let mut builder = ModelInfoBuilder::new(name)
        .context(context_length, GEMINI_MAX_OUTPUT_TOKENS)
        .capabilities(true, true, true, thinking)
        .pricing(0.0, 0.0);
    if let Some(effort) = max_effort {
        builder = builder.thinking_enabled(None).max_reasoning_effort(effort);
    }
    builder.build()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gemini_preset_catalogue_and_defaults() {
        let models = GeminiProvider::preset_models();
        let neon = models
            .iter()
            .find(|m| m.model_name == MODEL_GEMINI_4_NEON)
            .expect("preset contains gemini-4-neon");
        assert_eq!(neon.context_length, GEMINI_CONTEXT_WINDOW);
        assert_eq!(neon.max_output_tokens, GEMINI_MAX_OUTPUT_TOKENS);
        assert_eq!(neon.max_reasoning_effort, Some(ReasoningEffort::Xhigh));

        let hydrogen = models
            .iter()
            .find(|m| m.model_name == MODEL_GEMINI_4_HYDROGEN)
            .expect("preset contains gemini-4-hydrogen");
        assert_eq!(hydrogen.context_length, GEMINI_CONTEXT_WINDOW);
        assert_eq!(hydrogen.max_output_tokens, GEMINI_MAX_OUTPUT_TOKENS);
        assert_eq!(hydrogen.max_reasoning_effort, Some(ReasoningEffort::Xhigh));

        assert!(models.iter().any(|m| m.model_name == MODEL_GEMINI_2_5_PRO));
        assert!(
            models
                .iter()
                .any(|m| m.model_name == MODEL_GEMINI_2_5_FLASH)
        );
        assert!(
            models
                .iter()
                .any(|m| m.model_name == MODEL_GEMINI_3_5_FLASH)
        );
        assert_eq!(
            <GeminiProvider as ProviderPreset>::default_auth_method(),
            AuthMethod::GeminiOAuth
        );
        assert_eq!(
            <GeminiProvider as ProviderPreset>::wire_protocol(),
            WireProtocolKind::Gemini
        );
        assert_eq!(
            <GeminiProvider as ProviderPreset>::known_base_urls(),
            vec![oauth::GEMINI_CLI_BASE_URL, oauth::AI_STUDIO_BASE_URL]
        );
    }

    #[test]
    fn preset_contains_antigravity_tier_suffixed_gemini_4_models() {
        let models = GeminiProvider::preset_models();
        for name in [
            "gemini-4-neon-low",
            "gemini-4-neon-high",
            "gemini-4-neon-xhigh",
            "gemini-4-carbon-medium",
            "gemini-4-hydrogen-high",
        ] {
            let info = models
                .iter()
                .find(|m| m.model_name == name)
                .unwrap_or_else(|| panic!("preset contains {name}"));
            assert!(!info.thinking_enabled, "{name} carries its tier in the id");
        }
        assert!(
            models
                .iter()
                .all(|m| m.model_name != "gemini-4-carbon-xhigh"),
            "carbon has no xhigh tier"
        );
    }
}
