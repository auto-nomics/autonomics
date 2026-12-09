//! Core [`Context`] and serializable [`ContextState`] types, constructors,
//! lifecycle accessors, and persistence glue.

use std::collections::HashMap;
use std::sync::Arc;

use agentik_sdk::types::AgentEvent;
use agentik_sdk::types::messages::Message;
use agentik_types::{ContextInfo, ContextTelemetry, TurnTelemetry};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::agent::TokenBudget;
use crate::lifecycle::AgentLifecycle;
use crate::storage::{AgentSnapshot, AgentStorage, PersistOp};
use crate::tools::Toolset;

use super::acp;
use super::core::AgentCore;
use super::turn::Turn;

// ─────────────────────────── ContextState ───────────────────────────

/// Serializable conversation state — the snapshot payload.
///
/// Replaces the former `Memory` struct. Stores exactly what is needed to
/// reconstruct a session's conversation: the live messages, any compaction
/// summary for this session, and ancestor summaries from prior compactions.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ContextState {
    pub messages: Vec<Message>,
    pub summary: Option<String>,
    /// Summaries from compaction ancestors, oldest first.
    /// Copied at compaction time so `render_context` is self-contained.
    #[serde(default)]
    pub ancestor_summaries: Vec<String>,
    #[serde(default)]
    pub telemetry: ContextTelemetry,
}

// ─────────────────────────── Context ───────────────────────────

/// One conversation within an agent. Owns the conversation data (formerly
/// Memory), lifecycle, toolset, and cancellation token.
pub struct Context {
    pub id: Uuid,
    pub title: Option<String>,
    pub created_at: i64,
    pub last_active: i64,

    // ── Conversation content (formerly Memory/MemoryItem) ──
    pub messages: Vec<Message>,
    pub summary: Option<String>,
    /// Summaries from compaction ancestors, oldest first.
    pub ancestor_summaries: Vec<String>,
    pub telemetry: ContextTelemetry,
    pub parent_session_id: Option<Uuid>,
    pub fork_point_message_id: Option<String>,

    // ── Runtime state ──
    pub persist_tx: Option<UnboundedSender<PersistOp>>,
    pub lifecycle: AgentLifecycle,
    pub toolset: Toolset,
    pub token_budget: TokenBudget,
    pub cancel_token: CancellationToken,
    pub(super) acp_session: Option<acp::AcpSession>,

    /// Active `wait_task` watchers keyed by task seq. Each value is the
    /// child cancel token for the spawned watcher. Before spawning a new
    /// watcher for the same task, the old one is cancelled to prevent
    /// duplicate message injection.
    pub(crate) active_wait_watchers: HashMap<
        u64,
        (
            CancellationToken,
            std::sync::Arc<std::sync::atomic::AtomicBool>,
        ),
    >,
    /// Delegation id stashed when a turn closed with
    /// `TurnExecutionStatus::Pause`; the next `begin_turn` re-adopts it so
    /// the wake turn stays attributable to the pending delegation.
    pub(crate) resume_delegation_id: Option<Uuid>,
    /// The group member this turn is pinned to. `None` without a router
    /// or before the turn's first request; reset by `begin_turn` so each
    /// user turn selects afresh and the tool loop inside it stays put.
    pub(crate) route: Option<crate::model_router::TurnRoute>,
    /// Monotonic counter stamping every route change (see `RouteInfo::seq`).
    pub(crate) route_seq: u64,

    /// System prompt set by `build_context` and consumed by `request`.
    /// Kept separate from `messages` so the sanitizer never sees it
    /// and tool_use/tool_result indices are not shifted by coalescing.
    pub(crate) pending_system_prompt: Option<String>,
    /// The session's persistent task plan — a first-class citizen that lives
    /// as long as this conversation does. Updated via the `update_plan` tool
    /// (which reaches this same `ArcSwap` through its `ToolContext`) and
    /// injected into the message stream by `inject_state_notices`.
    /// The `ArcSwap` identity is stable for the session's lifetime; use
    /// [`set_plan`](Self::set_plan) to replace contents in place.
    pub(crate) plan: Arc<arc_swap::ArcSwap<agentik_types::AgentPlan>>,
    /// The currently open conversation turn, if any. See [`Turn`].
    pub(super) turn: Option<Turn>,

