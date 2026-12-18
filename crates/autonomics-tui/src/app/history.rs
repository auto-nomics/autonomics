//! Persisted transcript conversion helpers.

use crate::state;
use agentik_sdk::types::messages::{ContentBlock, Message, Role};

/// Convert a flat list of SDK `Message`s (as returned by
/// `Session::render_context()`) into TUI `ChatLine`s for display.
///
/// Each message can contain multiple `ContentBlock`s:
/// - User text → `ChatLine::User`
/// - System text → skipped (system prompt isn't shown)
/// - Assistant text → `ChatLine::Assistant`
/// - Assistant thinking → `ChatLine::Thinking`
/// - `tool_use` → `ChatLine::ToolCall`
/// - `tool_result` → `ChatLine::ToolResult`
///
/// Summary checkpoint messages (from compaction) are rendered as
/// `ChatLine::Assistant` with a prefix so the user can see what was
/// summarized.
pub(super) fn messages_to_chatlines(messages: &[Message]) -> Vec<state::ChatLine> {
    let mut lines = Vec::new();
    for msg in messages {
        match msg.role {
            Role::User => {
                // Non-user origins (delegation, background, harness notices)
                // render distinctly; typed prompts stay user lines.
                let wrap_text = |text: String| -> state::ChatLine {
                    if msg.origin == agentik_types::MessageOrigin::User {
                        state::ChatLine::User { text, ts: None }
                    } else {
                        state::ChatLine::Injected {
                            origin: msg.origin.clone(),
                            text,
                            ts: None,
                        }
                    }
                };
                // A user message may contain multiple blocks (text +
                // tool_result). Separate them.
                let mut text_parts = String::new();
                for block in &msg.content {
                    match block {
                        ContentBlock::Text { text } => {
                            if !text_parts.is_empty() {
                                text_parts.push('\n');
                            }
                            text_parts.push_str(text);
                        }
                        ContentBlock::ToolResult {
                            content, is_error, ..
                        } => {
                            if !text_parts.is_empty() {
                                lines.push(wrap_text(std::mem::take(&mut text_parts)));
                            }
                            lines.push(state::ChatLine::ToolResult {
                                ok: !is_error.unwrap_or(false),
                                content: content.clone().unwrap_or_default(),
                            });
                        }
                        _ => {}
                    }
                }
                if !text_parts.is_empty() {
                    lines.push(wrap_text(text_parts));
                }
            }
            Role::Assistant => {
                let mut text_parts = String::new();
                for block in &msg.content {
                    match block {
                        ContentBlock::Text { text } => {
                            if !text_parts.is_empty() {
                                text_parts.push('\n');
                            }
                            text_parts.push_str(text);
                        }
                        ContentBlock::Thinking { thinking, .. } if !thinking.is_empty() => {
                            if !text_parts.is_empty() {
                                lines.push(state::ChatLine::Assistant {
                                    text: std::mem::take(&mut text_parts),
                                    usage: None,
                                    ts: None,
                                });
                            }
                            lines.push(state::ChatLine::Thinking(thinking.clone()));
                        }
                        ContentBlock::ToolUse { name, input, .. } => {
                            if !text_parts.is_empty() {
                                lines.push(state::ChatLine::Assistant {
                                    text: std::mem::take(&mut text_parts),
                                    usage: None,
                                    ts: None,
                                });
                            }
                            lines.push(state::ChatLine::ToolCall {
                                name: name.clone(),
                                input: serde_json::to_string_pretty(input)
                                    .unwrap_or_else(|_| input.to_string()),
                            });
                        }
                        _ => {}
                    }
                }
                if !text_parts.is_empty() {
                    lines.push(state::ChatLine::Assistant {
                        text: text_parts,
                        usage: None,
                        ts: None,
                    });
                }
            }
        }
    }
    lines
}
