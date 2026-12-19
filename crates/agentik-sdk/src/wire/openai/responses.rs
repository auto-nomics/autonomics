//! OpenAI Responses API wire protocol (`POST /v1/responses`).
//!
//! The Responses API is OpenAI's newer interface (replacing Chat Completions
//! as the recommended path for reasoning models). Its request shape differs
//! from Chat Completions in three main ways:
//!
//! - `instructions` (string) replaces the `system` role message.
//! - `input` is a flat list of typed items (`message`, `function_call`,
//!   `function_call_output`, `reasoning`) rather than role-tagged messages.
//! - `tools` are flat (`{type:"function", name, parameters}`) rather than
//!   nested under `function`.
//! - `reasoning: { effort: … }` replaces the top-level `reasoning_effort`.
//!
//! This adapter translates the canonical Anthropic-shaped IR into and out of
//! that shape.

use crate::types::errors::{AnthropicError, Result};
use crate::types::messages::{Message, MessageCreateParams, MessageOrigin, Role};
use crate::types::shared::RequestId;
use crate::types::streaming::{
    ContentBlockDelta, MessageDelta, MessageDeltaUsage, MessageStreamEvent,
};
use crate::types::{ContentBlock, StopReason};
use crate::wire::openai::{
    OPENAI_FEATURES, function_descriptor, parse_json, reasoning_effort_value, translate_message,
    translate_tool_choice, usage_from_openai_input,
};
use crate::wire::{ProtocolFeatures, StreamState, WireProtocol, WireRequest};
use serde_json::{Value, json};

/// Endpoint path for the Responses API.
pub const ENDPOINT_PATH: &str = "/v1/responses";

/// Wire-protocol impl for the OpenAI Responses API.
#[derive(Debug, Clone, Copy, Default)]
pub struct OpenAiResponsesWire;

impl OpenAiResponsesWire {
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

impl WireProtocol for OpenAiResponsesWire {
    fn id(&self) -> &'static str {
        "openai_responses"
    }

    fn features(&self) -> ProtocolFeatures {
        OPENAI_FEATURES
    }

