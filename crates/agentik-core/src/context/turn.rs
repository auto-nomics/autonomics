//! Per-turn identity, telemetry baseline, and wall-clock timing accounting.

use std::time::Instant;

use agentik_types::{ContextTelemetry, TurnTelemetry};
use uuid::Uuid;

/// One conversation turn — the span from a resting lifecycle state
/// (`Idle` / `Error` / `Cancelled` / `Waiting`) back to a resting one,
/// however many LLM round-trips that takes. A tool call, its results, and
/// the follow-up request are all *within* one turn.
///
/// Owned by [`Context`](super::Context) as `Option<Turn>`: `None` means no
/// turn is open. A `Waiting` pause (background `wait_task`) CLOSES the turn
/// with `TurnExecutionStatus::Pause` — no `Done` is emitted — and the
/// watcher's wake message opens a new turn that re-adopts the paused
/// turn's `delegation_id` (see `Context::resume_delegation_id`).
///
/// Deliberately does **not** own the lifecycle: that describes the agent's
/// state, is consumed far outside this crate (TUI, gateway), and outlives
/// any single turn.
pub(super) struct Turn {
    /// Stable identity, correlated by callers with their delegation request.
    pub(super) id: Uuid,
    /// Parent agent, when this turn was opened by a delegation.
    pub(super) delegation_id: Option<Uuid>,
    /// Context telemetry as of turn start; the turn's reported usage is the
    /// delta against this.
    baseline: ContextTelemetry,
    pub(super) timing: TurnTiming,
}

impl Turn {
    pub(super) fn new(delegation_id: Option<Uuid>, baseline: ContextTelemetry) -> Self {
        Self {
            id: Uuid::new_v4(),
            delegation_id,
            baseline,
            timing: TurnTiming::default(),
        }
    }

    /// Settle the turn's wall-clock accounting and compute its telemetry
    /// delta against `current`.
    ///
    /// Consumes the baseline, so a turn must be settled **once**. Note a
    /// second settle would not return zero — it would re-report the full
    /// totals against the now-empty baseline. Callers therefore take the
    /// turn out of the session before settling it (see
    /// `Context::finish_turn`), which also makes a double close a no-op.
    pub(super) fn settle(&mut self, current: &ContextTelemetry) -> (TurnTelemetry, u64) {
        let elapsed_ms = self.timing.pause();
        let baseline = std::mem::take(&mut self.baseline);
        (
            TurnTelemetry::from_session_delta(current, &baseline, elapsed_ms),
            elapsed_ms,
        )
    }
}

#[derive(Default)]
pub(super) struct TurnTiming {
    active_since: Option<Instant>,
    active_ms: u64,
}

impl TurnTiming {
    pub(super) fn start(&mut self) {
        self.active_since.get_or_insert_with(Instant::now);
    }

    pub(super) fn pause(&mut self) -> u64 {
        if let Some(started) = self.active_since.take() {
            self.active_ms = self
                .active_ms
                .saturating_add(started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64);
        }
        self.active_ms
    }

    pub(super) fn is_active(&self) -> bool {
        self.active_since.is_some()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::context::{AgentCore, Context};

    /// A turn's reported usage is the delta against the baseline captured
    /// when it opened — not the session's lifetime totals.
    #[test]
    fn turn_settles_usage_as_a_delta_from_its_baseline() {
        let mut baseline = ContextTelemetry::default();
        baseline.record_usage(&agentik_types::Usage {
            input_tokens: 1_000,
            output_tokens: 100,
            ..Default::default()
        });

        let mut current = baseline;
        current.record_usage(&agentik_types::Usage {
            input_tokens: 400,
            output_tokens: 50,
            ..Default::default()
        });

        let mut turn = Turn::new(None, baseline);
        let (telemetry, _) = turn.settle(&current);

        assert_eq!(telemetry.input_tokens, 400, "only this turn's usage");
        assert_eq!(telemetry.output_tokens, 50);
    }

    /// `finish_turn` takes the turn out of the session *before* settling
    /// it, so a second close finds `session.turn == None` and does
    /// nothing. This pins that guard: settling the same `Turn` twice would
    /// report the full totals again (the baseline was consumed), so the
    /// take-before-settle ordering is what prevents double counting.
    #[test]
    fn a_taken_turn_cannot_be_settled_twice() {
        let shared = AgentCore::new_for_tests();
        let mut session =
            Context::new_for_tests(Arc::clone(&shared), agentik_types::AgentPath::root());

        session.begin_turn(None);
        let taken = session.turn.take().expect("begin_turn opens one");
        assert!(
            session.turn.is_none(),
            "a taken turn is gone, so the second close is a no-op"
        );

        let mut current = ContextTelemetry::default();
        current.record_usage(&agentik_types::Usage {
            input_tokens: 900,
            output_tokens: 90,
            ..Default::default()
        });
        let mut taken = taken;
        let (first, _) = taken.settle(&current);
        assert_eq!(first.input_tokens, 900);

        // Settling again re-reports everything — the baseline is gone.
        let (second, _) = taken.settle(&current);
        assert_eq!(
            second.input_tokens, 900,
            "why finish_turn must take the turn before settling"
        );
    }

    /// Timing accumulates across pause/resume: a turn that pauses on a
    /// background `wait_task` and later resumes keeps counting total
    /// elapsed wall-clock, not just the final active stretch.
    #[test]
    fn turn_timing_accumulates_across_pause_and_resume() {
        let mut timing = TurnTiming::default();
        timing.start();
        assert!(timing.is_active());

        let first = timing.pause();
        assert!(!timing.is_active(), "pause clears the running clock");

        timing.start();
        let second = timing.pause();

        assert_eq!(
            timing.pause(),
            first.saturating_add(second),
            "total elapsed spans both active stretches"
        );
    }
}
