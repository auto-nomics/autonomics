# Agent Runtime (`agentik-core`)

[English](agent-runtime.md) | [中文](agent-runtime_zh.md)

Uniform agent loop, memory management, tool dispatch, and multi-agent orchestration.

Each agent owns one persistent working context. Independent work uses another
agent; continuation restores that agent automatically. Conversation creation,
switching, forking and closing within an agent are unavailable in the TUI, HTTP
API and headless CLI. `Session` and `session_id` remain internal persistence
and wire-format names for compatibility.

Legacy multi-session agents select their most recently active history once
(ties use creation time and UUID), then persist an immutable `agent_contexts`
binding. Older histories remain readable through storage/history APIs. The
binding survives clock rollback; a missing or ambiguous bound history never
falls back to another or empty context — the agent refuses conversation with
`PERSISTENCE_RECOVERY_REQUIRED` instead.

## Features

- **Uniform agent loop** — One behavioral loop for all agents. Agent personality and tooling are configured _only_ through the toolset and system prompt; no agent-specific code paths in the loop itself (see `crates/agentik-core/src/agent.rs`).
- **Reactive context** — `AgentContext` trait: implement `read()` / `write()`. The loop polls the version at each boundary and injects a `[context-update]` message into memory when it changes. Built-in `InMemoryAgentContext` for tests.
- **Memory with compaction** — `Memory` keeps a rolling list of summarized `MemoryItem`s. When token pressure rises against the model's `context_length`, the oldest segment is summarized by the LLM into a `summary` and a fresh segment is opened.
- **Persistent cross-session memory** — Root-level agents extract high-signal memories from idle persisted sessions, consolidate them into Turso-backed memory entries and a compact summary, inject the summary into the system prompt, and expose bounded `memory_*` read/search tools.
- **Toolset** — `ToolRegistration` + `Toolset` handle schema exposure, parallel dispatch, and per-tool timeouts. Every `T: ToolFunction` is auto-erased to `DynToolFunction` for heterogeneous storage.
- **Built-in tools** — `attempt_complete`, `abort_task` (lifecycle), `bash` (subprocess with kill-on-drop and tail-truncated output).
- **Lifecycle** — `AgentLifecycle` (IDLE / RUNNING / ABORTED) driven by built-in lifecycle tools, so agents self-terminate without external orchestration.
- **Retry with feedback** — Retryable `AgentError`s trigger exponential backoff and the failure reason is injected back into memory for the next attempt.
- **Observation** — Optional `mpsc` event channel streams `AgentUiEvent`s (Thinking, LlmResponse, ToolCall, ToolResult, Requesting, Done, Error) to a TUI or logger.
- **Session telemetry** — Every session accumulates provider-reported token usage
  (including cache reads/writes), successful LLM responses, requested tool uses,
  completed/failed tool results, turn count, and active work time. Per-turn
  deltas ride the terminal `TurnCompleted` event and are persisted beside the
  turn ledger; cumulative values are persisted on the session row and exposed
  through session-list APIs. Active work time excludes `Waiting` periods while
  a background task runs.
- **Snapshots** — `AgentSnapshotStorage` trait with a SQLite backend for persisting agent memory and status.
- **Multi-agent `ProcessManager`** — Spawn, start, stop, restart, and inject messages into multiple agents as independent tokio tasks; aggregates all per-agent events into one `broadcast::Receiver<ProcessEvent>` stream with exit status (`Completed` / `Error` / `Panicked` / `Cancelled` / `Stopped`).

## Persistent memory

The runtime keeps durable memory state in Turso, separate from per-session
compaction. On startup, a root-level agent runs the Codex-style two-phase
pipeline:

1. Phase 1 claims idle persisted sessions in the agent database, extracts a
   structured `raw_memory`, rollout summary, and slug, redacts obvious secret
   lines, and records a source hash so unchanged sessions are skipped.
2. Phase 2 takes the singleton global consolidation lock, merges bounded
   stage-1 records with existing memory entries and ad-hoc user update notes,
   then atomically stores active memory entries, a `v1` summary, and candidate
   semantic observations in Turso.

All agents can search or read memory through dedicated tools; only the compact
summary is automatically prompt-loaded. Set `AUTONOMICS_USE_MEMORY` and
`AUTONOMICS_GENERATE_MEMORY` to override the runtime defaults.

## Proc macros (`agentik-proc`)

- **`#[derive(ToolInput)]`** — Generates `impl ToolInput` from a struct, including the `ToolBuilder` chain, required vs. optional fields (via `Option<T>` or `#[default = ...]`), and `#[desc = "..."]` per-field descriptions. Pair with `#[tool(name = "...", description = "...")]` on the struct.

## Running an agent with a custom tool

```toml
[dependencies]
agentik-core = { path = "..." }
agentik-sdk  = { path = "..." }
agentik-proc = { path = "..." }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

```rust
use std::sync::Arc;