    fn encode_request(&self, params: &MessageCreateParams, streaming: bool) -> Result<WireRequest> {
        // Build the `input` array. Responses uses typed items, not
        // role-tagged messages, but role+content message items still appear
        // as `{"type":"message","role":…,"content":[…]}`.
        let mut input: Vec<Value> = Vec::new();
        for param in &params.messages {
            for msg in translate_message(param) {
                // `translate_message` returns Chat-shaped messages. Responses
                // expects message items to carry `type:"message"` and content
                // parts typed with `input_text`/`input_image` rather than
                // `text`/`image_url`. Tool messages (`role:"tool"`) map to
                // `function_call_output` items.
                let role = msg.get("role").and_then(|r| r.as_str()).unwrap_or("user");
                if role == "tool" {
                    // Convert to a function_call_output item.
                    let call_id = msg
                        .get("tool_call_id")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let output = msg
                        .get("content")
                        .and_then(|c| c.as_str())
                        .unwrap_or("")
                        .to_string();
                    input.push(json!({
                        "type": "function_call_output",
                        "call_id": call_id,
                        "output": output,
                    }));
                    continue;
                }

                if let Some(tcs) = msg.get("tool_calls").and_then(|t| t.as_array()) {
                    // Assistant message with tool calls → emit each as a
                    // `function_call` item.
                    for tc in tcs {
                        input.push(json!({
                            "type": "function_call",
                            "call_id": tc["id"],
                            "name": tc["function"]["name"],
                            "arguments": tc["function"]["arguments"],
                        }));
                    }
                    // If there's also text content, emit it as a message item.
                    if let Some(content) = msg.get("content")
                        && !content.is_null()
                    {
                        input.push(responses_message_item(role, content));
                    }
                    continue;
                }

                // Plain message item.
                let content = msg.get("content").cloned().unwrap_or(Value::Null);
                input.push(responses_message_item(role, &content));
            }
        }

        let mut body = json!({
            "model": params.model,
            "input": input,
            // Don't persist server-side state; the SDK manages conversation
            // history client-side.
            "store": false,
        });

        // `instructions` replaces the Chat Completions `system` message.
        if let Some(system) = &params.system
            && !system.is_empty()
        {
            body["instructions"] = json!(system);
        }

        if params.max_tokens > 0 {
            body["max_output_tokens"] = json!(params.max_tokens);
        }
        if let Some(t) = params.temperature {
            body["temperature"] = json!(t);
        }
        if let Some(t) = params.top_p {
            body["top_p"] = json!(t);
        }
        if streaming {
            body["stream"] = json!(true);
        }

        // Tools: flat function descriptors.
        if let Some(tools) = &params.tools
            && !tools.is_empty()
        {
            let openai_tools: Vec<Value> = tools
                .iter()
                .map(|t| {
                    let f = function_descriptor(t);
                    // Flatten: Responses wants `name`/`parameters` at the
                    // top level alongside `type:"function"`.
                    let mut obj = serde_json::Map::new();
                    obj.insert("type".to_string(), json!("function"));
                    if let Some(obj_inner) = f.as_object() {
                        for (k, v) in obj_inner {
                            obj.insert(k.clone(), v.clone());
                        }
                    }
                    Value::Object(obj)
                })
                .collect();
            body["tools"] = Value::Array(openai_tools);
        }

        if let Some(choice) = &params.tool_choice {
            body["tool_choice"] = translate_tool_choice(choice, /*chat_form*/ false);
        }

        // Reasoning: nested `{effort:…}` on Responses.
        if let Some(effort) = reasoning_effort_value(params) {
            body["reasoning"] = json!({"effort": effort});
        }

        let body_bytes = serde_json::to_vec(&body).map_err(|e| AnthropicError::Connection {
            message: format!("failed to serialise OpenAI Responses request body: {e}"),
        })?;

        Ok(WireRequest {
            endpoint_path: ENDPOINT_PATH.to_string(),
            body: body_bytes,
            headers: Vec::new(),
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
        let value = parse_json(body)?;
        let id = value
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let model = value
            .get("model")
            .and_then(|v| v.as_str())
            .map(str::to_string);

        let mut content: Vec<ContentBlock> = Vec::new();
        let mut stop_reason: Option<StopReason> = None;

        // Iterate the `output` array. Each item is typed:
        // `message` (with `content:[{type:"output_text",text}]`),
        // `function_call` ({call_id,name,arguments}),
        // `reasoning` ({summary:[{type:"summary_text",text}]}).
        if let Some(output) = value.get("output").and_then(|o| o.as_array()) {
            for item in output {
                match item.get("type").and_then(|t| t.as_str()) {
                    Some("message") => {
                        if let Some(parts) = item.get("content").and_then(|c| c.as_array()) {
                            for part in parts {
                                if part.get("type").and_then(|t| t.as_str()) == Some("output_text")
                                {
                                    let text = part
                                        .get("text")
                                        .and_then(|t| t.as_str())
                                        .unwrap_or("")
                                        .to_string();
                                    if !text.is_empty() {
                                        content.push(ContentBlock::Text { text });
                                    }
                                }
                            }
                        }
                    }
                    Some("function_call") => {
                        let call_id = item
                            .get("call_id")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        let name = item
                            .get("name")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        let arguments_str = item
                            .get("arguments")
                            .and_then(|v| v.as_str())
                            .unwrap_or("{}");
                        let input: Value = serde_json::from_str(arguments_str).unwrap_or(json!({}));
                        content.push(ContentBlock::ToolUse {
                            id: call_id,
                            name,
                            input,
                        });
                        stop_reason = Some(StopReason::ToolUse);
                    }
                    Some("reasoning") => {
                        if let Some(summary) = item.get("summary").and_then(|s| s.as_array()) {
                            for s in summary {
                                if s.get("type").and_then(|t| t.as_str()) == Some("summary_text") {
                                    let text = s
                                        .get("text")
                                        .and_then(|t| t.as_str())
                                        .unwrap_or("")
                                        .to_string();
                                    if !text.is_empty() {
                                        content.push(ContentBlock::Thinking {
                                            thinking: text,
                                            signature: String::new(),
                                        });
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }

        // If no explicit stop_reason was inferred from a function_call, check
        // the response status.
        if stop_reason.is_none() {
            stop_reason = match value.get("status").and_then(|s| s.as_str()) {
                Some("completed") => Some(StopReason::EndTurn),
                Some("incomplete") | Some("incomplete_output") => Some(StopReason::MaxTokens),
                _ => Some(StopReason::EndTurn),
            };
        }

        let usage = value.get("usage").map(|u| {
            let mut usage = usage_from_openai_input(u, "input_tokens");
            usage.output_tokens = u.get("output_tokens").and_then(|v| v.as_u64()).unwrap_or(0);
            usage
        });

        Ok(Message {
            id,
            type_: "message".to_string(),
            role: Role::Assistant,
            origin: MessageOrigin::default(),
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
        event_type: &str,
        data: &str,
        state: &mut StreamState,
    ) -> Result<Option<MessageStreamEvent>> {
        // The Responses API uses named SSE events: `response.created`,
        // `response.output_text.delta`, `response.function_call_arguments.delta`,
        // `response.completed`, etc.
        match event_type {
            "response.created" | "response.in_progress" => {
                if !state.started {
                    state.started = true;
                    let value: Value = serde_json::from_str(data).map_err(|e| {
                        AnthropicError::StreamError(format!(
                            "failed to parse response.created: {e}"
                        ))
                    })?;
                    let resp = &value["response"];
                    state.response_id = resp.get("id").and_then(|v| v.as_str()).map(str::to_string);
                    state.model = resp
                        .get("model")
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                    let message = Message {
                        id: state.response_id.clone().unwrap_or_default(),
                        type_: "message".to_string(),
                        role: Role::Assistant,
                        origin: MessageOrigin::default(),
                        content: Vec::new(),
                        model: state.model.clone(),
                        stop_reason: None,
                        stop_sequence: None,
                        usage: None,
                        request_id: None,
                    };
                    return Ok(Some(MessageStreamEvent::MessageStart { message }));
                }
                Ok(None)
            }

            "response.output_item.added" => {
                // A new output item (message/function_call/reasoning) is
                // starting. For function_call items, open a ToolUse block.
                let value: Value = serde_json::from_str(data).map_err(|e| {
                    AnthropicError::StreamError(format!(
                        "failed to parse response.output_item.added: {e}"
                    ))
                })?;
                let item = &value["item"];
                match item.get("type").and_then(|t| t.as_str()) {
                    Some("function_call") => {
                        let block_index = state.next_block_index;
                        state.next_block_index += 1;
                        let id = item
                            .get("call_id")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        let name = item
                            .get("name")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        let idx_key =
                            item.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                        state.tool_calls.insert(
                            idx_key,
                            crate::wire::ToolCallSlot {
                                block_index,
                                id,
                                name: name.clone(),
                                block_started: true,
                                ..Default::default()
                            },
                        );
                        Ok(Some(MessageStreamEvent::ContentBlockStart {
                            content_block: ContentBlock::ToolUse {
                                id: state.tool_calls[&idx_key].id.clone(),
                                name,
                                input: json!({}),
                            },
                            index: block_index,
                        }))
                    }
                    Some("message") => {
                        // 不在此打开文本块：真实的 Responses 流在
                        // output_item.added 之后逐个发 output_text.delta，
                        // 若这里提前置 text_block_open，首个 delta 会走
                        // Delta 分支而没有对应的 ContentBlockStart，文本
                        // 会被组装端整段丢弃。让首个 delta 自行开块。
                        Ok(None)
                    }
                    _ => Ok(None),
                }
            }

            "response.output_text.delta" => {
                let value: Value = serde_json::from_str(data).map_err(|e| {
                    AnthropicError::StreamError(format!(
                        "failed to parse response.output_text.delta: {e}"
                    ))
                })?;
                let text = value.get("delta").and_then(|d| d.as_str()).unwrap_or("");
                if text.is_empty() {
                    return Ok(None);
                }
                if !state.text_block_open {
                    state.text_block_open = true;
                    state.next_block_index = 0;
                    // 开块事件直接携带本段文本——适配器每事件只能返回一个
                    // 事件，若只发空 Start，这段 delta 的文本就丢了（某些
                    // 网关不发 output_item.added，首段文本会落在这里）。
                    return Ok(Some(MessageStreamEvent::ContentBlockStart {
                        content_block: ContentBlock::Text {
                            text: text.to_string(),
                        },
                        index: 0,
                    }));
                }
                Ok(Some(MessageStreamEvent::ContentBlockDelta {
                    delta: ContentBlockDelta::TextDelta {
                        text: text.to_string(),
                    },
                    index: 0,
                }))
            }

            "response.function_call_arguments.delta" => {
                let value: Value = serde_json::from_str(data).map_err(|e| {
                    AnthropicError::StreamError(format!(
                        "failed to parse response.function_call_arguments.delta: {e}"
                    ))
                })?;
                let partial = value.get("delta").and_then(|d| d.as_str()).unwrap_or("");
                if partial.is_empty() {
                    return Ok(None);
                }
                let idx_key = value
                    .get("item_index")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as u32;
                let block_index = state
                    .tool_calls
                    .get(&idx_key)
                    .map(|s| s.block_index)
                    .unwrap_or(0);
                if let Some(slot) = state.tool_calls.get_mut(&idx_key) {
                    slot.arguments.push_str(partial);
                }
                Ok(Some(MessageStreamEvent::ContentBlockDelta {
                    delta: ContentBlockDelta::InputJsonDelta {
                        partial_json: partial.to_string(),
                    },
                    index: block_index,
                }))
            }

            "response.function_call_arguments.done" => {
                // Codex 后端（chatgpt.com OAuth）不发
                // function_call_arguments.delta，参数完整地出现在这个
                // done 事件里。只在尚未积累到任何 delta 时补发——常规
                // Responses 流在 delta 之后也会发 done（携带全文），重复
                // 追加会把参数拼两遍。
                let value: Value = serde_json::from_str(data).map_err(|e| {
                    AnthropicError::StreamError(format!(
                        "failed to parse response.function_call_arguments.done: {e}"
                    ))
                })?;
                let final_args = value
                    .get("arguments")
                    .and_then(|d| d.as_str())
                    .unwrap_or("");
                if final_args.is_empty() {
                    return Ok(None);
                }
                let idx_key = value
                    .get("item_index")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as u32;
                if let Some(slot) = state.tool_calls.get_mut(&idx_key)
                    && slot.arguments.is_empty()
                {
                    slot.arguments.push_str(final_args);
                    return Ok(Some(MessageStreamEvent::ContentBlockDelta {
                        delta: ContentBlockDelta::InputJsonDelta {
                            partial_json: final_args.to_string(),
                        },
                        index: slot.block_index,
                    }));
                }
                Ok(None)
            }

            "response.output_item.done" => {
                // 工具项参数流结束：发 ContentBlockStop——装配器只在此刻
                // 把累积的参数字符串解析回对象（见 streaming.rs 的终结
                // 逻辑）。不发的话 tool_use.input 停留在字符串，工具执行
                // 器反序列化直接报 invalid type: string。
                if let Ok(value) = serde_json::from_str::<Value>(data) {
                    let item = &value["item"];
                    if item.get("type").and_then(|t| t.as_str()) == Some("function_call") {
                        let idx_key =
                            item.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                        if let Some(slot) = state.tool_calls.get_mut(&idx_key) {
                            // 兜底：个别后端既不发 delta 也不发
                            // function_call_arguments.done，参数直接挂在
                            // output_item.done 的 item.arguments 上。此刻
                            // slot.arguments 仍为空就把全文补进流里，否则
                            // tool_use.input 恒为 {}。
                            let item_args =
                                item.get("arguments").and_then(|v| v.as_str()).unwrap_or("");
                            if slot.arguments.is_empty() && !item_args.is_empty() {
                                slot.arguments.push_str(item_args);
                                state.pending_events.push_back(
                                    MessageStreamEvent::ContentBlockDelta {
                                        delta: ContentBlockDelta::InputJsonDelta {
                                            partial_json: item_args.to_string(),
                                        },
                                        index: slot.block_index,
                                    },
                                );
                            }
                            let block_index = slot.block_index;
                            return Ok(Some(MessageStreamEvent::ContentBlockStop {
                                index: block_index,
                            }));
                        }
                    }
                }
                Ok(None)
            }

            "response.completed" => {
                // Final event: extract usage + stop_reason if present, then
                // terminate.
                if let Ok(value) = serde_json::from_str::<Value>(data) {
                    let resp = &value["response"];
                    if let Some(usage) = resp.get("usage") {
                        let mut decoded = usage_from_openai_input(usage, "input_tokens");
                        decoded.output_tokens = usage
                            .get("output_tokens")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0);
                        state.usage = Some(decoded);
                    }
                    state.stop_reason =
                        resp.get("status")
                            .and_then(|s| s.as_str())
                            .and_then(|s| match s {
                                "completed" => Some(StopReason::EndTurn),
                                "incomplete" | "incomplete_output" => Some(StopReason::MaxTokens),
                                _ => None,
                            });
                }
                // response.completed 是流上最后一个 SSE 事件，而适配器每个
                // SSE 事件只能返回一个规范事件——把带 usage/stop_reason 的
                // MessageDelta 排进 pending，由 SSE 泵在返回的 MessageStop
                // 之前发出。没有它，运行时的 UsageUpdate 与流式装配出的
                // 最终 message 的 usage 全为 0。
                state
                    .pending_events
                    .push_back(MessageStreamEvent::MessageDelta {
                        delta: MessageDelta {
                            stop_reason: state.stop_reason.clone(),
                            stop_sequence: None,
                        },
                        usage: MessageDeltaUsage {
                            output_tokens: state
                                .usage
                                .as_ref()
                                .map(|u| u.output_tokens)
                                .unwrap_or(0),
                            input_tokens: state.usage.as_ref().map(|u| u.input_tokens),
                            cache_creation_input_tokens: state
                                .usage
                                .as_ref()
                                .and_then(|u| u.cache_creation_input_tokens),
                            cache_read_input_tokens: state
                                .usage
                                .as_ref()
                                .and_then(|u| u.cache_read_input_tokens),
                            server_tool_use: None,
                        },
                    });
                Ok(Some(MessageStreamEvent::MessageStop))
            }

            // All other events (content_part.added, output_text.done,
            // output_item.done, response.failed, etc.) are skipped — the
            // canonical event stream doesn't need them.
            _ => Ok(None),
        }
    }
}

/// Public Responses API with the ChatGPT plan preview request constraints.
pub(crate) struct ChatgptPlanWire;

impl WireProtocol for ChatgptPlanWire {
    fn id(&self) -> &'static str {
        "chatgpt_plan_responses"
    }

    fn requires_stream_stop(&self) -> bool {
        true
    }

    fn features(&self) -> ProtocolFeatures {
        OpenAiResponsesWire.features()
    }

    fn encode_request(&self, params: &MessageCreateParams, streaming: bool) -> Result<WireRequest> {
        if !streaming {
            return Err(AnthropicError::Configuration {
                message: "ChatGPT plan requests require streaming".to_string(),
            });
        }
        let mut request = OpenAiResponsesWire.encode_request(params, streaming)?;
        let mut body: serde_json::Map<String, Value> = serde_json::from_slice(&request.body)?;
        for field in ["max_output_tokens", "temperature", "top_p"] {
            body.remove(field);
        }
        if let Some(Value::Array(input)) = body.get_mut("input") {
            for item in input {
                if item["type"] == "function_call" {
                    item["namespace"] = json!("autonomics");
                }
            }
        }
        if let Some(Value::Array(tools)) = body.get_mut("tools") {
            for tool in tools.iter_mut() {
                // Preserve optional fields in Autonomics tool schemas.
                tool["strict"] = json!(false);
            }
            let tools = std::mem::take(tools);
            body["tools"] = json!([{
                "type": "namespace",
                "name": "autonomics",
                "description": "Tools provided by Autonomics",
                "tools": tools,
            }]);
            if let Some(Value::Object(choice)) = body.get_mut("tool_choice")
                && choice.get("type").and_then(Value::as_str) == Some("function")
            {
                choice.insert("namespace".to_string(), json!("autonomics"));
            }
        }
        request.body = serde_json::to_vec(&body)?;
        Ok(request)
    }

    fn decode_response(
        &self,
        status: u16,
        body: &str,
        request_id: Option<RequestId>,
    ) -> Result<Message> {
        OpenAiResponsesWire.decode_response(status, body, request_id)
    }

    fn adapt_sse_event(
        &self,
        event_type: &str,
        data: &str,
        state: &mut StreamState,
    ) -> Result<Option<MessageStreamEvent>> {
        if data == "[DONE]" {
            return Ok(None);
        }
        let payload;
        let event_type = if event_type.is_empty() || event_type == "message" {
            payload = serde_json::from_str::<Value>(data)?;
            payload["type"].as_str().unwrap_or(event_type)
        } else {
            event_type
        };
        if matches!(
            event_type,
            "response.failed" | "response.incomplete" | "error"
        ) {
            let value: Value = serde_json::from_str(data)?;
            let code = value
                .pointer("/response/error/code")
                .or_else(|| value.pointer("/response/incomplete_details/reason"))
                .or_else(|| value.get("code"))
                .and_then(Value::as_str)
                .unwrap_or("unknown_error");
            return Err(AnthropicError::StreamError(format!(
                "ChatGPT plan inference ended with {event_type}: {code}"
            )));
        }
        OpenAiResponsesWire.adapt_sse_event(event_type, data, state)
    }
}

/// Convert a Chat-shaped content value into a Responses `message` input item.
///
/// Responses uses `input_text` / `input_image` content part types rather than
/// Chat's `text` / `image_url` — but only on the user role. Assistant-role
/// message items must carry `output_text` parts; the API rejects `input_text`
/// there ("Invalid value: 'input_text'. Supported values are: 'output_text'
/// and 'refusal'.").
fn responses_message_item(role: &str, content: &Value) -> Value {
    let text_type = if role == "assistant" {
        "output_text"
    } else {
        "input_text"
    };
    match content {
        Value::String(s) => json!({
            "type": "message",
            "role": role,
            "content": [{"type": text_type, "text": s}],
        }),
        Value::Array(parts) => {
            let mapped: Vec<Value> = parts
                .iter()
                .map(|p| match p.get("type").and_then(|t| t.as_str()) {
                    Some("text") => json!({
                        "type": text_type,
                        "text": p.get("text").cloned().unwrap_or(json!("")),
                    }),
                    Some("image_url") => {
                        // The Chat-shaped part carries `image_url` as an
                        // object ({"url": …}); the Responses API expects the
                        // bare URL / data-URI string (sending the object is a
                        // 400: "expected an image URL, but got an object").
                        let url = p
                            .get("image_url")
                            .and_then(|v| v.get("url"))
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        json!({
                            "type": "input_image",
                            "image_url": url,
                        })
                    }
                    _ => p.clone(),
                })
                .collect();
            json!({
                "type": "message",
                "role": role,
                "content": mapped,
            })
        }
        _ => json!({"type": "message", "role": role, "content": content.clone()}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::messages::MessageCreateBuilder;
    use crate::types::tools::{ToolChoice, ToolDefinitionBuilder};

    #[test]
    fn chatgpt_plan_request_obeys_public_preview_constraints() {
        let params = MessageCreateBuilder::new("gpt-6.1-sol", 1024)
            .system("Be helpful.")
            .user("hi")
            .tools(vec![
                ToolDefinitionBuilder::new("lookup", "Look up a record").build(),
            ])
            .build();
        let request = ChatgptPlanWire.encode_request(&params, true).unwrap();
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        assert_eq!(request.endpoint_path, "/v1/responses");
        assert_eq!(body["store"], false);
        assert_eq!(body["stream"], true);
        assert_eq!(body["instructions"], "Be helpful.");
        assert_eq!(body["tools"][0]["type"], "namespace");
        assert_eq!(body["tools"][0]["tools"][0]["name"], "lookup");
        assert!(body.get("max_output_tokens").is_none());
        assert!(ChatgptPlanWire.encode_request(&params, false).is_err());
    }

    #[test]
    fn chatgpt_plan_requires_completed_inference() {
        let mut state = StreamState::default();
        assert!(ChatgptPlanWire.requires_stream_stop());
        assert!(
            ChatgptPlanWire
                .adapt_sse_event("message", "[DONE]", &mut state)
                .unwrap()
                .is_none()
        );
        let failure = r#"{"type":"response.failed","response":{"error":{"code":"subscription_sharing_usage_limit_exceeded"}}}"#;
        let error = ChatgptPlanWire
            .adapt_sse_event("message", failure, &mut state)
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("subscription_sharing_usage_limit_exceeded")
        );
        assert!(matches!(
            ChatgptPlanWire
                .adapt_sse_event(
                    "response.completed",
                    r#"{"response":{"status":"completed"}}"#,
                    &mut state
                )
                .unwrap(),
            Some(MessageStreamEvent::MessageStop)
        ));
    }

    #[test]
    fn responses_image_part_flattens_url_object_to_string() {
        let item = responses_message_item(
            "user",
            &json!([
                {"type": "text", "text": "look"},
                {"type": "image_url", "image_url": {"url": "data:image/jpeg;base64,QUJD"}},
            ]),
        );
        assert_eq!(
            item["content"][1],
            json!({"type": "input_image", "image_url": "data:image/jpeg;base64,QUJD"}),
            "Responses expects image_url as a plain string, not an object"
        );
    }

    #[test]
    fn responses_wire_encodes_basic_request() {
        let wire = OpenAiResponsesWire;
        let params = MessageCreateBuilder::new("gpt-4o", 1024)
            .system("Be helpful.")
            .user("Hello!")
            .build();
        let req = wire.encode_request(&params, false).unwrap();
        assert_eq!(req.endpoint_path, "/v1/responses");

        let body: Value = serde_json::from_slice(&req.body).unwrap();
        assert_eq!(body["model"], "gpt-4o");
        assert_eq!(body["instructions"], "Be helpful.");
        assert_eq!(body["store"], false);
        // User message becomes a typed input item.
        assert_eq!(body["input"][0]["type"], "message");
        assert_eq!(body["input"][0]["role"], "user");
        assert_eq!(body["input"][0]["content"][0]["type"], "input_text");
        assert_eq!(body["input"][0]["content"][0]["text"], "Hello!");
        assert_eq!(body["max_output_tokens"], 1024);
    }

    #[test]
    fn responses_wire_emits_nested_reasoning() {
        let wire = OpenAiResponsesWire;
        let params = MessageCreateBuilder::new("o3", 4096)
            .user("think")
            .reasoning_effort(crate::types::ReasoningEffort::High)
            .build();
        let req = wire.encode_request(&params, false).unwrap();
        let body: Value = serde_json::from_slice(&req.body).unwrap();
        assert_eq!(body["reasoning"]["effort"], "high");
    }

    #[test]
    fn responses_wire_translates_tools_flat() {
        let wire = OpenAiResponsesWire;
        let tool = ToolDefinitionBuilder::new("search", "Search the web").build();
        let params = MessageCreateBuilder::new("gpt-4o", 1024)
            .user("find x")
            .tools(vec![tool])
            .tool_choice(ToolChoice::Any)
            .build();
        let req = wire.encode_request(&params, false).unwrap();
        let body: Value = serde_json::from_slice(&req.body).unwrap();
        assert_eq!(body["tools"][0]["type"], "function");
        assert_eq!(body["tools"][0]["name"], "search");
        // No nested `function` wrapper on Responses.
        assert!(body["tools"][0].get("function").is_none());
        assert_eq!(body["tool_choice"], "required");
    }

    #[test]
    fn responses_wire_types_assistant_history_as_output_text() {
        // 回归：回放 assistant 历史时，message 条目的文本 part 必须是
        // `output_text`——Responses API 在 assistant 角色上拒绝 `input_text`。
        let wire = OpenAiResponsesWire;
        let params = MessageCreateBuilder::new("gpt-4o", 1024)
            .user("hi")
            .assistant("hello back")
            .user("again")
            .build();
        let req = wire.encode_request(&params, false).unwrap();
        let body: Value = serde_json::from_slice(&req.body).unwrap();
        assert_eq!(body["input"][0]["role"], "user");
        assert_eq!(body["input"][0]["content"][0]["type"], "input_text");
        assert_eq!(body["input"][1]["role"], "assistant");
        assert_eq!(body["input"][1]["content"][0]["type"], "output_text");
        assert_eq!(body["input"][1]["content"][0]["text"], "hello back");
    }

    #[test]
    fn responses_wire_decodes_text_response() {
        let wire = OpenAiResponsesWire;
        let body = r#"{
            "id": "resp_1",
            "object": "response",
            "model": "gpt-4o",
            "status": "completed",
            "output": [
                {"type": "message", "role": "assistant", "content": [
                    {"type": "output_text", "text": "Hi there"}
                ]}
            ],
            "usage": {
                "input_tokens": 80,
                "output_tokens": 2,
                "input_tokens_details": {
                    "cached_tokens": 60,
                    "cache_write_tokens": 5
                }
            }
        }"#;
        let msg = wire.decode_response(200, body, None).unwrap();
        assert_eq!(msg.id, "resp_1");
        assert_eq!(msg.role, Role::Assistant);
        match &msg.content[0] {
            ContentBlock::Text { text } => assert_eq!(text, "Hi there"),
            other => panic!("expected text, got {other:?}"),
        }
        assert_eq!(msg.stop_reason, Some(StopReason::EndTurn));
        let usage = msg.usage.unwrap();
        assert_eq!(usage.input_tokens, 15);
        assert_eq!(usage.output_tokens, 2);
        assert_eq!(usage.cache_read_input_tokens, Some(60));
        assert_eq!(usage.cache_creation_input_tokens, Some(5));
    }

    #[test]
    fn responses_wire_decodes_function_call() {
        let wire = OpenAiResponsesWire;
        let body = r#"{
            "id": "resp_2",
            "model": "gpt-4o",
            "status": "completed",
            "output": [
                {"type": "function_call", "call_id": "call_9", "name": "search", "arguments": "{\"q\":\"rust\"}"}
            ],
            "usage": {"input_tokens": 1, "output_tokens": 1}
        }"#;
        let msg = wire.decode_response(200, body, None).unwrap();
        assert_eq!(msg.stop_reason, Some(StopReason::ToolUse));
        match &msg.content[0] {
            ContentBlock::ToolUse { id, name, input } => {
                assert_eq!(id, "call_9");
                assert_eq!(name, "search");
                assert_eq!(input["q"], "rust");
            }
            other => panic!("expected tool_use, got {other:?}"),
        }
    }

    #[test]
    fn responses_stream_emits_message_start_and_text_delta() {
        let wire = OpenAiResponsesWire;
        let mut state = StreamState::default();

        let created = r#"{"type":"response.created","response":{"id":"resp_x","model":"gpt-4o"}}"#;
        let ev = wire
            .adapt_sse_event("response.created", created, &mut state)
            .unwrap()
            .unwrap();
        assert!(matches!(ev, MessageStreamEvent::MessageStart { .. }));

        let delta = r#"{"type":"response.output_text.delta","delta":"Hello"}"#;
        // First delta triggers ContentBlockStart — carrying its own text.
        let ev = wire
            .adapt_sse_event("response.output_text.delta", delta, &mut state)
            .unwrap()
            .unwrap();
        match ev {
            MessageStreamEvent::ContentBlockStart { content_block, .. } => match content_block {
                ContentBlock::Text { text } => assert_eq!(text, "Hello"),
                other => panic!("{other:?}"),
            },
            other => panic!("{other:?}"),
        }

        let delta2 = r#"{"type":"response.output_text.delta","delta":" world"}"#;
        let ev = wire
            .adapt_sse_event("response.output_text.delta", delta2, &mut state)
            .unwrap()
            .unwrap();
        match ev {
            MessageStreamEvent::ContentBlockDelta { delta, .. } => match delta {
                ContentBlockDelta::TextDelta { text } => assert_eq!(text, " world"),
                other => panic!("{other:?}"),
            },
            other => panic!("{other:?}"),
        }

        let completed = r#"{"type":"response.completed","response":{"status":"completed","usage":{"input_tokens":1,"output_tokens":2}}}"#;
        let ev = wire
            .adapt_sse_event("response.completed", completed, &mut state)
            .unwrap()
            .unwrap();
        assert_eq!(ev, MessageStreamEvent::MessageStop);
    }

    #[test]
    fn responses_stream_queues_usage_delta_before_message_stop() {
        // 回归：response.completed 是流上最后一个 SSE 事件且携带 usage，
        // 适配器只能返回一个事件——usage 版 MessageDelta 必须排进
        // pending_events 由 SSE 泵在 MessageStop 之前代发，否则运行时
        // UsageUpdate 与流式装配的最终 message usage 全为 0。
        let wire = OpenAiResponsesWire;
        let mut state = StreamState::default();

        let created = r#"{"type":"response.created","response":{"id":"resp_x","model":"gpt-4o"}}"#;
        wire.adapt_sse_event("response.created", created, &mut state)
            .unwrap();
        assert!(state.pending_events.is_empty());

        let completed = r#"{"type":"response.completed","response":{"status":"completed","usage":{"input_tokens":120,"output_tokens":30,"input_tokens_details":{"cached_tokens":100,"cache_write_tokens":5}}}}"#;
        let ev = wire
            .adapt_sse_event("response.completed", completed, &mut state)
            .unwrap()
            .unwrap();
        assert_eq!(ev, MessageStreamEvent::MessageStop);
        assert_eq!(state.pending_events.len(), 1);
        match state.pending_events.pop_front().unwrap() {
            MessageStreamEvent::MessageDelta { delta, usage } => {
                assert_eq!(delta.stop_reason, Some(StopReason::EndTurn));
                assert_eq!(usage.input_tokens, Some(15));
                assert_eq!(usage.output_tokens, 30);
                assert_eq!(usage.cache_read_input_tokens, Some(100));
                assert_eq!(usage.cache_creation_input_tokens, Some(5));
            }
            other => panic!("expected MessageDelta, got {other:?}"),
        }
    }

    #[test]
    fn responses_stream_emits_block_stop_for_finished_tool_item() {
        // 回归：output_item.done(function_call) 必须转成 ContentBlockStop，
        // 装配器只在该事件上把累积的参数字符串解析回对象。
        let wire = OpenAiResponsesWire;
        let mut state = StreamState::default();

        let created =
            r#"{"type":"response.created","response":{"id":"resp_x","model":"gpt-6-astra"}}"#;
        wire.adapt_sse_event("response.created", created, &mut state)
            .unwrap();
        let added = r#"{"type":"response.output_item.added","item":{"type":"function_call","index":0,"call_id":"call_1","name":"lit_search"}}"#;
        wire.adapt_sse_event("response.output_item.added", added, &mut state)
            .unwrap();
        let delta = r#"{"type":"response.function_call_arguments.delta","item_index":0,"delta":"{\"limit\":20}"}"#;
        wire.adapt_sse_event("response.function_call_arguments.delta", delta, &mut state)
            .unwrap();

        let done = r#"{"type":"response.output_item.done","item":{"type":"function_call","index":0,"call_id":"call_1","name":"lit_search","arguments":"{\"limit\":20}"}}"#;
        let ev = wire
            .adapt_sse_event("response.output_item.done", done, &mut state)
            .unwrap()
            .expect("done must emit an event");
        assert_eq!(
            ev,
            MessageStreamEvent::ContentBlockStop { index: 0 },
            "tool block must be closed with ContentBlockStop"
        );

        // 非工具项的 done 不发事件。
        let msg_done =
            r#"{"type":"response.output_item.done","item":{"type":"message","index":1}}"#;
        assert!(
            wire.adapt_sse_event("response.output_item.done", msg_done, &mut state)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn responses_stream_codex_args_only_in_done_events() {
        // 回归：Codex OAuth 后端不发 function_call_arguments.delta，参数
        // 完整地出现在 function_call_arguments.done / output_item.done 里。
        // 只认 delta 的话 slot.arguments 恒空，tool_use.input 变成 {}。
        let wire = OpenAiResponsesWire;
        let mut state = StreamState::default();

        let created =
            r#"{"type":"response.created","response":{"id":"resp_x","model":"gpt-5-codex"}}"#;
        wire.adapt_sse_event("response.created", created, &mut state)
            .unwrap();
        let added = r#"{"type":"response.output_item.added","item":{"type":"function_call","index":0,"call_id":"call_1","name":"lit_search"}}"#;
        wire.adapt_sse_event("response.output_item.added", added, &mut state)
            .unwrap();

        // 无任何 delta；function_call_arguments.done 携带完整参数。
        let args_done = r#"{"type":"response.function_call_arguments.done","item_index":0,"arguments":"{\"limit\":20}"}"#;
        let ev = wire
            .adapt_sse_event(
                "response.function_call_arguments.done",
                args_done,
                &mut state,
            )
            .unwrap()
            .expect("args-only-in-done must emit the full arguments");
        assert_eq!(
            ev,
            MessageStreamEvent::ContentBlockDelta {
                index: 0,
                delta: ContentBlockDelta::InputJsonDelta {
                    partial_json: "{\"limit\":20}".to_string(),
                },
            }
        );

        // output_item.done 只收尾，不再重复补参数。
        let done = r#"{"type":"response.output_item.done","item":{"type":"function_call","index":0,"call_id":"call_1","name":"lit_search","arguments":"{\"limit\":20}"}}"#;
        let ev = wire
            .adapt_sse_event("response.output_item.done", done, &mut state)
            .unwrap()
            .expect("done must emit an event");
        assert_eq!(ev, MessageStreamEvent::ContentBlockStop { index: 0 });
        assert!(
            state.pending_events.is_empty(),
            "arguments already delivered; done must not duplicate them"
        );
    }

    #[test]
    fn responses_stream_item_done_carries_arguments_fallback() {
        // 兜底：既无 delta 也无 function_call_arguments.done，参数直接
        // 挂在 output_item.done 的 item.arguments 上——补一条
        // InputJsonDelta 进 pending_events（泵会先于 Stop 发出）。
        let wire = OpenAiResponsesWire;
        let mut state = StreamState::default();

        let created =
            r#"{"type":"response.created","response":{"id":"resp_x","model":"gpt-5-codex"}}"#;
        wire.adapt_sse_event("response.created", created, &mut state)
            .unwrap();
        let added = r#"{"type":"response.output_item.added","item":{"type":"function_call","index":0,"call_id":"call_2","name":"run_query"}}"#;
        wire.adapt_sse_event("response.output_item.added", added, &mut state)
            .unwrap();

        let done = r#"{"type":"response.output_item.done","item":{"type":"function_call","index":0,"call_id":"call_2","name":"run_query","arguments":"{\"q\":\"hi\"}"}}"#;
        let ev = wire
            .adapt_sse_event("response.output_item.done", done, &mut state)
            .unwrap()
            .expect("done must emit an event");
        assert_eq!(ev, MessageStreamEvent::ContentBlockStop { index: 0 });
        assert_eq!(state.pending_events.len(), 1);
        assert_eq!(
            state.pending_events.pop_front().unwrap(),
            MessageStreamEvent::ContentBlockDelta {
                index: 0,
                delta: ContentBlockDelta::InputJsonDelta {
                    partial_json: "{\"q\":\"hi\"}".to_string(),
                },
            }
        );
    }

    #[test]
    fn responses_stream_args_done_does_not_duplicate_after_deltas() {
        // 常规 Responses 流在 delta 之后也发 function_call_arguments.done
        // （携带全文）——此时不得再次追加，否则参数被拼两遍。
        let wire = OpenAiResponsesWire;
        let mut state = StreamState::default();

        let created = r#"{"type":"response.created","response":{"id":"resp_x","model":"gpt-4o"}}"#;
        wire.adapt_sse_event("response.created", created, &mut state)
            .unwrap();
        let added = r#"{"type":"response.output_item.added","item":{"type":"function_call","index":0,"call_id":"call_3","name":"lit_search"}}"#;
        wire.adapt_sse_event("response.output_item.added", added, &mut state)
            .unwrap();
        let delta = r#"{"type":"response.function_call_arguments.delta","item_index":0,"delta":"{\"limit\":20}"}"#;
        wire.adapt_sse_event("response.function_call_arguments.delta", delta, &mut state)
            .unwrap();

        let args_done = r#"{"type":"response.function_call_arguments.done","item_index":0,"arguments":"{\"limit\":20}"}"#;
        assert!(
            wire.adapt_sse_event(
                "response.function_call_arguments.done",
                args_done,
                &mut state
            )
            .unwrap()
            .is_none(),
            "done after deltas must not re-emit the full arguments"
        );
    }

    #[test]
    fn responses_stream_with_output_item_added_keeps_all_text() {
        // 真实 Responses 事件序：output_item.added(message) 在文本 delta
        // 之前。回归：added 不得提前置 text_block_open，否则所有 delta
        // 都没有 ContentBlockStart 而被整段丢弃。
        let wire = OpenAiResponsesWire;
        let mut state = StreamState::default();

        let created = r#"{"type":"response.created","response":{"id":"resp_x","model":"gpt-4o"}}"#;
        wire.adapt_sse_event("response.created", created, &mut state)
            .unwrap();
        let added =
            r#"{"type":"response.output_item.added","item":{"type":"message","id":"msg_1"}}"#;
        assert!(
            wire.adapt_sse_event("response.output_item.added", added, &mut state)
                .unwrap()
                .is_none()
        );

        let ev = wire
            .adapt_sse_event(
                "response.output_text.delta",
                r#"{"delta":"first"}"#,
                &mut state,
            )
            .unwrap()
            .unwrap();
        assert!(matches!(
            &ev,
            MessageStreamEvent::ContentBlockStart {
                content_block: ContentBlock::Text { text },
                ..
            } if text == "first"
        ));
        let ev = wire
            .adapt_sse_event(
                "response.output_text.delta",
                r#"{"delta":"-second"}"#,
                &mut state,
            )
            .unwrap()
            .unwrap();
        assert!(matches!(
            &ev,
            MessageStreamEvent::ContentBlockDelta {
                delta: ContentBlockDelta::TextDelta { text },
                index: 0,
            } if text == "-second"
        ));
    }
}
