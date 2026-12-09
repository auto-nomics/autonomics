//! Google Gemini wire protocol adapter (Code Assist `v1internal` & AI Studio `v1beta`).
//!
//! 将 SDK 规范 IR（Anthropic `MessageCreateParams` / `Message` / `MessageStreamEvent`）
//! 双向翻译为 Google Gemini `GenerateContent` 协议，移植自 sub2api
//! `gemini_messages_compat_service.go` 与 `gemini_compat_thinking.go`：
//!
//! - **Code Assist 模式**（OAuth 且含 `project_id`）：
//!   `POST /v1internal:streamGenerateContent?alt=sse`（流式）或 `/v1internal:generateContent`，
//!   请求体包一层 `{"model": ..., "project": ..., "request": ...}`，附加 `User-Agent: GeminiCLI/...`，
//!   响应自动解包 `{"response": ...}`。
//! - **Antigravity 模式**（[`GeminiWire::antigravity`]）：同一端点，但以 Antigravity 客户端
//!   身份发请求（Antigravity `User-Agent`，信封含 `requestId` / `userAgent` / `requestType`）。
//! - **AI Studio 模式**（AI Studio OAuth 无 `project_id` 或 API Key）：
//!   `POST /v1beta/models/{model}:streamGenerateContent?alt=sse` 或 `:generateContent`，
//!   请求/响应均为原生 `GenerateContent` 结构。

use std::collections::HashMap;

use serde_json::{Map, Value, json};

use crate::provider::gemini::oauth::{
    ANTIGRAVITY_REQUEST_TYPE_AGENT, ANTIGRAVITY_USER_AGENT_NAME, GEMINI_CLI_USER_AGENT,
    antigravity_user_agent,
};
use crate::types::errors::{AnthropicError, Result};
use crate::types::messages::{
    ContentBlock, ContentBlockParam, ImageSource, Message, MessageContent, MessageCreateParams,
    MessageOrigin, Role, StopReason,
};
use crate::types::reasoning::{ReasoningConfig, ReasoningEffort, ThinkingKind};
use crate::types::shared::{RequestId, Usage};
use crate::types::streaming::{
    ContentBlockDelta, MessageDelta, MessageDeltaUsage, MessageStreamEvent,
};
use crate::types::tools::{ToolChoice, ToolDefinition};
use crate::wire::{ProtocolFeatures, StreamState, ThinkingSupport, WireProtocol, WireRequest};

/// Gemini 2.5+/3.x 历史 `functionCall` 缺失真实思考签名时的占位签名（与 sub2api 一致）。
pub const DUMMY_THOUGHT_SIGNATURE: &str = "skip_thought_signature_validator";

/// Antigravity `requestId` 形态：`agent/<会话 UUID>/<毫秒时间戳>/<轨迹 UUID>/<步序号>`。
fn antigravity_request_id() -> String {
    let now_ms = chrono::Utc::now().timestamp_millis();
    format!(
        "agent/{}/{}/{}/1",
        uuid::Uuid::new_v4(),
        now_ms,
        uuid::Uuid::new_v4()
    )
}

const GEMINI_25_PRO_MAX_THINKING_BUDGET: u32 = 32_768;
const GEMINI_25_PRO_MIN_THINKING_BUDGET: u32 = 128;
const GEMINI_25_FLASH_MAX_THINKING_BUDGET: u32 = 24_576;
const GEMINI_25_FLASH_LITE_MIN_THINKING_BUDGET: u32 = 512;

/// Gemini 协议适配器：通过 `project_id` 决定走 Code Assist (`v1internal`) 还是 AI Studio (`v1beta`)，
/// 并由 `antigravity` 决定是否以 Antigravity 客户端身份发请求（见 [`GeminiWire::antigravity`]）。
#[derive(Debug, Clone, Default)]
pub struct GeminiWire {
    project_id: Option<String>,
    antigravity: bool,
}

impl GeminiWire {
    /// AI Studio / 标准 `v1beta` 模式。
    #[must_use]
    pub fn ai_studio() -> Self {
        Self {
            project_id: None,
            antigravity: false,
        }
    }

    /// Code Assist `v1internal` 模式（OAuth 且携带 GCP/Google One `project_id`）。
    #[must_use]
    pub fn code_assist(project_id: impl Into<String>) -> Self {
        Self::code_assist_inner(project_id, false)
    }

    /// Antigravity 客户端模式：Code Assist `v1internal`，但请求携带 Antigravity 的
    /// `User-Agent` 与信封字段。
    ///
    /// 实测同一 access token 下，`GeminiCLI/...` UA 会被后端以
    /// `SUBSCRIPTION_REQUIRED` (403) 拒绝，而 Antigravity UA 可以通过。
    #[must_use]
    pub fn antigravity(project_id: impl Into<String>) -> Self {
        Self::code_assist_inner(project_id, true)
    }

    fn code_assist_inner(project_id: impl Into<String>, antigravity: bool) -> Self {
        let pid = project_id.into();
        let pid = pid.trim().to_string();
        Self {
            project_id: (!pid.is_empty()).then_some(pid),
            antigravity,
        }
    }

    /// 是否以 Antigravity 客户端身份发请求。
    #[must_use]
    pub fn is_antigravity(&self) -> bool {
        self.antigravity
    }

    #[must_use]
    pub fn is_code_assist(&self) -> bool {
        self.project_id.is_some()
    }
}