use agentik_core::agent::{Agent, AgentConfig};
use agentik_core::context::InMemoryAgentContext;
use agentik_core::tools::{ToolFunction, ToolResult, ToolRegistration, error::ToolError};
use agentik_core::toolset::Toolset;
use agentik_sdk::model::Model;
use arc_swap::ArcSwapOption;
use agentik_sdk::provider::mimo::{MimoProvider, MODEL_MIMO_V2_5};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

// Declarative tool schema via proc macro.
#[derive(Debug, Deserialize, Serialize, agentik_proc::ToolInput)]
#[tool(name = "echo", description = "Echo back a message")]
pub struct EchoInput {
    #[desc = "The text to echo back"]
    pub text: String,
}

pub struct EchoTool;

#[async_trait]
impl ToolFunction for EchoTool {
    type Input = EchoInput;

    async fn run(&self, input: EchoInput) -> Result<ToolResult, ToolError> {
        Ok(ToolResult::success("echo", format!("echo: {}", input.text)))
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let provider = MimoProvider::new(None, std::env::var("MIMO_API_KEY")?);
    let model = provider.get_model(MODEL_MIMO_V2_5)?;

    // An agent runs on one model slot; `with_router` (below) is how a
    // group of models takes over the choice.
    let slot: Arc<ArcSwapOption<Model>> = Arc::new(ArcSwapOption::from_pointee(Some(model)));

    let ctx = Arc::new(InMemoryAgentContext::new());

    let mut agent = Agent::builder()
        .with_model(slot)
        .with_context(ctx)
        .with_system_prompt_identity("You are a minimal demo agent.")
        .with_config(AgentConfig::default())
        .build()
        .await?;

    agent.register_tool(ToolRegistration::from(EchoTool))?;
    agent.start().await?;
    Ok(())
}
```

## Strategy groups

Several models can be offered as one selection — an ordered primary/backup
list, or a weighted traffic split. The SDK still hands the agent a single
`Model`; the routing lives behind a small seam, `agentik_core::model_router`:

```rust
use std::sync::Arc;
use agentik_core::model_router::{
    ModelRouter, RouteDecision, RouteFailure, RouteRequest, RouteUnavailable, set_router,
};
use agentik_sdk::model::Model;
use arc_swap::ArcSwapOption;

struct Ordered { primary: Model, backup: Model }

#[async_trait::async_trait]
impl ModelRouter for Ordered {
    async fn select(&self, request: RouteRequest<'_>)
        -> Result<RouteDecision, RouteUnavailable>
    {
        // `request.sticky` / `request.tried` name members this inference
        // must not reuse; `request.needs` says what the request requires.
        let model = if request.tried.is_empty() { &self.primary } else { &self.backup };
        Ok(RouteDecision {
            model: model.clone(),
            group_id: "local-first".into(),
            group_name: "Local first".into(),
            member: model.model_spec(),
        })
    }

    async fn report_failure(&self, _failure: &RouteFailure) {}
}

let router = Arc::new(ArcSwapOption::empty());
set_router(&router, Some(Arc::new(Ordered { primary, backup })));

let mut agent = Agent::builder()
    .with_model(slot) // the group's first member stands in for non-turn uses
    .with_router(router)
    .build()
    .await?;
```

The agent loop owns the policy and the router only the mechanics:

- one selection per user turn; the tool loop inside the turn stays on that
  member, re-checked only when new input raises the requirements;
- a recoverable failure moves the same inference to a member not yet tried,
  and every upstream attempt draws from the existing `max_retries` budget;
- once an inference has published text, reasoning or tool-call fragments, a
  broken stream ends the request instead of retrying.

The daemon's runtime implements groups you can name and edit — stored as
`group:<id>` selections, served under `/api/v1/model-config/groups`. See
[模型策略组](design/model-strategy-groups.md).

## Multi-agent orchestration

```rust
use agentik_core::process::ProcessManager;

let manager = ProcessManager::new();

// Spawn (registers but does not start) — returns the agent ID.
let id = manager.spawn(builder).await?;

manager.start(&id)?;
manager.inject_message(&id, vec![/* ContentBlock::Text { ... } */])?;

let mut events = manager.events();
while let Ok(ev) = events.recv().await {
    println!("{ev:?}");
}

// Graceful shutdown of every agent.
let exits = manager.shutdown().await;
```

## Architecture notes

- **Agent loop design.** The core loop only provides generic capabilities — request/response cycling, lifecycle management, effect application, memory compaction. It never encodes agent-specific behavior, tool selection, or prompt engineering. Configure those exclusively via the toolset and system prompt (`agent.rs:1` documents this contract).
- **Termination.** A response with no tool calls signals completion (matches the model's trained prior). `attempt_complete` is retained for compatibility but deprecated; the loop flips to `IDLE` on the no-tool-call branch regardless.
- **Type erasure.** `ToolFunction::Input` is an associated type, so heterogeneous storage erases to `DynToolFunction` via a blanket impl — concrete call sites keep full type information.
- **Multi-agent.** Each agent runs in its own tokio task with its own command channel, status watch, and cancellation token. A forwarder task merges per-agent `AgentUiEvent`s, lifecycle changes, and task-exit signals into the manager's `ProcessEvent` broadcast stream.