    /// Back-reference to shared agent resources.
    pub(crate) core: Arc<AgentCore>,
}

impl Context {
    /// Build a Context wired to a freshly-constructed `AgentCore`. Used
    /// only by unit tests that exercise `remember` / `add_message` without a
    /// full agent bootstrap.
    #[cfg(test)]
    pub(crate) fn new_for_tests(shared: Arc<AgentCore>, _path: agentik_types::AgentPath) -> Self {
        Self::new(Uuid::new_v4(), shared)
    }

    /// Create a new empty session.
    pub(crate) fn new(id: Uuid, core: Arc<AgentCore>) -> Self {
        let plan = Arc::new(arc_swap::ArcSwap::new(Arc::new(
            agentik_types::AgentPlan::new(),
        )));
        let mut toolset = Toolset::from_registry_with_tasks(
            core.tool_registry.clone(),
            core.tasks.clone(),
            core.event_tx(),
        );
        // The same Arc must back both the Toolset context and the Context
        // field, or `update_plan` writes and `set_plan` restores would
        // diverge from what `inject_state_notices` reads.
        toolset.set_session_plan(id, Arc::clone(&plan));
        let now = chrono::Utc::now().timestamp_millis();
        let persist_tx = core.persist_tx.get().cloned();
        Self {
            id,
            title: None,
            created_at: now,
            last_active: now,
            messages: Vec::new(),
            summary: None,
            ancestor_summaries: Vec::new(),
            telemetry: ContextTelemetry::default(),
            parent_session_id: None,
            fork_point_message_id: None,
            persist_tx,
            lifecycle: AgentLifecycle::new(),
            toolset,
            token_budget: TokenBudget::default(),
            cancel_token: CancellationToken::new(),
            acp_session: None,
            active_wait_watchers: HashMap::new(),
            resume_delegation_id: None,
            route: None,
            route_seq: 0,
            pending_system_prompt: None,
            plan,
            turn: None,
            core,
        }
    }

    // ── Accessors ──────────────────────────────────────────

    /// Test-only observation seam; production code reads the status through
    /// `Agent::lifecycle_status`. Compiled only under `cfg(test)`.
    #[cfg(test)]
    pub fn lifecycle_status(&self) -> agentik_types::AgentLifecycleStatus {
        *self.lifecycle.status()
    }

    pub fn is_running(&self) -> bool {
        self.lifecycle.is_running()
    }

    /// Transition the lifecycle to `status`, emitting
    /// `AgentEvent::LifecycleChanged` if the status actually changed.
    pub(crate) fn set_lifecycle(&mut self, status: agentik_types::AgentLifecycleStatus) {
        if self.lifecycle.set_status(status) {
            self.core.send_event(AgentEvent::LifecycleChanged(status));
        }
    }

    pub fn set_cancel_token(&mut self, token: CancellationToken) {
        self.cancel_token = token;
    }

    // ── Plan ──────────────────────────────────────────────

    /// Replace the plan contents in place (keeps the `ArcSwap` identity the
    /// Toolset context captured, so the `update_plan` tool observes this
    /// immediately). Used by the restore path when a session rehydrates its
    /// persisted plan.
    pub(crate) fn set_plan(&mut self, plan: agentik_types::AgentPlan) {
        self.plan.store(Arc::new(plan));
    }

    /// Load a snapshot of the session's current plan.
    pub(crate) fn plan_snapshot(&self) -> agentik_types::AgentPlan {
        agentik_types::AgentPlan::clone(&self.plan.load())
    }

    // ── Telemetry ─────────────────────────────────────────

    pub(super) fn persist_telemetry(&self) {
        if let Some(tx) = &self.persist_tx {
            let _ = tx.send(PersistOp::UpdateSessionTelemetry {
                session_id: self.id,
                telemetry: self.telemetry,
            });
        }
    }