impl WireProtocol for GeminiWire {
    fn id(&self) -> &'static str {
        "gemini"
    }

    fn features(&self) -> ProtocolFeatures {
        ProtocolFeatures {
            thinking: ThinkingSupport::OpenaiEffort,
            tool_use: true,
            parallel_tool_calls: true,
            image_input: true,
            system_as_message: false,
            signed_thinking: true,
        }
    }

    fn encode_request(&self, params: &MessageCreateParams, streaming: bool) -> Result<WireRequest> {
        let inner = build_generate_content_request(params, streaming);
        let (endpoint_path, body_value, headers) = if let Some(project_id) = &self.project_id {
            let endpoint = if streaming {
                "/v1internal:streamGenerateContent?alt=sse".to_string()
            } else {
                "/v1internal:generateContent".to_string()
            };
            let envelope = if self.antigravity {
                // Antigravity 客户端信封：`userAgent` / `requestType` / `requestId` 与
                // 官方 CLI 的形态一致（模型 ID 需自带推理档位后缀，如
                // `gemini-4-neon-high`，不带后缀的 ID 会被后端以 404 拒绝）。
                json!({
                    "project": project_id,
                    "requestId": antigravity_request_id(),
                    "request": inner,
                    "model": params.model,
                    "userAgent": ANTIGRAVITY_USER_AGENT_NAME,
                    "requestType": ANTIGRAVITY_REQUEST_TYPE_AGENT,
                })
            } else {
                json!({
                    "model": params.model,
                    "project": project_id,
                    "request": inner,
                })
            };
            let user_agent = if self.antigravity {
                antigravity_user_agent()
            } else {
                GEMINI_CLI_USER_AGENT
            };
            let headers = vec![("User-Agent", user_agent)];
            (endpoint, envelope, headers)
        } else {
            let model_segment = params.model.trim_start_matches("models/");
            let endpoint = if streaming {
                format!("/v1beta/models/{model_segment}:streamGenerateContent?alt=sse")
            } else {
                format!("/v1beta/models/{model_segment}:generateContent")
            };
            (endpoint, inner, Vec::new())
        };

        let body = serde_json::to_vec(&body_value).map_err(|e| AnthropicError::Connection {
            message: format!("failed to serialize Gemini request body: {e}"),
        })?;

        Ok(WireRequest {
            endpoint_path,
            body,
            headers,
        })
    }

    fn decode_response(
        &self,
        status: u16,
        body: &str,
        request_id: Option<RequestId>,
    ) -> Result<Message> {
        if !(200..300).contains(&status) {
            return Err(AnthropicError::from_status(status, body.to_string()));
        }
        let raw: Value = serde_json::from_str(body).map_err(|e| {
            AnthropicError::StreamError(format!(
                "failed to parse Gemini response JSON: {e}: {}",
                body.chars().take(400).collect::<String>()
            ))
        })?;
        let resp = unwrap_code_assist_response(&raw);

        let id = resp
            .get("responseId")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("msg_{}", uuid::Uuid::new_v4().simple()));
        let model = resp
            .get("modelVersion")
            .and_then(Value::as_str)
            .map(ToString::to_string);

        let candidate = resp
            .get("candidates")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first());

        let mut content = Vec::new();
        let mut saw_tool_use = false;

        if let Some(parts) = candidate
            .and_then(|c| c.get("content"))
            .and_then(|c| c.get("parts"))
            .and_then(Value::as_array)
        {
            for part in parts {
                if let Some(fc) = part.get("functionCall").and_then(Value::as_object) {
                    let name = fc
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let call_id = fc
                        .get("id")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(ToString::to_string)
                        .unwrap_or_else(generate_tool_call_id);
                    let input = fc.get("args").cloned().unwrap_or_else(|| json!({}));
                    content.push(ContentBlock::ToolUse {
                        id: call_id,
                        name,
                        input,
                    });
                    saw_tool_use = true;
                } else if let Some(text) = part.get("text").and_then(Value::as_str) {
                    let is_thought = part
                        .get("thought")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let sig = part
                        .get("thoughtSignature")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    if is_thought {
                        if !text.is_empty() || !sig.is_empty() {
                            content.push(ContentBlock::Thinking {
                                thinking: text.to_string(),
                                signature: sig,
                            });
                        }
                    } else if !text.is_empty() {
                        content.push(ContentBlock::Text {
                            text: text.to_string(),
                        });
                    }
                }
            }
        }

        let finish_reason = candidate
            .and_then(|c| c.get("finishReason"))
            .and_then(Value::as_str);
        let stop_reason = Some(if saw_tool_use {
            StopReason::ToolUse
        } else {
            map_finish_reason(finish_reason)
        });
        let usage = resp.get("usageMetadata").map(extract_usage);

        Ok(Message {
            id,
            type_: "message".to_string(),
            role: Role::Assistant,
            origin: MessageOrigin::User,
            content,
            model,
            stop_reason,
            stop_sequence: None,
            usage,
            request_id,
        })
    }

    fn adapt_sse_event(
        &self,
        _event_type: &str,
        data: &str,
        state: &mut StreamState,
    ) -> Result<Option<MessageStreamEvent>> {
        let trimmed = data.trim();
        if trimmed.is_empty() || trimmed == "[DONE]" {
            return Ok(None);
        }

        let raw: Value = serde_json::from_str(trimmed).map_err(|e| {
            AnthropicError::StreamError(format!(
                "failed to parse Gemini SSE chunk: {e}: {}",
                trimmed.chars().take(300).collect::<String>()
            ))
        })?;
        let resp = unwrap_code_assist_response(&raw);

        if let Some(err_obj) = resp.get("error") {
            let status = err_obj.get("code").and_then(Value::as_u64).unwrap_or(500) as u16;
            let msg = err_obj
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("Gemini stream error")
                .to_string();
            return Err(AnthropicError::from_status(status, msg));
        }

        if let Some(rid) = resp
            .get("responseId")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            state.response_id = Some(rid.to_string());
        }
        if let Some(model) = resp
            .get("modelVersion")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            state.model = Some(model.to_string());
        }
        if let Some(usage_meta) = resp.get("usageMetadata") {
            state.usage = Some(extract_usage(usage_meta));
        }

        let mut emitted: Vec<MessageStreamEvent> = Vec::new();

        if !state.started {
            state.started = true;
            let id = state
                .response_id
                .clone()
                .unwrap_or_else(|| format!("msg_{}", uuid::Uuid::new_v4().simple()));
            emitted.push(MessageStreamEvent::MessageStart {
                message: Message {
                    id,
                    type_: "message".to_string(),
                    role: Role::Assistant,
                    origin: MessageOrigin::User,
                    content: Vec::new(),
                    model: state.model.clone(),
                    stop_reason: None,
                    stop_sequence: None,
                    usage: state.usage.clone(),
                    request_id: None,
                },
            });
        }

        let candidate = resp
            .get("candidates")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first());

        if let Some(parts) = candidate
            .and_then(|c| c.get("content"))
            .and_then(|c| c.get("parts"))
            .and_then(Value::as_array)
        {
            for part in parts {
                if let Some(fc) = part.get("functionCall").and_then(Value::as_object) {
                    close_open_blocks(state, &mut emitted);
                    let name = fc
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let call_id = fc
                        .get("id")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(ToString::to_string)
                        .unwrap_or_else(generate_tool_call_id);
                    let args = fc.get("args").cloned().unwrap_or_else(|| json!({}));
                    let args_json = serde_json::to_string(&args).unwrap_or_else(|_| "{}".into());

                    let block_index = state.next_block_index;
                    state.next_block_index += 1;
                    state.saw_tool_use = true;

                    emitted.push(MessageStreamEvent::ContentBlockStart {
                        content_block: ContentBlock::ToolUse {
                            id: call_id,
                            name,
                            input: json!({}),
                        },
                        index: block_index,
                    });
                    emitted.push(MessageStreamEvent::ContentBlockDelta {
                        delta: ContentBlockDelta::InputJsonDelta {
                            partial_json: args_json,
                        },
                        index: block_index,
                    });
                    emitted.push(MessageStreamEvent::ContentBlockStop { index: block_index });
                    continue;
                }

                let is_thought = part
                    .get("thought")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let text = part.get("text").and_then(Value::as_str).unwrap_or("");
                let signature = part
                    .get("thoughtSignature")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty());

                if is_thought {
                    if state.text_block_open {
                        emitted.push(MessageStreamEvent::ContentBlockStop {
                            index: state.text_block_index,
                        });
                        state.text_block_open = false;
                    }
                    if !state.thinking_block_open {
                        let idx = state.next_block_index;
                        state.next_block_index += 1;
                        state.thinking_block_open = true;
                        state.thinking_block_index = idx;
                        emitted.push(MessageStreamEvent::ContentBlockStart {
                            content_block: ContentBlock::Thinking {
                                thinking: String::new(),
                                signature: String::new(),
                            },
                            index: idx,
                        });
                    }
                    if !text.is_empty() {
                        emitted.push(MessageStreamEvent::ContentBlockDelta {
                            delta: ContentBlockDelta::ThinkingDelta {
                                thinking: text.to_string(),
                            },
                            index: state.thinking_block_index,
                        });
                    }
                    if let Some(sig) = signature {
                        emitted.push(MessageStreamEvent::ContentBlockDelta {
                            delta: ContentBlockDelta::SignatureDelta {
                                signature: sig.to_string(),
                            },
                            index: state.thinking_block_index,
                        });
                    }
                } else if !text.is_empty() {
                    if state.thinking_block_open {
                        emitted.push(MessageStreamEvent::ContentBlockStop {
                            index: state.thinking_block_index,
                        });
                        state.thinking_block_open = false;
                    }
                    if !state.text_block_open {
                        let idx = state.next_block_index;
                        state.next_block_index += 1;
                        state.text_block_open = true;
                        state.text_block_index = idx;
                        emitted.push(MessageStreamEvent::ContentBlockStart {
                            content_block: ContentBlock::Text {
                                text: String::new(),
                            },
                            index: idx,
                        });
                    }
                    emitted.push(MessageStreamEvent::ContentBlockDelta {
                        delta: ContentBlockDelta::TextDelta {
                            text: text.to_string(),
                        },
                        index: state.text_block_index,
                    });
                } else if let Some(sig) = signature
                    && state.thinking_block_open
                {
                    emitted.push(MessageStreamEvent::ContentBlockDelta {
                        delta: ContentBlockDelta::SignatureDelta {
                            signature: sig.to_string(),
                        },
                        index: state.thinking_block_index,
                    });
                }
            }
        }

        if let Some(reason) = candidate
            .and_then(|c| c.get("finishReason"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            state.stop_reason = Some(map_finish_reason(Some(reason)));
        }

        if emitted.is_empty() {
            return Ok(None);
        }

        // HttpStreamClient drains `state.pending_events` BEFORE returning `main`,
        // so push all leading events into `pending_events` and return the final one.
        let last = emitted.pop();
        for ev in emitted {
            state.pending_events.push_back(ev);
        }
        Ok(last)
    }

    fn finish_sse_stream(&self, state: &mut StreamState) -> Vec<MessageStreamEvent> {
        if !state.started || state.message_stopped {
            return Vec::new();
        }
        state.message_stopped = true;
        let mut events = Vec::new();
        close_open_blocks(state, &mut events);

        let stop_reason = if state.saw_tool_use {
            StopReason::ToolUse
        } else {
            state.stop_reason.clone().unwrap_or(StopReason::EndTurn)
        };
        let usage = state.usage.clone().unwrap_or_default();
        events.push(MessageStreamEvent::MessageDelta {
            delta: MessageDelta {
                stop_reason: Some(stop_reason),
                stop_sequence: None,
            },
            usage: MessageDeltaUsage {
                output_tokens: usage.output_tokens,
                input_tokens: Some(usage.input_tokens),
                cache_creation_input_tokens: usage.cache_creation_input_tokens,
                cache_read_input_tokens: usage.cache_read_input_tokens,
                server_tool_use: None,
            },
        });
        events.push(MessageStreamEvent::MessageStop);
        events
    }
}

