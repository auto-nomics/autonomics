/// Re-exported so historical `agentik_core::lifecycle::AgentLifecycleStatus`
/// paths keep resolving.
pub use agentik_types::AgentLifecycleStatus;

/// In-memory lifecycle tracker for a [`Context`](crate::Context).
///
/// The status is the single source of truth for the agent's current phase.
/// Every transition should go through [`set_status`](Self::set_status),
/// which records the new status. The caller is responsible for emitting
/// `AgentEvent::LifecycleChanged` alongside the transition (typically via
/// `Context::set_lifecycle`).
pub struct AgentLifecycle {
    status: AgentLifecycleStatus,
}

impl AgentLifecycle {
    pub fn new() -> Self {
        Self {
            status: AgentLifecycleStatus::Idle,
        }
    }

    pub fn status(&self) -> &AgentLifecycleStatus {
        &self.status
    }

    /// Set the lifecycle status to `status`. Returns `true` if the status
    /// actually changed (caller can use this to decide whether to emit an
    /// event).
    pub fn set_status(&mut self, status: AgentLifecycleStatus) -> bool {
        if self.status != status {
            self.status = status;
            true
        } else {
            false
        }
    }

    // ── Convenience predicates ───────────────────────────

    /// Returns `true` when the agent is actively processing — the session
    /// loop should continue iterating.
    pub fn is_running(&self) -> bool {
        self.status.is_active()
    }

}

impl Default for AgentLifecycle {
    fn default() -> Self {
        Self::new()
    }
}