    pub(super) fn pause_telemetry(&mut self) {
        if let Some(turn) = self.turn.as_mut() {
            turn.timing.pause();
        }
    }

    /// Settle `turn`'s telemetry into the session totals and return the
    /// turn's delta.
    pub(super) fn finish_telemetry_for(&mut self, turn: &mut Turn) -> TurnTelemetry {
        let (telemetry, elapsed_ms) = turn.settle(&self.telemetry);
        self.telemetry.record_elapsed(elapsed_ms);
        self.last_active = chrono::Utc::now().timestamp_millis();
        self.persist_telemetry();
        telemetry
    }

    // ── Snapshot / persistence ────────────────────────────

    pub fn snapshot(&self) -> AgentSnapshot {
        AgentSnapshot {
            snapshot_id: Uuid::new_v4(),
            ts: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis() as i64,
            agent_id: self.core.id,
            agent_status: *self.lifecycle.status(),
            state: ContextState {
                messages: self.messages.clone(),
                summary: self.summary.clone(),
                ancestor_summaries: self.ancestor_summaries.clone(),
                telemetry: self.telemetry,
            },
            session_id: Some(self.id),
        }
    }

    pub async fn persist_snapshot(&self) {
        let snapshot = self.snapshot();
        if let Some(storage) = &self.core.storage {
            let _ = storage.as_ref().create_snapshot(snapshot).await;
        }
    }

    // ── Pause / Resume ────────────────────────────────────

    /// Pause the session: lifecycle → Idle, persist snapshot, end WAL session.
    pub async fn pause(&mut self) {
        self.pause_telemetry();
        self.set_lifecycle(agentik_types::AgentLifecycleStatus::Idle);
        self.persist_snapshot().await;
        if let Some(storage) = &self.core.storage {
            let _ = storage.end_session(self.id).await;
        }
    }

    /// Resume the session: open WAL session (if not already open), lifecycle → Idle.
    pub async fn resume(&mut self) {
        // Start a WAL session if we don't have persist_tx wired yet.
        if self.persist_tx.is_none() {
            if let Some(tx) = self.core.persist_tx.get() {
                self.persist_tx = Some(tx.clone());
            }
        }
        if let Some(storage) = &self.core.storage {
            let _ = storage.start_session(self.core.id, self.id).await;
            let _ = storage.touch_agent(self.core.id).await;
        }
        self.set_lifecycle(agentik_types::AgentLifecycleStatus::Idle);
        self.last_active = chrono::Utc::now().timestamp_millis();
    }
}

// ─────────────────────────── ContextInfo ───────────────────────────

impl From<&Context> for ContextInfo {
    fn from(s: &Context) -> Self {
        Self {
            id: s.id,
            title: s.title.clone(),
            created_at: s.created_at,
            last_active: s.last_active,
            telemetry: s.telemetry,
            parent_session_id: s.parent_session_id,
            fork_point_message_id: s.fork_point_message_id.clone(),
        }
    }
}

// ── Test support ────────────────────────────────────────────────────

/// Construct a Context with no model / no storage / no events wired.
/// Sufficient for testing `remember` / `add_message` paths in isolation.
#[cfg(test)]
pub(crate) fn make_test_context() -> Context {
    let shared = AgentCore::new_for_tests();
    Context::new_for_tests(shared, agentik_types::AgentPath::root())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two sessions over one shared must never observe each other's plans.
    #[test]
    fn independent_contexts_have_independent_plans() {
        let shared = AgentCore::new_for_tests();
        let mut a = Context::new_for_tests(Arc::clone(&shared), agentik_types::AgentPath::root());
        let b = Context::new_for_tests(shared, agentik_types::AgentPath::root());

        a.set_plan(agentik_types::AgentPlan {
            revision: 1,
            update: agentik_types::PlanUpdate::default(),
        });
        assert_eq!(a.plan_snapshot().revision, 1);
        assert!(
            b.plan_snapshot().is_empty(),
            "session B must not see session A's plan"
        );
    }
}