fn close_open_blocks(state: &mut StreamState, out: &mut Vec<MessageStreamEvent>) {
    if state.thinking_block_open {
        out.push(MessageStreamEvent::ContentBlockStop {
            index: state.thinking_block_index,
        });
        state.thinking_block_open = false;
    }
    if state.text_block_open {
        out.push(MessageStreamEvent::ContentBlockStop {
            index: state.text_block_index,
        });
        state.text_block_open = false;
    }
}

fn unwrap_code_assist_response(raw: &Value) -> &Value {
    match raw.get("response") {
        Some(inner) if inner.is_object() => inner,
        _ => raw,
    }
}

fn generate_tool_call_id() -> String {
    let raw = uuid::Uuid::new_v4().simple().to_string();
    format!("call_{}", &raw[..16])
}

fn map_finish_reason(reason: Option<&str>) -> StopReason {
    match reason.unwrap_or("") {
        "MAX_TOKENS" => StopReason::MaxTokens,
        "STOP" | "FINISH_REASON_UNSPECIFIED" | "" => StopReason::EndTurn,
        _ => StopReason::EndTurn,
    }
}

fn extract_usage(meta: &Value) -> Usage {
    let prompt_tokens = meta
        .get("promptTokenCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cached_tokens = meta
        .get("cachedContentTokenCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let candidate_tokens = meta
        .get("candidatesTokenCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let thoughts_tokens = meta
        .get("thoughtsTokenCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);

    Usage {
        input_tokens: prompt_tokens.saturating_sub(cached_tokens),
        output_tokens: candidate_tokens.saturating_add(thoughts_tokens),
        cache_creation_input_tokens: None,
        cache_read_input_tokens: (cached_tokens > 0).then_some(cached_tokens),
        server_tool_use: None,
        service_tier: None,
    }
}

// ─── Request Translation ────────────────────────────────────────────────────

fn build_generate_content_request(params: &MessageCreateParams, streaming: bool) -> Value {
    let mut out = Map::new();

    if let Some(system) = params
        .system
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        out.insert(
            "systemInstruction".to_string(),
            json!({
                "parts": [{"text": system}]
            }),
        );
    }

    let contents = build_contents(&params.messages);
    out.insert("contents".to_string(), Value::Array(contents));

    if let Some(tools) = &params.tools
        && !tools.is_empty()
    {
        let decls: Vec<Value> = tools.iter().map(convert_tool_definition).collect();
        out.insert(
            "tools".to_string(),
            json!([{ "functionDeclarations": decls }]),
        );
    }

    if let Some(choice) = &params.tool_choice {
        out.insert("toolConfig".to_string(), convert_tool_choice(choice));
    }

    let gen_cfg = build_generation_config(params, streaming);
    if !gen_cfg.is_empty() {
        out.insert("generationConfig".to_string(), Value::Object(gen_cfg));
    }

    Value::Object(out)
}

fn build_contents(messages: &[crate::types::messages::MessageParam]) -> Vec<Value> {
    let mut tool_use_id_to_name: HashMap<String, String> = HashMap::new();
    let mut prev_call_ids: Vec<String> = Vec::new();
    let mut out: Vec<Value> = Vec::new();

    for msg in messages {
        let g_role = match msg.role {
            Role::User => "user",
            Role::Assistant => "model",
        };

        match &msg.content {
            MessageContent::Text(text) => {
                out.push(json!({
                    "role": g_role,
                    "parts": [{"text": text}]
                }));
                if g_role == "model" {
                    prev_call_ids.clear();
                }
            }
            MessageContent::Blocks(blocks) => {
                let single_block = blocks.len() == 1;
                let mut parts: Vec<Value> = Vec::new();
                let mut trailing_user_parts: Vec<Value> = Vec::new();
                let mut call_ids: Vec<String> = Vec::new();
                let mut pending_signature: Option<String> = None;
                let mut function_responses: Vec<(String, Value)> = Vec::new();

                for block in blocks {
                    match block {
                        ContentBlockParam::Thinking { signature, .. } => {
                            // 历史思考文本不回传给 Gemini；若带有效签名则传递给紧随其后的 part。
                            let sig = signature.trim();
                            if !sig.is_empty() {
                                pending_signature = Some(sig.to_string());
                            }
                        }
                        ContentBlockParam::Text { text } => {
                            if !single_block && text.trim().is_empty() {
                                continue;
                            }
                            let mut part = Map::new();
                            part.insert("text".to_string(), Value::String(text.clone()));
                            if let Some(sig) = pending_signature.take() {
                                part.insert("thoughtSignature".to_string(), Value::String(sig));
                            }
                            if g_role == "user" && !function_responses.is_empty() {
                                trailing_user_parts.push(Value::Object(part));
                            } else {
                                parts.push(Value::Object(part));
                            }
                        }
                        ContentBlockParam::Image { source } => {
                            if let ImageSource::Base64 { media_type, data } = source {
                                let part = json!({
                                    "inlineData": {
                                        "mimeType": media_type,
                                        "data": data,
                                    }
                                });
                                if g_role == "user" && !function_responses.is_empty() {
                                    trailing_user_parts.push(part);
                                } else {
                                    parts.push(part);
                                }
                            }
                        }
                        ContentBlockParam::ToolUse { id, name, input } => {
                            tool_use_id_to_name.insert(id.clone(), name.clone());
                            call_ids.push(id.clone());
                            let args = if input.is_object() {
                                input.clone()
                            } else {
                                json!({})
                            };
                            let sig = pending_signature
                                .take()
                                .unwrap_or_else(|| DUMMY_THOUGHT_SIGNATURE.to_string());
                            parts.push(json!({
                                "functionCall": {
                                    "name": name,
                                    "args": args,
                                },
                                "thoughtSignature": sig,
                            }));
                        }
                        ContentBlockParam::ToolResult {
                            tool_use_id,
                            content,
                            is_error,
                        } => {
                            let name = tool_use_id_to_name
                                .get(tool_use_id)
                                .cloned()
                                .unwrap_or_else(|| "unknown_tool".to_string());
                            let text = content.clone().unwrap_or_default();
                            let response_payload = if is_error.unwrap_or(false) {
                                json!({ "error": text })
                            } else {
                                json!({ "content": text })
                            };
                            function_responses.push((
                                tool_use_id.clone(),
                                json!({
                                    "functionResponse": {
                                        "name": name,
                                        "response": response_payload,
                                    }
                                }),
                            ));
                        }
                    }
                }

                if !function_responses.is_empty() {
                    // 按上一条 assistant 消息中 tool_use 的调用顺序排列 functionResponse。
                    if !prev_call_ids.is_empty() {
                        let order: HashMap<&str, usize> = prev_call_ids
                            .iter()
                            .enumerate()
                            .map(|(i, id)| (id.as_str(), i))
                            .collect();
                        function_responses.sort_by_key(|(id, _)| {
                            order.get(id.as_str()).copied().unwrap_or(usize::MAX)
                        });
                    }
                    let mut fr_parts: Vec<Value> =
                        function_responses.into_iter().map(|(_, v)| v).collect();
                    if parts.is_empty() {
                        parts = fr_parts;
                    } else {
                        // 先发普通 user 内容，再发 functionResponse，或合并。
                        fr_parts.extend(parts);
                        parts = fr_parts;
                    }
                }

                if !parts.is_empty() {
                    out.push(json!({
                        "role": g_role,
                        "parts": parts,
                    }));
                }
                if !trailing_user_parts.is_empty() {
                    out.push(json!({
                        "role": "user",
                        "parts": trailing_user_parts,
                    }));
                }
                if g_role == "model" {
                    prev_call_ids = call_ids;
                }
            }
        }
    }

    out
}

fn convert_tool_definition(tool: &ToolDefinition) -> Value {
    let raw_schema = serde_json::to_value(&tool.input_schema).unwrap_or_else(|_| {
        json!({
            "type": "object",
            "properties": {}
        })
    });
    let cleaned = clean_tool_schema(&raw_schema);
    json!({
        "name": tool.name,
        "description": tool.description,
        "parameters": cleaned,
    })
}

fn convert_tool_choice(choice: &ToolChoice) -> Value {
    match choice {
        ToolChoice::Auto => json!({ "functionCallingConfig": { "mode": "AUTO" } }),
        ToolChoice::Any => json!({ "functionCallingConfig": { "mode": "ANY" } }),
        ToolChoice::Tool { name } => json!({
            "functionCallingConfig": {
                "mode": "ANY",
                "allowedFunctionNames": [name],
            }
        }),
    }
}

/// 清理工具 JSON Schema，仅保留 Gemini / Vertex v1 Schema 支持的关键字（移植自 sub2api）。
pub fn clean_tool_schema(schema: &Value) -> Value {
    clean_schema_node(schema)
}

const VERTEX_SCHEMA_FIELDS: &[&str] = &[
    "type",
    "format",
    "title",
    "description",
    "nullable",
    "default",
    "items",
    "minItems",
    "maxItems",
    "enum",
    "properties",
    "propertyOrdering",
    "required",
    "minProperties",
    "maxProperties",
    "minimum",
    "maximum",
    "minLength",
    "maxLength",
    "pattern",
    "example",
    "anyOf",
    "additionalProperties",
];

fn is_valid_vertex_format(schema_type: &str, format: &str) -> bool {
    match schema_type.to_ascii_uppercase().as_str() {
        "STRING" => matches!(
            format,
            "email" | "byte" | "date" | "date-time" | "password" | "enum"
        ),
        "NUMBER" => matches!(format, "float" | "double"),
        "INTEGER" => matches!(format, "int32" | "int64"),
        _ => false,
    }
}

fn clean_schema_node(node: &Value) -> Value {
    let Some(obj) = node.as_object() else {
        // Vertex expects a Schema message in properties, items and anyOf.
        // An empty schema represents true and is a permissive fallback for
        // false, which Vertex Schema cannot represent.
        return Value::Object(Map::new());
    };

    let mut out = Map::new();
    let mut resolved_type: Option<String> = None;

    // Handle type: ["string", "null"] union form.
    if let Some(ty_val) = obj.get("type") {
        match ty_val {
            Value::String(s) => {
                resolved_type = Some(s.clone());
                out.insert("type".to_string(), Value::String(s.clone()));
            }
            Value::Array(arr) => {
                let mut nullable = false;
                for item in arr {
                    if let Some(s) = item.as_str() {
                        if s == "null" {
                            nullable = true;
                        } else if resolved_type.is_none() {
                            resolved_type = Some(s.to_string());
                        }
                    }
                }
                if let Some(t) = &resolved_type {
                    out.insert("type".to_string(), Value::String(t.clone()));
                }
                if nullable {
                    out.insert("nullable".to_string(), Value::Bool(true));
                }
            }
            _ => {}
        }
    }

    for (key, value) in obj {
        if key == "type" || !VERTEX_SCHEMA_FIELDS.contains(&key.as_str()) {
            continue;
        }
        match key.as_str() {
            "properties" => {
                if let Some(props) = value.as_object() {
                    let mut cleaned_props = Map::new();
                    for (pk, pv) in props {
                        cleaned_props.insert(pk.clone(), clean_schema_node(pv));
                    }
                    out.insert("properties".to_string(), Value::Object(cleaned_props));
                }
            }
            "items" => {
                out.insert("items".to_string(), clean_schema_node(value));
            }
            "anyOf" => {
                if let Some(arr) = value.as_array() {
                    out.insert(
                        "anyOf".to_string(),
                        Value::Array(arr.iter().map(clean_schema_node).collect()),
                    );
                }
            }
            "additionalProperties" => match value {
                Value::Bool(_) => {
                    out.insert("additionalProperties".to_string(), value.clone());
                }
                Value::Object(_) => {
                    out.insert("additionalProperties".to_string(), clean_schema_node(value));
                }
                _ => {}
            },
            "format" => {
                if let (Some(ty), Some(fmt)) = (resolved_type.as_deref(), value.as_str())
                    && is_valid_vertex_format(ty, fmt)
                {
                    out.insert("format".to_string(), Value::String(fmt.to_string()));
                }
            }
            _ => {
                out.insert(key.clone(), value.clone());
            }
        }
    }

    // Filter `required` to properties that actually exist.
    if let (Some(Value::Array(req)), Some(Value::Object(props))) =
        (out.get("required").cloned(), out.get("properties"))
    {
        let filtered: Vec<Value> = req
            .into_iter()
            .filter(|v| v.as_str().is_some_and(|k| props.contains_key(k)))
            .collect();
        if filtered.is_empty() {
            out.remove("required");
        } else {
            out.insert("required".to_string(), Value::Array(filtered));
        }
    }

    Value::Object(out)
}

// ─── Generation & Thinking Config (ported from sub2api gemini_compat_thinking.go) ──

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GeminiThinkingParam {
    None,
    Budget,
    Level,
}

fn gemini_thinking_param_for_model(model: &str) -> GeminiThinkingParam {
    let lower = model.trim().to_ascii_lowercase();
    let name = lower.strip_prefix("models/").unwrap_or(&lower);
    let Some(rest) = name.strip_prefix("gemini-") else {
        return GeminiThinkingParam::None;
    };
    for kind in ["image", "tts", "embedding", "live", "audio"] {
        if rest.contains(kind) {
            return GeminiThinkingParam::None;
        }
    }
    let version = rest.split('-').next().unwrap_or("");
    let mut parts = version.split('.');
    let Ok(major) = parts.next().unwrap_or("").parse::<u32>() else {
        return GeminiThinkingParam::None;
    };
    let minor = match parts.next() {
        Some(m) if !m.is_empty() => match m.parse::<u32>() {
            Ok(v) => v,
            Err(_) => return GeminiThinkingParam::None,
        },
        _ => 0,
    };
    if major >= 3 {
        GeminiThinkingParam::Level
    } else if major == 2 && minor >= 5 {
        GeminiThinkingParam::Budget
    } else {
        GeminiThinkingParam::None
    }
}

fn model_carries_thinking_tier_suffix(model: &str) -> bool {
    let lower = model.trim().to_ascii_lowercase();
    [
        "-minimal", "-low", "-medium", "-high", "-xhigh", "-max", "-tiered",
    ]
    .iter()
    .any(|s| lower.ends_with(s))
}

fn is_gemini_4_model(model: &str) -> bool {
    let lower = model.trim().to_ascii_lowercase();
    let name = lower.strip_prefix("models/").unwrap_or(&lower);
    name.starts_with("gemini-4-")
}

fn build_generation_config(params: &MessageCreateParams, streaming: bool) -> Map<String, Value> {
    let mut cfg = Map::new();
    if params.max_tokens > 0 {
        cfg.insert("maxOutputTokens".to_string(), json!(params.max_tokens));
    }
    // Gemini 4 models (Neon / Hydrogen / Carbon / Argon) ignore or reject
    // custom sampling parameters (`temperature`, `topP`, `topK`).
    if !is_gemini_4_model(&params.model) {
        if let Some(t) = params.temperature {
            cfg.insert("temperature".to_string(), json!(t));
        }
        if let Some(p) = params.top_p {
            cfg.insert("topP".to_string(), json!(p));
        }
        if let Some(k) = params.top_k {
            cfg.insert("topK".to_string(), json!(k));
        }
    }
    if let Some(stops) = &params.stop_sequences
        && !stops.is_empty()
    {
        cfg.insert("stopSequences".to_string(), json!(stops));
    }

    if let Some(thinking_cfg) = build_thinking_config(params, streaming) {
        cfg.insert("thinkingConfig".to_string(), Value::Object(thinking_cfg));
    }

    cfg
}

fn build_thinking_config(
    params: &MessageCreateParams,
    streaming: bool,
) -> Option<Map<String, Value>> {
    let param_kind = gemini_thinking_param_for_model(&params.model);
    if param_kind == GeminiThinkingParam::None {
        return None;
    }

    let mut disabled = false;
    let mut tier: Option<&'static str> = None;
    let mut budget_tokens: Option<u32> = None;
    let mut thinking_requested = false;

    if let Some(thinking) = &params.thinking {
        match thinking.kind {
            ThinkingKind::Disabled => {
                disabled = true;
                tier = Some("minimal");
            }
            ThinkingKind::Enabled => {
                thinking_requested = true;
                budget_tokens = thinking.budget_tokens;
            }
        }
    }

    if !disabled && let Some(reasoning) = &params.reasoning {
        match reasoning {
            ReasoningConfig::Budget { budget_tokens: b } => {
                thinking_requested = true;
                if budget_tokens.is_none() {
                    budget_tokens = Some(*b);
                }
            }
            ReasoningConfig::Effort(effort) => {
                let mapped = match effort {
                    ReasoningEffort::None | ReasoningEffort::Minimal => "minimal",
                    ReasoningEffort::Low => "low",
                    ReasoningEffort::Medium => "medium",
                    ReasoningEffort::High => "high",
                    ReasoningEffort::Xhigh | ReasoningEffort::Max | ReasoningEffort::Ultra => {
                        if is_gemini_4_model(&params.model) {
                            "xhigh"
                        } else {
                            "high"
                        }
                    }
                };
                tier = Some(mapped);
                if !matches!(effort, ReasoningEffort::None | ReasoningEffort::Minimal) {
                    thinking_requested = true;
                }
            }
        }
    }

    let mut out = Map::new();
    let mut thinking_off = disabled;

    if !model_carries_thinking_tier_suffix(&params.model) {
        match param_kind {
            GeminiThinkingParam::Level => {
                let mut level = tier;
                if level.is_none()
                    && let Some(b) = budget_tokens.filter(|&b| b > 0)
                {
                    level = Some(if b <= 1024 {
                        "low"
                    } else if b <= 8192 {
                        "medium"
                    } else {
                        "high"
                    });
                }
                if let Some(mut lvl) = level {
                    let lower = params.model.trim().to_ascii_lowercase();
                    let name = lower.strip_prefix("models/").unwrap_or(&lower);
                    let is_flash = name.contains("flash");
                    if lvl == "minimal" && !is_flash {
                        lvl = "low";
                    }
                    if lvl == "medium"
                        && !is_flash
                        && !name.starts_with("gemini-3.1-pro")
                        && !name.starts_with("gemini-4-")
                    {
                        lvl = "high";
                    }
                    out.insert("thinkingLevel".to_string(), Value::String(lvl.to_string()));
                }
            }
            GeminiThinkingParam::Budget => {
                let lower = params.model.to_ascii_lowercase();
                let is_pro = lower.contains("pro");
                let (max_budget, min_positive) = if is_pro {
                    (
                        GEMINI_25_PRO_MAX_THINKING_BUDGET,
                        GEMINI_25_PRO_MIN_THINKING_BUDGET,
                    )
                } else if lower.contains("flash-lite") {
                    (
                        GEMINI_25_FLASH_MAX_THINKING_BUDGET,
                        GEMINI_25_FLASH_LITE_MIN_THINKING_BUDGET,
                    )
                } else {
                    (GEMINI_25_FLASH_MAX_THINKING_BUDGET, 1)
                };

                let computed = match tier {
                    Some("minimal") => {
                        if is_pro {
                            Some(GEMINI_25_PRO_MIN_THINKING_BUDGET)
                        } else {
                            Some(0)
                        }
                    }
                    Some("low") => Some(1024u32.clamp(min_positive, max_budget)),
                    Some("medium") => Some(8192u32.clamp(min_positive, max_budget)),
                    Some("high") => Some(max_budget),
                    _ => budget_tokens
                        .filter(|&b| b > 0)
                        .map(|b| b.clamp(min_positive, max_budget)),
                };

                if let Some(budget) = computed {
                    out.insert("thinkingBudget".to_string(), json!(budget));
                    thinking_off = budget == 0;
                }
            }
            GeminiThinkingParam::None => {}
        }
    }

    if streaming && thinking_requested && !thinking_off {
        out.insert("includeThoughts".to_string(), Value::Bool(true));
    }

    (!out.is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::messages::MessageCreateBuilder;
    use crate::types::tools::ToolInputSchema;

    #[test]
    fn code_assist_wire_wraps_envelope_and_sets_user_agent() {
        let wire = GeminiWire::code_assist("my-gcp-project");
        let params = MessageCreateBuilder::new("gemini-2.5-pro", 4096)
            .system("You are helpful.")
            .user("Hello")
            .reasoning_effort(ReasoningEffort::High)
            .build();
        let req = wire.encode_request(&params, true).unwrap();
        assert_eq!(
            req.endpoint_path,
            "/v1internal:streamGenerateContent?alt=sse"
        );
        assert!(
            req.headers
                .iter()
                .any(|(k, v)| (*k, *v) == ("User-Agent", GEMINI_CLI_USER_AGENT))
        );

        let body: Value = serde_json::from_slice(&req.body).unwrap();
        assert_eq!(body["model"], "gemini-2.5-pro");
        assert_eq!(body["project"], "my-gcp-project");
        assert_eq!(
            body["request"]["systemInstruction"]["parts"][0]["text"],
            "You are helpful."
        );
        assert_eq!(body["request"]["contents"][0]["role"], "user");
        assert_eq!(body["request"]["contents"][0]["parts"][0]["text"], "Hello");
        assert_eq!(
            body["request"]["generationConfig"]["thinkingConfig"]["thinkingBudget"],
            32768
        );
        assert_eq!(
            body["request"]["generationConfig"]["thinkingConfig"]["includeThoughts"],
            true
        );
    }

    #[test]
    fn ai_studio_wire_uses_v1beta_and_thinking_level_for_gemini_3() {
        let wire = GeminiWire::ai_studio();
        let params = MessageCreateBuilder::new("gemini-3.5-flash", 2048)
            .user("Think fast")
            .reasoning_effort(ReasoningEffort::Medium)
            .build();
        let req = wire.encode_request(&params, false).unwrap();
        assert_eq!(
            req.endpoint_path,
            "/v1beta/models/gemini-3.5-flash:generateContent"
        );
        assert!(req.headers.is_empty());

        let body: Value = serde_json::from_slice(&req.body).unwrap();
        assert!(body.get("project").is_none());
        assert_eq!(
            body["generationConfig"]["thinkingConfig"]["thinkingLevel"],
            "medium"
        );
    }

    #[test]
    fn gemini_4_hydrogen_and_neon_strip_sampling_and_preserve_four_thinking_levels() {
        let wire = GeminiWire::ai_studio();
        let neon = MessageCreateBuilder::new("gemini-4-neon", 8192)
            .user("Solve")
            .temperature(0.7)
            .top_p(0.9)
            .top_k(40)
            .reasoning_effort(ReasoningEffort::Xhigh)
            .build();
        let req = wire.encode_request(&neon, true).unwrap();
        let body: Value = serde_json::from_slice(&req.body).unwrap();
        assert!(body["generationConfig"].get("temperature").is_none());
        assert!(body["generationConfig"].get("topP").is_none());
        assert!(body["generationConfig"].get("topK").is_none());
        assert_eq!(
            body["generationConfig"]["thinkingConfig"]["thinkingLevel"],
            "xhigh"
        );

        let hydrogen = MessageCreateBuilder::new("gemini-4-hydrogen", 4096)
            .user("Fast task")
            .reasoning_effort(ReasoningEffort::Medium)
            .build();
        let req = wire.encode_request(&hydrogen, false).unwrap();
        let body: Value = serde_json::from_slice(&req.body).unwrap();
        assert_eq!(
            body["generationConfig"]["thinkingConfig"]["thinkingLevel"],
            "medium"
        );
    }

    #[test]
    fn tool_schema_cleaning_strips_unsupported_keywords_and_maps_nullable() {
        let wire = GeminiWire::ai_studio();
        let schema = ToolInputSchema::from_root_schema(json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": ["string", "null"],
                    "format": "uri",
                    "propertyNames": {"minLength": 1},
                    "description": "search query"
                }
            },
            "required": ["query", "ghost_field"]
        }));
        let params = MessageCreateBuilder::new("gemini-2.5-flash", 1024)
            .user("search")
            .tools(vec![ToolDefinition {
                name: "search".into(),
                description: "Run search".into(),
                input_schema: schema,
            }])
            .build();
        let req = wire.encode_request(&params, false).unwrap();
        let body: Value = serde_json::from_slice(&req.body).unwrap();
        let decl = &body["tools"][0]["functionDeclarations"][0];
        assert_eq!(decl["name"], "search");
        let query_prop = &decl["parameters"]["properties"]["query"];
        assert_eq!(query_prop["type"], "string");
        assert_eq!(query_prop["nullable"], true);
        assert!(query_prop.get("propertyNames").is_none());
        assert!(query_prop.get("format").is_none());
        assert_eq!(decl["parameters"]["required"], json!(["query"]));
    }

    #[test]
    fn code_assist_encodes_nested_boolean_tool_schemas_as_objects() {
        let schema = ToolInputSchema::from_root_schema(json!({
            "type": "object",
            "properties": {
                "input": {
                    "type": "object",
                    "properties": {
                        "rows": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {"value": true},
                                "additionalProperties": false
                            }
                        }
                    }
                },
                "variant": {
                    "anyOf": [
                        {"type": "string"},
                        {
                            "type": "object",
                            "properties": {
                                "value": true,
                                "values": {"type": "array", "items": true}
                            },
                            "additionalProperties": true
                        }
                    ]
                }
            }
        }));
        let params = MessageCreateBuilder::new("gemini-2.5-flash", 1024)
            .user("Run tool")
            .tools(vec![ToolDefinition {
                name: "run".into(),
                description: "Run tool".into(),
                input_schema: schema,
            }])
            .build();
        let req = GeminiWire::code_assist("project")
            .encode_request(&params, true)
            .unwrap();
        let body: Value = serde_json::from_slice(&req.body).unwrap();
        let declaration = &body["request"]["tools"][0]["functionDeclarations"][0];
        let props = &declaration["parameters"]["properties"];
        let row = &props["input"]["properties"]["rows"]["items"];
        assert_eq!(row["properties"]["value"], json!({}));
        assert_eq!(row["additionalProperties"], false);
        let variants = &props["variant"]["anyOf"];
        assert_eq!(variants[0], json!({"type": "string"}));
        assert_eq!(variants[1]["properties"]["value"], json!({}));
        assert_eq!(variants[1]["properties"]["values"]["items"], json!({}));
        assert_eq!(variants[1]["additionalProperties"], true);
    }

    #[test]
    fn tool_use_and_tool_result_encode_with_thought_signature() {
        let wire = GeminiWire::ai_studio();
        let params = MessageCreateBuilder::new("gemini-2.5-pro", 1024)
            .user("What is 2+2?")
            .message(
                Role::Assistant,
                MessageContent::Blocks(vec![ContentBlockParam::ToolUse {
                    id: "call_1".into(),
                    name: "calc".into(),
                    input: json!({"expr": "2+2"}),
                }]),
            )
            .message(
                Role::User,
                MessageContent::Blocks(vec![ContentBlockParam::ToolResult {
                    tool_use_id: "call_1".into(),
                    content: Some("4".into()),
                    is_error: None,
                }]),
            )
            .build();
        let req = wire.encode_request(&params, false).unwrap();
        let body: Value = serde_json::from_slice(&req.body).unwrap();
        let model_part = &body["contents"][1]["parts"][0];
        assert_eq!(model_part["functionCall"]["name"], "calc");
        assert_eq!(model_part["thoughtSignature"], DUMMY_THOUGHT_SIGNATURE);
        let fr_part = &body["contents"][2]["parts"][0];
        assert_eq!(fr_part["functionResponse"]["name"], "calc");
        assert_eq!(fr_part["functionResponse"]["response"]["content"], "4");
    }

    #[test]
    fn decode_code_assist_wrapped_response_extracts_thinking_text_tool_and_usage() {
        let wire = GeminiWire::code_assist("proj-1");
        let body = r#"{
            "response": {
                "responseId": "resp_1",
                "modelVersion": "gemini-2.5-pro",
                "candidates": [{
                    "content": {
                        "role": "model",
                        "parts": [
                            {"text": "let me think", "thought": true, "thoughtSignature": "sig-abc"},
                            {"text": "calling tool"},
                            {"functionCall": {"name": "lookup", "args": {"id": 7}}}
                        ]
                    },
                    "finishReason": "STOP"
                }],
                "usageMetadata": {
                    "promptTokenCount": 100,
                    "cachedContentTokenCount": 30,
                    "candidatesTokenCount": 20,
                    "thoughtsTokenCount": 15
                }
            }
        }"#;
        let msg = wire.decode_response(200, body, None).unwrap();
        assert_eq!(msg.id, "resp_1");
        assert_eq!(msg.stop_reason, Some(StopReason::ToolUse));
        assert_eq!(msg.content.len(), 3);
        assert!(matches!(
            &msg.content[0],
            ContentBlock::Thinking { thinking, signature } if thinking == "let me think" && signature == "sig-abc"
        ));
        assert!(matches!(&msg.content[1], ContentBlock::Text { text } if text == "calling tool"));
        assert!(matches!(&msg.content[2], ContentBlock::ToolUse { name, .. } if name == "lookup"));
        let usage = msg.usage.unwrap();
        assert_eq!(usage.input_tokens, 70);
        assert_eq!(usage.cache_read_input_tokens, Some(30));
        assert_eq!(usage.output_tokens, 35);
    }

    #[test]
    fn sse_streaming_emits_start_blocks_deltas_and_eof_stop() {
        let wire = GeminiWire::code_assist("proj-1");
        let mut state = StreamState::default();
        let mut all = Vec::new();

        let chunks = [
            r#"{"response":{"responseId":"r1","modelVersion":"gemini-2.5-pro","candidates":[{"content":{"parts":[{"text":"hmm","thought":true,"thoughtSignature":"sig1"}]}}]}}"#,
            r#"{"response":{"candidates":[{"content":{"parts":[{"text":"Hello "}]}}]}}"#,
            r#"{"response":{"candidates":[{"content":{"parts":[{"text":"world"}]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":12,"candidatesTokenCount":5,"thoughtsTokenCount":3}}}"#,
        ];

        for chunk in chunks {
            let main = wire.adapt_sse_event("", chunk, &mut state).unwrap();
            all.extend(state.pending_events.drain(..));
            if let Some(ev) = main {
                all.push(ev);
            }
        }
        all.extend(wire.finish_sse_stream(&mut state));

        assert!(matches!(all[0], MessageStreamEvent::MessageStart { .. }));
        assert!(all.iter().any(|e| matches!(
            e,
            MessageStreamEvent::ContentBlockDelta {
                delta: ContentBlockDelta::ThinkingDelta { thinking },
                ..
            } if thinking == "hmm"
        )));
        assert!(all.iter().any(|e| matches!(
            e,
            MessageStreamEvent::ContentBlockDelta {
                delta: ContentBlockDelta::TextDelta { text },
                ..
            } if text == "world"
        )));
        assert!(matches!(
            all[all.len() - 2],
            MessageStreamEvent::MessageDelta {
                delta: MessageDelta {
                    stop_reason: Some(StopReason::EndTurn),
                    ..
                },
                usage: MessageDeltaUsage {
                    output_tokens: 8,
                    input_tokens: Some(12),
                    ..
                }
            }
        ));
        assert!(matches!(all.last(), Some(MessageStreamEvent::MessageStop)));
    }

    #[test]
    fn antigravity_wire_sets_antigravity_user_agent_and_envelope() {
        let wire = GeminiWire::antigravity("aicode-consumers");
        assert!(wire.is_antigravity());
        assert!(wire.is_code_assist());
        let params = MessageCreateBuilder::new("gemini-4-neon-high", 4096)
            .user("Hello")
            .build();
        let req = wire.encode_request(&params, false).unwrap();
        assert_eq!(req.endpoint_path, "/v1internal:generateContent");
        assert!(
            req.headers
                .iter()
                .any(|(k, v)| (*k, *v) == ("User-Agent", antigravity_user_agent()))
        );
        assert!(
            antigravity_user_agent().starts_with("antigravity/cli/1.5.27 (aidev_client; os_type=")
        );
        assert!(antigravity_user_agent().ends_with("; auth_method=consumer)"));

        let body: Value = serde_json::from_slice(&req.body).unwrap();
        assert_eq!(body["project"], "aicode-consumers");
        assert_eq!(body["model"], "gemini-4-neon-high");
        assert_eq!(body["userAgent"], "antigravity");
        assert_eq!(body["requestType"], "agent");
        let request_id = body["requestId"].as_str().unwrap();
        let parts: Vec<&str> = request_id.split('/').collect();
        assert_eq!(parts.len(), 5);
        assert_eq!(parts[0], "agent");
        assert!(uuid::Uuid::parse_str(parts[1]).is_ok());
        assert!(parts[2].parse::<i64>().is_ok());
        assert!(uuid::Uuid::parse_str(parts[3]).is_ok());
        assert_eq!(parts[4], "1");
        assert_eq!(body["request"]["contents"][0]["parts"][0]["text"], "Hello");
        // 推理档位由模型 ID 后缀携带，不再发送 thinkingConfig。
        assert!(
            body["request"]["generationConfig"]
                .get("thinkingConfig")
                .is_none()
        );
    }

    #[test]
    fn gemini_cli_wire_keeps_gemini_cli_user_agent_and_bare_envelope() {
        let wire = GeminiWire::code_assist("my-gcp-project");
        assert!(!wire.is_antigravity());
        let params = MessageCreateBuilder::new("gemini-2.5-pro", 4096)
            .user("Hello")
            .build();
        let req = wire.encode_request(&params, true).unwrap();
        assert!(
            req.headers
                .iter()
                .any(|(k, v)| (*k, *v) == ("User-Agent", GEMINI_CLI_USER_AGENT))
        );
        let body: Value = serde_json::from_slice(&req.body).unwrap();
        assert!(body.get("requestId").is_none());
        assert!(body.get("userAgent").is_none());
        assert!(body.get("requestType").is_none());
    }
}
