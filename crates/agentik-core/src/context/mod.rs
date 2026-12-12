//! Context — the agent's single persistent working context.
//!
//! An [`Agent`](crate::Agent) owns exactly one [`Context`] (created on its
//! first message, restored from the bound `agent_contexts` record on
//! restart). Independent work creates another agent. The context owns the
//! conversation memory, lifecycle, tool execution state, and cancellation
//! token; the model, tool registry, storage, and system-prompt
//! configuration are shared agent-level resources on [`AgentCore`].
//!
//! ## Merged Memory Model
//!
//! [`Context`] directly holds its conversation data (`messages`, `summary`,
//! `ancestor_summaries`). Compaction operates in-place for model context: the
//! head messages are summarized into `ancestor_summaries`, and only the recent
//! tail is retained in `messages`. The pre-compaction transcript is archived
//! separately so the TUI can retain the user-visible record.
//!
//! ## Module layout
//!
//! This module is a pure facade; implementations live in focused submodules:
//!
//! - `error` — context-state errors (compaction failures, orphaned
//!   tool_results).
//! - `state` — [`Context`] and [`ContextState`] types, constructors,
//!   lifecycle accessors, and persistence glue.
//! - `turn` — per-turn identity, telemetry delta settlement, and wall-clock
//!   timing.
//! - `provider` — [`ContextProvider`] dynamic context injection callback.
//! - `core` — [`AgentCore`]: stable agent-level resources (model, storage,
//!   tool registry, event channel).
//! - `messages` — conversation storage: `remember` / `add_message` with
//!   tool_result adjacency repair, `render_context`, `sanitize_and_persist`.
//! - `compaction` — context compaction: head/tail selection, summarization
//!   prompt, token estimation, old-tool-output pruning.
//! - `tool_images` — re-attaching tool-returned images for vision models.
//! - `acp` — ACP session integration.
//! - `workflow` — the agent loop: `run_context`, `agent_workflow`, the
//!   streaming `request`, retries, and background wait watchers.
//!
//! Durable history records keep the storage-layer `session` naming (sessions
//! table, `PersistOp::StartSession`, ...) — those name the archived
//! record, not this live object.

pub mod error;

pub mod acp;
mod compaction;
mod core;
mod messages;
mod provider;
mod state;
mod tool_images;
mod turn;
mod workflow;

pub use compaction::{DEFAULT_KEEP_TOKENS, estimate_message_tokens};
pub(crate) use core::AgentCore;
pub use provider::ContextProvider;
#[cfg(test)]
pub(crate) use state::make_test_context;
pub use state::{Context, ContextState};
