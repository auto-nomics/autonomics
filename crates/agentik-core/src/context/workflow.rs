//! The session agent loop: turn lifecycle, internal-event application, the
//! core `agent_workflow`, the streaming LLM `request` with retries, and the
//! non-blocking `wait_task` background watchers.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use agentik_sdk::model::sanitize::sanitize_messages;
use agentik_sdk::types::messages::{ContentBlock, Message};
use agentik_sdk::types::tools::ToolUse;
use agentik_sdk::types::{AgentEvent, AnthropicError};
use agentik_types::CompactTrigger;
use futures::StreamExt;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio_util::sync::CancellationToken;
use tracing::{Level, span};
use uuid::Uuid;

use crate::agent::InternalEvent;
use crate::context::ContextProvider;
use crate::error::{AgentError, Result, Retryable};
use crate::model_router::{
    ModelRouter, RequestNeeds, RouteFailure, RouteInfo, RouteRequest, RouteUnavailable,
    SwitchReason, TurnRoute, missing_capability,
};
use crate::prompt::system_prompt_builder;
use crate::supervise::spawn_safe;
use crate::tools::task_runtime::{TaskStatus, TaskStore};
use agentik_sdk::AgentMessageExt;
use agentik_types::{AgentPlan, TurnExecutionStatus};

use super::Context;
use super::turn::Turn;

const MAX_RETRY_BACKOFF_SECS: u64 = 30;

/// What the session loop should do after one [`Context::run_turn`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TurnOutcome {
    /// Tool calls were executed; the agent needs another API round-trip.
    Continue,
    /// The agent went idle or errored — the session is over.
    Finished,
    /// The agent parked on a background `wait_task`. The session loop
    /// exits without emitting `Done`; a watcher injects a message later
    /// that re-enters [`Context::run_context`].
    Paused,
    /// Cancellation was observed during the turn.
    Cancelled,
}

impl Context {
    // ── Turn lifecycle ─────────────────────────────────────

    /// Open a turn, reusing an open turn after a background-task wait.
    ///
    /// # Auguments
    /// * `delegation_id` - ID of parent agent if existed. `None` (e.g. the
    ///   wait_watcher's wake message) falls back to the id stashed by a
    ///   `Pause`-closed turn, keeping the wake turn attributable.
    pub(crate) fn begin_turn(&mut self, delegation_id: Option<Uuid>) {
        // Each user turn selects a group member afresh; the tool loop
        // inside the turn then stays on that member.
        self.route = None;
        let delegation_id = delegation_id.or(self.resume_delegation_id.take());
        let turn = match self.turn.as_mut() {
            // Still inside the turn that a `Waiting` pause interrupted.
            Some(turn) => {
                if delegation_id.is_some() {
                    turn.delegation_id = delegation_id;
                }
                turn
            }
            None => {
                self.telemetry.turn_count += 1;
                self.turn.insert(Turn::new(delegation_id, self.telemetry))
            }
        };
        turn.timing.start();

        self.core.send_event(AgentEvent::TurnStarted {
            turn_id: turn.id,
            delegation_id: turn.delegation_id,
        });
    }

    /// Close the current turn and emit its terminal status.
    pub(crate) fn finish_turn(&mut self, status: TurnExecutionStatus) {
        let Some(mut turn) = self.turn.take() else {
            return;
        };
        let delegation_id = turn.delegation_id;
        let telemetry = self.finish_telemetry_for(&mut turn);
        self.core.send_event(AgentEvent::TurnCompleted {
            turn_id: turn.id,
            delegation_id,
            status,
            telemetry,
        });
    }

    // ── Context loop ──────────────────────────────────────

    /// Run one "session": a sequence of [`Context::run_turn`] iterations
    /// until the agent goes idle, hits an error, or is cancelled.
    ///
    /// This is the **session** level of the `agent -> session -> turn`
    /// hierarchy. It owns one-time setup (toolset cancel wiring, opening
    /// the WAL session) and the loop itself; the per-iteration work lives
    /// in [`Context::run_turn`], which owns the turn lifecycle.
    pub(crate) async fn run_context(
        &mut self,
        internal_event_tx: &UnboundedSender<InternalEvent>,
        rx: &mut UnboundedReceiver<InternalEvent>,
        delegation_id: Option<Uuid>,
    ) {
        self.begin_turn(delegation_id);
        self.set_lifecycle(agentik_types::AgentLifecycleStatus::Requesting);

        // Ensure the toolset is wired to the current cancel token so that
        // Ctrl+C interrupts running tools. ResetCancelToken updates this
        // on subsequent turns, but the first turn needs it set here.
        self.toolset.set_cancel_token(self.cancel_token.clone());

        // Ensure WAL session is open.
        if self.persist_tx.is_none() {
            if let Some(tx) = self.core.persist_tx.get() {
                self.persist_tx = Some(tx.clone());
            }
        }
        if let Some(storage) = &self.core.storage {
            let _ = storage.start_session(self.core.id, self.id).await;
            let _ = storage.touch_agent(self.core.id).await;
        }

        let mut was_cancelled = false;

        loop {
            match self.run_turn(internal_event_tx, rx).await {
                TurnOutcome::Continue => {}
                TurnOutcome::Cancelled => {
                    was_cancelled = true;
                    break;
                }
                TurnOutcome::Finished => break,
                TurnOutcome::Paused => {
                    // Resting on a background task. This *is* the end of
                    // the turn: the agent is no longer moving, and the
                    // watcher will inject a message that opens a new turn.
                    // No `Done` — the turn is parked, not terminal. The
                    // delegation id rides along to the wake turn so
                    // observers can attribute it.
                    self.resume_delegation_id =
                        self.turn.as_ref().and_then(|turn| turn.delegation_id);
                    self.finish_turn(TurnExecutionStatus::Pause);
                    break;
                }
            }
        }

        // Post-loop cleanup.
        if was_cancelled {
            self.set_lifecycle(agentik_types::AgentLifecycleStatus::Cancelled);
            self.persist_snapshot().await;
            let _ = self.remember(Message::injected(
                "[interrupted] The user interrupted the previous turn on purpose. \
                 Any tool calls may have been partially executed. \
                 Background tasks may still be running.",
            ));
            self.core.send_event(AgentEvent::TurnAborted);
            self.finish_turn(TurnExecutionStatus::Interrupted);
            // Terminal turn — close it with `Done` like every other
            // terminal outcome (the delegation reply path keys on Done).
            self.core.send_event(AgentEvent::Done);
        } else if self.lifecycle.is_running() {
            self.set_lifecycle(agentik_types::AgentLifecycleStatus::Idle);
        }
    }

    /// Drive one iteration of the agent loop — drain queued events, run a
    /// single [`Context::agent_workflow`] step, then drain control events —
    /// and report what the session loop should do next.
    ///
    /// A **turn** is the whole span from a resting lifecycle state
    /// (`Idle` / `Error` / `Cancelled` / `Waiting`) back to a resting one,
    /// however many iterations that takes: tool call → results → follow-up
    /// request are all *within* one turn. The turn lifecycle
    /// ([`Context::begin_turn`] / [`Context::finish_turn`]) therefore
    /// brackets the whole loop in [`Context::run_context`], not each
    /// iteration. Closing a turn per iteration would make every tool round
    /// look like a completed turn to observers such as the headless
    /// runner, which terminates the whole run on the first
    /// `TurnCompleted(Completed)`.
    async fn run_turn(
        &mut self,
        internal_event_tx: &UnboundedSender<InternalEvent>,
        rx: &mut UnboundedReceiver<InternalEvent>,
    ) -> TurnOutcome {
        // Set when a pre-work drain hit a terminal control event. The
        // original loop still ran one `agent_workflow` iteration after it,
        // so this flag only gates the trailing control drain.
        let mut terminal_during_drain = false;

        // Cancellation observed before any work.
        if self.cancel_token.is_cancelled() {
            return TurnOutcome::Cancelled;
        }

        // The wake-up message is already in the context. Include any
        // additional messages injected by this drain in the same ACP prompt.
        let prompt_start = self.messages.len().saturating_sub(1);
        // Drain queued events (bg-task notices, etc.)
        while let Ok(event) = rx.try_recv() {
            if !self.apply_internal_event(event).await {
                // Terminal control event. Note the original loop only broke
                // out of *this* drain — `agent_workflow` still ran once
                // below. Preserve that: the event handlers that return
                // false (Done/Shutdown) have already set the lifecycle and
                // closed the turn themselves.
                terminal_during_drain = true;
                break;
            }
        }

        // A drained `ResetCancelToken` cancelled this turn: stop before
        // doing more work. The turn started from a resting lifecycle, so
        // `Cancelled` here can only have been set by the drain above.
        if *self.lifecycle.status() == agentik_types::AgentLifecycleStatus::Cancelled {
            return TurnOutcome::Cancelled;
        }

        let result = if let Some(model) = self.core.model.load_full()
            && model.is_acp()
            && self.core.router.load().is_none()
        {
            if terminal_during_drain {
                return TurnOutcome::Finished;
            }
            self.run_acp_turn(model.model_spec(), prompt_start).await
        } else {
            self.acp_session = None;
            self.agent_workflow(internal_event_tx).await
        };
        let session_done = match result {
            Ok(()) => {
                // After agent_workflow, if the lifecycle is still
                // "running" it means tool calls were executed and the
                // agent needs another API round. Only stop when the
                // lifecycle has transitioned away from running (e.g.
                // Idle via self.stop(), Error, or Waiting).
                if !self.lifecycle.is_running() {
                    // Don't emit `Done` when waiting for background
                    // tasks — the turn isn't complete, just paused.
                    // The watcher will inject a message to resume.
                    if *self.lifecycle.status() != agentik_types::AgentLifecycleStatus::Waiting {
                        self.finish_turn(TurnExecutionStatus::Completed);
                        self.core.send_event(AgentEvent::Done);
                    }
                    true
                } else {
                    false
                }
            }
            Err(e) => {
                if self.cancel_token.is_cancelled() {
                    return TurnOutcome::Cancelled;
                }
                tracing::error!(
                    error = %e,
                    error_chain = ?e,
                    "workflow failed"
                );
                self.core.send_event(AgentEvent::Error(format!("{e}")));
                self.persist_snapshot().await;
                self.set_lifecycle(agentik_types::AgentLifecycleStatus::Error);
                self.finish_turn(TurnExecutionStatus::Failed);
                // Terminal turn — `Done` closes it for observers (the
                // delegation reply path keys on Done, not TurnCompleted).
                self.core.send_event(AgentEvent::Done);
                true
            }
        };

        if session_done {
            // Parking on a background task reaches a resting lifecycle
            // (`Waiting`), so by the turn definition this turn *is* over —
            // the caller closes it and the watcher's message opens a new one.
            return if *self.lifecycle.status() == agentik_types::AgentLifecycleStatus::Waiting {
                TurnOutcome::Paused
            } else {
                TurnOutcome::Finished
            };
        }

        if terminal_during_drain {
            self.finish_turn(TurnExecutionStatus::Completed);
            self.core.send_event(AgentEvent::Done);
            return TurnOutcome::Finished;
        }

        // Drain control/notification events that arrived during this turn.
        let mut terminal = false;
        let mut control_pending = false;
        while let Ok(event) = rx.try_recv() {
            if matches!(event, InternalEvent::ListContexts | InternalEvent::Shutdown) {
                // Re-queue for the outer Agent::run() loop.
                let _ = internal_event_tx.send(event);
                control_pending = true;
                break;
            }
            if !self.apply_internal_event(event).await {
                terminal = true;
                break;
            }
        }
        if control_pending {
            self.pause_telemetry();
            self.stop();
            self.finish_turn(TurnExecutionStatus::Completed);
            self.core.send_event(AgentEvent::Done);
            return TurnOutcome::Finished;
        }
        if terminal {
            self.finish_turn(TurnExecutionStatus::Completed);
            self.core.send_event(AgentEvent::Done);
            return TurnOutcome::Finished;
        }
        if *self.lifecycle.status() == agentik_types::AgentLifecycleStatus::Cancelled {
            // A drained `ResetCancelToken` cancelled this turn (e.g. while
            // a tool was running). Swapping the token already erased
            // `is_cancelled()`, so route on the lifecycle instead and let
            // the post-loop path close the turn.
            return TurnOutcome::Cancelled;
        }
        // The agent is still moving (tool calls ran; it needs another API
        // round). The turn stays open — the loop continues inside it.
        TurnOutcome::Continue
    }

    // ── Apply internal events ─────────────────────────────

    /// Apply a single [`InternalEvent`] against session state.
    ///
    /// Returns `true` for events that represent new work; `false` for
    /// terminal control signals.
    pub(crate) async fn apply_internal_event(&mut self, event: InternalEvent) -> bool {
        match event {
            InternalEvent::MessageInject {
                content,
                origin,
                delegation_id,
            } => {
                if let (Some(id), Some(turn)) = (delegation_id, self.turn.as_mut()) {
                    turn.delegation_id = Some(id);
                }
                let _ = self.inject_message(content, origin);
                true
            }
            // Handled inline by the agent loop before reaching session
            // state; arriving here means no owning turn consumed it.
            InternalEvent::ExternalJobCompleted { .. } => true,
            InternalEvent::Compact => {
                self.do_manual_compact().await;
                // Compact doesn't start a new LLM turn by itself — the
                // caller (TUI / command) can inject a follow-up message
                // if it wants the agent to resume work. Return true so the
                // agent's run() loop continues listening for events.
                true
            }
            InternalEvent::BgTaskComplete { id: _, seq } => {
                // If a wait_task watcher is active for this task, suppress the
                // generic "has completed" notification — the watcher will
                // inject a more detailed message with the actual result.
                if self.active_wait_watchers.contains_key(&seq) {
                    tracing::debug!(
                        seq,
                        "suppressing BgTaskComplete notification — wait_watcher is active"
                    );
                    // Still emit the UI event so the task panel updates.
                    if let Some((_, ok)) = self.toolset.task_brief(seq).await {
                        self.core
                            .send_event(AgentEvent::ToolBackgroundComplete { seq, ok });
                    }
                    return true;
                }
                if let Some((name, ok)) = self.toolset.task_brief(seq).await {
                    self.core
                        .send_event(AgentEvent::ToolBackgroundComplete { seq, ok });
                    let status = if ok { "completed" } else { "failed" };
                    let details = if ok { "output" } else { "error details" };
                    let note = format!(
                        "Background task '{name}' (#{seq}) has {status}. Use `view_task_results` with task={seq} to view the {details}."
                    );
                    let _ = self.remember(Message::injected(note));
                }
                true
            }
            InternalEvent::Shutdown => {
                self.finish_turn(TurnExecutionStatus::Interrupted);
                self.set_lifecycle(agentik_types::AgentLifecycleStatus::Idle);
                false
            }
            InternalEvent::Done => {
                self.finish_turn(TurnExecutionStatus::Completed);
                self.stop();
                false
            }
            InternalEvent::ResetCancelToken(token) => {
                // If we were Waiting, the cancel interrupted the wait —
                // transition to Cancelled so the agent is ready for new work.
                // Background watchers have a child token tied to the old
                // (now-cancelled) token. Retire them FIRST so their cancel
                // branch exits silently instead of injecting a wake-up —
                // this handler closes the parked turn itself below.
                for (_, (_, retired)) in self.active_wait_watchers.drain() {
                    retired.store(true, std::sync::atomic::Ordering::SeqCst);
                }
                if *self.lifecycle.status() == agentik_types::AgentLifecycleStatus::Waiting {
                    // The session loop is parked; it will not emit the
                    // terminal events itself. Close the turn here, with
                    // the same TurnAborted → Interrupted → Done sequence
                    // the post-loop cancel path produces.
                    self.set_lifecycle(agentik_types::AgentLifecycleStatus::Cancelled);
                    self.core.send_event(AgentEvent::TurnAborted);
                    self.finish_turn(TurnExecutionStatus::Interrupted);
                    self.core.send_event(AgentEvent::Done);
                } else {
                    // An ACTIVE turn (model stream or tool execution) was
                    // interrupted. Only mark the lifecycle: the turn loop
                    // observes it after its drains and reports
                    // `TurnOutcome::Cancelled`, so the post-loop path
                    // closes the turn exactly once. Closing the turn here
                    // (as this branch once did) left the loop running with
                    // the fresh, uncancelled token — the interrupted
                    // tool's error result was fed back to the model and
                    // the agent kept executing the turn.
                    self.set_lifecycle(agentik_types::AgentLifecycleStatus::Cancelled);
                }
                self.cancel_token = token.clone();
                self.toolset.cancel_all_tasks().await;
                // Wire the fresh cancel token into the toolset so that
                // Ctrl+C also interrupts running tool tasks.
                self.toolset.set_cancel_token(token);
                true
            }
            // Context management events are handled by Agent, never reach
            // a Context. Return true (no-op) defensively.
            InternalEvent::ListContexts => true,
        }
    }

    // ── Core agent workflow ───────────────────────────────

    pub(super) async fn agent_workflow(
        &mut self,
        internal_event_tx: &UnboundedSender<InternalEvent>,
    ) -> Result<()> {
        if let Some(provider) = &self.core.context_provider
            && let Some(text) = provider.poll().await
        {
            self.remember(Message::injected(text))?;
        }

        self.set_lifecycle(agentik_types::AgentLifecycleStatus::Requesting);
        self.core.send_event(AgentEvent::Requesting);
        let response_message = self.request_with_retries().await?;

        let last_usage = response_message.usage.clone().unwrap_or_default();
        self.telemetry.record_usage(&last_usage);
        self.last_active = chrono::Utc::now().timestamp_millis();
        self.persist_telemetry();

        for block in &response_message.content {
            match block {
                ContentBlock::Thinking { thinking, .. } if !thinking.is_empty() => {
                    self.core.send_event(AgentEvent::Thinking(thinking.clone()));
                }
                ContentBlock::Text { text } if !text.is_empty() => {
                    self.core.send_event(AgentEvent::LlmResponse(text.clone()));
                }
                _ => {}
            }
        }

        self.token_budget.record_api_usage(&last_usage);

        self.remember(response_message.clone())?;
        self.token_budget.add_pending_message(&response_message);

        if response_message.stop_reason == Some(agentik_types::StopReason::MaxTokens) {
            // A truncated answer is not a completed turn, even if it contains
            // some text or an earlier complete tool block. Preserve the evidence
            // and fail explicitly instead of silently stopping or executing a prefix.
            return Err(AgentError::ModelOutputTruncated);
        }

        let toolcalls = self.extract_toolcalls(&response_message);
        let text_response = &response_message.text_response();

        if toolcalls.is_empty() && !text_response.is_empty() {
            // Avoid empty response trigger
            // turn termination.
            self.stop();
            return Ok(());
        }

        self.telemetry
            .record_tool_use(toolcalls.len().try_into().unwrap_or(u64::MAX));
        self.last_active = chrono::Utc::now().timestamp_millis();
        self.persist_telemetry();

        for tc in &toolcalls {
            self.core.send_event(AgentEvent::ToolCall {
                name: tc.name.clone(),
                input: tc.input.clone(),
            });
        }

        let has_wait_task = toolcalls.iter().any(|tc| tc.name == "wait_task");
        if has_wait_task {
            self.set_lifecycle(agentik_types::AgentLifecycleStatus::Waiting);
        } else {
            self.set_lifecycle(agentik_types::AgentLifecycleStatus::ToolRunning);
        }

        let tool_results = self
            .toolset
            .execute_model(&toolcalls, Some(internal_event_tx.clone()))
            .await?;
        let failed_tool_results = tool_results
            .iter()
            .filter(|result| result.is_error.unwrap_or(false))
            .count()
            .try_into()
            .unwrap_or(u64::MAX);
        self.telemetry.record_tool_results(
            tool_results.len().try_into().unwrap_or(u64::MAX),
            failed_tool_results,
        );
        self.last_active = chrono::Utc::now().timestamp_millis();
        self.persist_telemetry();

        // ── Non-blocking wait_task: detect "waiting" results ──
        //
        // The `wait_task` tool now returns immediately with `status: "waiting"`
        // when the target task is still running (instead of blocking). Here we
        // detect those results, spawn background watchers, and keep the
        // lifecycle as `Waiting` so the session loop exits — just like going
        // `Idle`. When a watcher fires, it injects a message that re-enters
        // `run_context`.
        let mut registered_waits = false;
        for tr in &tool_results {
            // Match the result back to its toolcall to see if it was wait_task.
            let is_wait_task = toolcalls
                .iter()
                .find(|tc| tc.id == tr.tool_use_id)
                .is_some_and(|tc| tc.name == "wait_task");
            if !is_wait_task {
                continue;
            }
            // Check the result content for the "waiting" sentinel.
            let content = tr.text_content();
            if content.contains("\"status\":\"waiting\"")
                || content.contains("\"status\": \"waiting\"")
            {
                // Extract task number and timeout from the wait_task input.
                let tc = toolcalls
                    .iter()
                    .find(|tc| tc.id == tr.tool_use_id)
                    .expect("matched above");
                let task_seq = tc.input.get("task").and_then(flexible_u64).unwrap_or(0);
                let timeout_secs = tc
                    .input
                    .get("timeout_seconds")
                    .and_then(flexible_u64)
                    .unwrap_or(600)
                    .max(300); // floor: 别让模型传小值反复空醒烧 turn

                // Retire any existing watcher for this task before spawning
                // a new one. Retiring (flag BEFORE cancel) tells the old
                // watcher this is a replacement, not a user interrupt — it
                // exits silently instead of injecting a wake message.
                if let Some((old, retired)) = self.active_wait_watchers.remove(&task_seq) {
                    retired.store(true, Ordering::SeqCst);
                    old.cancel();
                    tracing::debug!(task_seq, "retired previous watcher before spawning new one");
                }

                // Spawn a background watcher that will inject a message when
                // the task completes or the timeout expires. On a USER
                // cancel (Ctrl+C while Waiting) it injects a wake-up so the
                // session loop re-enters, observes the cancelled token, and
                // closes the turn as Interrupted (+ Done) — without the
                // wake, a delegated turn would park forever.
                let tasks = self.core.tasks.clone();
                let tx = internal_event_tx.clone();
                let cancel = self.cancel_token.child_token();
                let retired = Arc::new(AtomicBool::new(false));
                self.active_wait_watchers
                    .insert(task_seq, (cancel.clone(), Arc::clone(&retired)));
                crate::supervise::spawn_safe(
                    &tokio::runtime::Handle::current(),
                    "wait_watcher",
                    Self::wait_watcher(tasks, task_seq, timeout_secs, tx, cancel, retired),
                );
                registered_waits = true;
                tracing::info!(
                    task_seq,
                    timeout_secs,
                    "registered background watcher for wait_task"
                );
            }
        }

        if registered_waits {
            self.pause_telemetry();
            // Keep lifecycle as `Waiting` — the session loop will exit.
            // The watcher(s) will inject messages to re-enter run_context.
            // Emit tool results so the UI shows the "waiting" status.
            for tr in &tool_results {
                self.core.send_event(AgentEvent::ToolResult {
                    ok: !tr.is_error.unwrap_or_default(),
                    content: tr.text_content(),
                });
            }
            for tr in &tool_results {
                let msg = Message::tool_result(
                    tr.tool_use_id.clone(),
                    tr.text_content(),
                    tr.is_error.unwrap_or_default(),
                );
                self.remember(msg.clone())?;
                self.token_budget.add_pending_message(&msg);
            }
            // Images returned by tools are flattened away by the text-only
            // tool_result messages above; re-attach them for vision models.
            self.remember_tool_result_images(&tool_results, &toolcalls)?;
            // Skip compaction — there's no immediate next LLM call.
            return Ok(());
        }

        self.set_lifecycle(agentik_types::AgentLifecycleStatus::Requesting);

        for tr in &tool_results {
            self.core.send_event(AgentEvent::ToolResult {
                ok: !tr.is_error.unwrap_or_default(),
                content: tr.text_content(),
            });
        }

        for tr in &tool_results {
            let msg = Message::tool_result(
                tr.tool_use_id.clone(),
                tr.text_content(),
                tr.is_error.unwrap_or_default(),
            );
            self.remember(msg.clone())?;
            self.token_budget.add_pending_message(&msg);
        }
        // Images returned by tools are flattened away by the text-only
        // tool_result messages above; re-attach them for vision models.
        self.remember_tool_result_images(&tool_results, &toolcalls)?;

        // ── Mid-turn compaction check (ported from Codex) ──
        //
        // After executing tools, the model will need a follow-up call to
        // process the results. If the context has grown past the auto-compact
        // threshold, compact *now* to prevent an overflow on the next request.
        if !toolcalls.is_empty() {
            // Size the window by the member this turn runs on, not the
            // slot's placeholder: a group's members may differ.
            let model = self.effective_model()?;
            let context_length = model.model_info.context_length;
            let conversation_msgs = self.render_context()?;
            if self
                .token_budget
                .should_compact(&conversation_msgs, context_length)
            {
                let used_pct = self
                    .token_budget
                    .context_fill_pct(&conversation_msgs, context_length);
                tracing::debug!(
                    context_length,
                    current_total = self.token_budget.current_total(),
                    "mid-turn context pressure detected, compacting before next iteration"
                );
                self.compact(
                    model.as_ref(),
                    CompactTrigger::MidTurn { used_pct },
                    agentik_types::AgentLifecycleStatus::Requesting,
                )
                .await?;
            }
        }

        Ok(())
    }

    /// Retry retryable API failures without replaying tool side effects.
    ///
    /// The retry boundary is intentionally inside the workflow's model-request
    /// phase. Retrying the whole workflow after a later failure could execute
    /// tools twice, while retrying here only repeats the LLM request.
    /// Each attempt rebuilds fresh state inside `request`.
    ///
    /// With a strategy-group router installed the same loop does failover:
    /// a recoverable failure moves the request to a member not yet tried in
    /// this inference, and every upstream attempt — on any member — draws
    /// from the one `max_retries` budget.
    async fn request_with_retries(&mut self) -> Result<Message> {
        let max_retries: u32 = self.core.config.max_retries.try_into().unwrap_or(u32::MAX);
        let mut attempts_used = 0u32;
        let router_slot = self.core.router.load_full();
        // `&dyn` borrowed from the snapshot taken above.
        let router: Option<&dyn ModelRouter> = router_slot
            .as_ref()
            .map(|handle| &**handle as &dyn ModelRouter);
        let mut tried: Vec<String> = Vec::new();

        loop {
            let model = if let Some(router) = router {
                match self.select_route(router, &tried).await {
                    Ok(model) => model,
                    Err(unavailable) => {
                        // Every eligible member is cooling down. Waiting can
                        // only help while the budget lasts and a cooldown is
                        // what blocks us.
                        let Some(wait) = unavailable.earliest_retry else {
                            return Err(AgentError::MissingConfig(unavailable.message));
                        };
                        if attempts_used >= max_retries {
                            return Err(AgentError::MissingConfig(format!(
                                "{} ({} of {} attempts used)",
                                unavailable.message, attempts_used, max_retries
                            )));
                        }
                        tracing::warn!(
                            group = %self.route_group_label(),
                            wait_secs = wait.as_secs(),
                            "all group members are cooling down; waiting"
                        );
                        self.core.send_event(AgentEvent::RetryableError {
                            message: unavailable.message,
                            attempt: attempts_used,
                            max_retries,
                        });
                        self.wait_out_backoff(
                            Duration::from_secs(MAX_RETRY_BACKOFF_SECS).min(wait),
                        )
                        .await?;
                        // A new round over the same members.
                        tried.clear();
                        self.set_lifecycle(agentik_types::AgentLifecycleStatus::Requesting);
                        continue;
                    }
                }
            } else {
                self.effective_model()?
            };
            let member = self.route.as_ref().map(|route| route.member.clone());

            match self.request(&model).await {
                Ok(response) => return Ok(response),
                Err(e) if attempts_used < max_retries && is_retryable_api_request(&e) => {
                    attempts_used += 1;
                    self.core.send_event(AgentEvent::RetryableError {
                        message: match &member {
                            // Name the member: the next one may answer.
                            Some(member) => format!("{member}: {e}"),
                            None => format!("{e}"),
                        },
                        attempt: attempts_used,
                        max_retries,
                    });

                    if let (Some(router), Some(member)) = (router, member.as_deref()) {
                        // Cooling the member is the router's call (it may be
                        // shared with other agents); this inference must not
                        // pick it again regardless.
                        if let AgentError::ApiRequestError(api) = &e {
                            router.report_failure(&RouteFailure::of(member, api)).await;
                        }
                        tried.push(member.to_string());
                        self.set_lifecycle(agentik_types::AgentLifecycleStatus::Requesting);
                        continue;
                    }

                    let backoff_secs = 1u64
                        .checked_shl((attempts_used - 1).min(u32::BITS - 1))
                        .unwrap_or(u64::MAX)
                        .min(MAX_RETRY_BACKOFF_SECS);
                    tracing::warn!(
                        error = %e,
                        attempt = attempts_used,
                        max_retries,
                        backoff_secs,
                        "retrying retryable API request error"
                    );
                    self.wait_out_backoff(Duration::from_secs(backoff_secs))
                        .await?;
                    self.set_lifecycle(agentik_types::AgentLifecycleStatus::Requesting);
                }
                Err(e) => return Err(e),
            }
        }
    }

    /// Block for `wait`, unless the user cancels first.
    async fn wait_out_backoff(&mut self, wait: Duration) -> Result<()> {
        tokio::select! {
            biased;
            _ = self.cancel_token.cancelled() => Err(AgentError::Cancelled),
            _ = tokio::time::sleep(wait) => Ok(()),
        }
    }

    fn route_group_label(&self) -> String {
        self.route
            .as_ref()
            .map(|route| route.group_name.clone())
            .unwrap_or_default()
    }

    /// What the next request will ask of the model.
    fn request_needs(&self) -> RequestNeeds {
        RequestNeeds {
            tool_count: self.toolset.model_tools().len(),
            image_count: self
                .messages
                .iter()
                .map(|message| {
                    message
                        .content
                        .iter()
                        .filter(|block| matches!(block, ContentBlock::Image { .. }))
                        .count()
                })
                .sum(),
            input_tokens: self.token_budget.current_total(),
        }
    }

    /// The member for the next attempt of this inference.
    ///
    /// The turn's member is reused without asking the router as long as
    /// nothing failed and it still qualifies for the request — so a tool
    /// loop stays on one member and costs one selection per turn. New
    /// input that raises the requirements (an image arrives, the context
    /// outgrows the window) re-checks here and moves the turn if needed.
    async fn select_route(
        &mut self,
        router: &dyn ModelRouter,
        tried: &[String],
    ) -> std::result::Result<Arc<agentik_sdk::model::Model>, RouteUnavailable> {
        let needs = self.request_needs();
        let ineligible = self.route.as_ref().and_then(|route| {
            missing_capability(&route.model, &needs)
                .map(|requirement| (requirement, route.member.clone()))
        });
        if tried.is_empty() && ineligible.is_none() {
            // Invariant: `route` is set whenever `ineligible` is `None`.
            if let Some(route) = &self.route {
                return Ok(Arc::clone(&route.model));
            }
        }

        let decision = router
            .select(RouteRequest {
                needs,
                sticky: ineligible.as_ref().map(|(_, member)| member.as_str()),
                tried,
            })
            .await?;
        let reason = SwitchReason::for_request(
            self.route.is_some(),
            !tried.is_empty(),
            ineligible.as_ref().map(|(requirement, _)| *requirement),
        );
        let attempt = tried.len() as u32 + 1;
        self.route_seq += 1;
        let info = &decision.model.model_info;
        self.core.route.store(Some(Arc::new(RouteInfo {
            group_id: decision.group_id,
            group_name: decision.group_name.clone(),
            member: decision.member.clone(),
            reason: reason.detail(),
            attempt,
            seq: self.route_seq,
            context_length: info.context_length,
            supports_thinking: info.supports_thinking,
            thinking_required: info.thinking_required,
            thinking_enabled: info.thinking_enabled,
        })));
        tracing::info!(
            group = %decision.group_name,
            member = %decision.member,
            reason = %reason,
            attempt,
            "strategy group routed the request"
        );
        self.route = Some(TurnRoute {
            group_name: decision.group_name,
            member: decision.member,
            model: Arc::new(decision.model),
        });
        Ok(Arc::clone(
            &self.route.as_ref().expect("route was just set").model,
        ))
    }

    /// The agent's current model with the per-agent runtime settings
    /// layered on: when a reasoning-effort override is configured, a
    /// stamped clone is returned so the request carries the agent's
    /// chosen effort (next request picks it up — the hot-reload
    /// semantics of the runtime-config cell).
    pub(super) fn effective_model(&self) -> Result<Arc<agentik_sdk::model::Model>> {
        // A turn pinned to a group member runs on that member, not on the
        // slot's placeholder.
        let model =
            match self.route.as_ref() {
                Some(route) => Arc::clone(&route.model),
                None => self.core.model.load_full().ok_or_else(|| {
                    AgentError::MissingConfig("no active model configured".into())
                })?,
            };
        let effort = self
            .core
            .memory
            .as_ref()
            .and_then(|memory| memory.runtime_config().reasoning_effort);
        Ok(match effort {
            Some(effort) => Arc::new(model.as_ref().clone().with_reasoning_effort(effort)),
            None => model,
        })
    }

    /// One attempt of one inference, on `model`.
    async fn request(&mut self, model: &Arc<agentik_sdk::model::Model>) -> Result<Message> {
        let span = span!(Level::TRACE, "API Request");
        let _enter = span.enter();

        let conversation_msgs = self.render_context()?;
        if self
            .token_budget
            .should_compact(&conversation_msgs, model.model_info.context_length)
        {
            let used_pct = self
                .token_budget
                .context_fill_pct(&conversation_msgs, model.model_info.context_length);
            tracing::debug!(
                context_length = model.model_info.context_length,
                current_total = self.token_budget.current_total(),
                "pre-request context pressure detected (≥90% of context window), compacting"
            );
            let compacted = self
                .compact(
                    model.as_ref(),
                    CompactTrigger::PreRequest { used_pct },
                    agentik_types::AgentLifecycleStatus::Requesting,
                )
                .await?;
            if !compacted {
                tracing::warn!(
                    "context pressure detected but nothing to compact; \
                     proceeding with request (current segment may overflow)"
                );
            }
        }

        let all_tools = self.toolset.model_tools();

        // Repair any Anthropic-invariant violations before sending and
        // persist the repaired shape so future turns don't re-patch.
        self.sanitize_and_persist();
        // sanitize_and_persist may have modified self.messages (dedup,
        // coalesce, adjacency repair). Rebuild context from the
        // repaired messages so the API receives the clean shape.
        let built_context = self.build_context().await?;

        // Final defensive sanitize on the actual context (without
        // system prompt — it's stored separately now, so there's no
        // same-role coalescing risk).
        let context = sanitize_messages(built_context);

        // Race the initial HTTP request against cancellation so that
        // Ctrl+C interrupts even before the first stream event arrives.
        // System prompt is passed via params.system (top-level field),
        // NOT mixed into messages — avoids same-role coalescing.
        let system = self.pending_system_prompt.take();
        // Whether this inference has published anything downstream. Once it
        // has, a broken stream ends the request: retrying would append a
        // second answer after fragments every observer already rendered.
        let mut published = false;
        let mut stream_error: Option<AnthropicError> = None;
        let mut stream = tokio::select! {
            r = model.request_stream_with_system(context, &all_tools, system) => r?,
            _ = self.cancel_token.cancelled() => {
                tracing::info!("LLM request cancelled before stream started");
                return Err(crate::error::AgentError::Cancelled);
            }
        };

        loop {
            // Race the next stream event against cancellation so that
            // Ctrl+C interrupts an in-flight LLM stream immediately.
            let event = tokio::select! {
                ev = stream.next() => match ev {
                    Some(ev) => ev,
                    None => break,
                },
                _ = self.cancel_token.cancelled() => {
                    tracing::info!("LLM stream cancelled by user");
                    stream.abort();
                    return Err(crate::error::AgentError::Cancelled);
                }
            };

            let stream_event = match event {
                Ok(e) => e,
                Err(e) => match &e {
                    AnthropicError::StreamError(msg) if msg.starts_with("Stream lagged:") => {
                        tracing::debug!("skipping lagged event: {e}");
                        continue;
                    }
                    _ => {
                        tracing::warn!("stream event error: {e}; breaking stream loop");
                        stream_error = Some(e);
                        break;
                    }
                },
            };

            for agent_event in AgentEvent::events_from_stream_event(&stream_event) {
                // Any content block start or delta — text, reasoning, or a
                // tool-call fragment — counts as published.
                if matches!(
                    agent_event,
                    AgentEvent::ContentBlockStart { .. }
                        | AgentEvent::TextDelta(_)
                        | AgentEvent::ThinkingDelta(_)
                ) {
                    published = true;
                }
                if matches!(
                    agent_event,
                    AgentEvent::TextDelta(_) | AgentEvent::ThinkingDelta(_)
                ) {
                    self.set_lifecycle(agentik_types::AgentLifecycleStatus::Streaming);
                }
                self.core.send_event(agent_event);
            }
        }
        tracing::info!("stream loop exited, awaiting final_message");

        let final_message =
            tokio::time::timeout(std::time::Duration::from_secs(5), stream.final_message()).await;
        let response = match final_message {
            Ok(Ok(response)) => response,
            // Nothing was published: the attempt is indistinguishable from
            // one that never started, so the error is retryable as before.
            outcome if !published => {
                return Err(match outcome {
                    Err(e) => AgentError::WorkflowFailed {
                        iteration: 0,
                        error: Box::new(AgentError::MissingConfig(format!(
                            "final_message() timed out: {e}"
                        ))),
                    },
                    Ok(Err(e)) => AgentError::ApiRequestError(e),
                    // Unreachable here: the first arm returned that value.
                    Ok(Ok(_)) => unreachable!("a finished message is the success arm"),
                });
            }
            // The stream broke (or stalled) after publishing.
            outcome => {
                return Err(AgentError::StreamInterrupted {
                    reason: stream_error
                        .map(|e| e.to_string())
                        .or_else(|| match outcome {
                            Ok(Err(e)) => Some(e.to_string()),
                            _ => None,
                        })
                        .unwrap_or_else(|| {
                            "the stream did not finish within 5s of its last event".to_string()
                        }),
                });
            }
        };

        tracing::debug!(summary = response.log_summary(), "LLM response");

        Ok(response)
    }

    fn extract_toolcalls(&self, message: &Message) -> Vec<ToolUse> {
        message
            .content
            .iter()
            .filter_map(|c| {
                if let ContentBlock::ToolUse { id, name, input } = c {
                    Some(ToolUse {
                        id: id.clone(),
                        name: name.clone(),
                        input: input.clone(),
                    })
                } else {
                    None
                }
            })
            .collect()
    }

    // ── Wait-task watcher ─────────────────────────────────

    /// Background watcher for a non-blocking `wait_task`.
    ///
    /// Spawns as a fire-and-forget task when the agent calls `wait_task` on a
    /// still-running background task. It monitors the task's status via the
    /// watch channel, racing completion against a timeout. When either fires,
    /// it injects a [`InternalEvent::MessageInject`] to wake the agent.
    ///
    /// The agent's session loop has already exited (lifecycle = `Waiting`),
    /// so the injected message re-enters `run_context` and the LLM receives
    /// the result as a new user message.
    ///
    /// On cancellation the behavior depends on `retired`: a RETIRED watcher
    /// (replaced by a newer `wait_task` on the same task) exits silently;
    /// a USER cancellation injects a wake-up so the session loop re-enters,
    /// observes the cancelled token, and closes the turn as Interrupted.
    async fn wait_watcher(
        tasks: Arc<tokio::sync::RwLock<TaskStore>>,
        task_seq: u64,
        timeout_secs: u64,
        tx: tokio::sync::mpsc::UnboundedSender<InternalEvent>,
        cancel: CancellationToken,
        retired: Arc<AtomicBool>,
    ) {
        use std::time::Duration;

        // Clone the status watch receiver while holding the read lock briefly.
        let status_rx = {
            let tasks = tasks.read().await;
            match tasks.find_by_seq(task_seq) {
                Some(task) if matches!(task.status(), TaskStatus::Running) => {
                    Some(task.status_receiver_clone())
                }
                _ => None, // Already completed or not found — handle below.
            }
        };

        // If the task already finished (race), inject immediately.
        let Some(mut status_rx) = status_rx else {
            // Read the result if available.
            let message = {
                let tasks = tasks.read().await;
                match tasks.find_by_seq(task_seq) {
                    Some(task) => match task.tool_result() {
                        Some(result) => {
                            let is_error = result.is_error.unwrap_or(false);
                            let content = result.text_content();
                            let label = if is_error { "error" } else { "completed" };
                            format!(
                                "Background task '{}' (#{task_seq}) has {label}.\nResult:\n{content}",
                                task.name()
                            )
                        }
                        None => format!(
                            "Background task '{}' (#{task_seq}) is no longer running.",
                            task.name()
                        ),
                    },
                    None => format!("Background task #{task_seq} no longer exists."),
                }
            };
            let _ = tx.send(InternalEvent::MessageInject {
                content: vec![ContentBlock::Text { text: message }],
                origin: agentik_types::MessageOrigin::System,
                delegation_id: None,
            });
            return;
        };

        // Race task completion against timeout and cancellation.
        let completed = tokio::select! {
            result = status_rx.changed() => result.is_ok(),
            _ = tokio::time::sleep(Duration::from_secs(timeout_secs)) => false,
            _ = cancel.cancelled() => {
                if retired.load(Ordering::SeqCst) {
                    tracing::debug!(task_seq, "wait_watcher retired by replacement");
                    return; // Replaced by a newer watcher — stay silent.
                }
                tracing::info!(task_seq, "wait_watcher cancelled by user; waking agent");
                // Wake the parked session: run_turn observes the cancelled
                // token at entry and closes the turn as Interrupted + Done.
                let _ = tx.send(InternalEvent::MessageInject {
                    content: vec![ContentBlock::Text {
                        text: format!(
                            "[interrupted] The wait for background task #{task_seq} was \
                             cancelled. Any tool calls may have been partially executed."
                        ),
                    }],
                    origin: agentik_types::MessageOrigin::System,
                    delegation_id: None,
                });
                return;
            }
        };

        let message = if completed {
            // Task status changed — read the actual result.
            let tasks = tasks.read().await;
            match tasks.find_by_seq(task_seq) {
                Some(task) => match task.status() {
                    TaskStatus::Done(_) => match task.tool_result() {
                        Some(result) => {
                            let content = result.text_content();
                            format!(
                                "Background task '{}' (#{task_seq}) has completed successfully.\nResult:\n{content}",
                                task.name()
                            )
                        }
                        None => format!(
                            "Background task '{}' (#{task_seq}) has completed.",
                            task.name()
                        ),
                    },
                    TaskStatus::Failed(ref e) => format!(
                        "Background task '{}' (#{task_seq}) has failed:\n{e}",
                        task.name()
                    ),
                    TaskStatus::Running => format!(
                        "Background task '{}' (#{task_seq}) status unclear, still running.",
                        task.name()
                    ),
                },
                None => format!("Background task #{task_seq} no longer exists."),
            }
        } else {
            // Timeout — task is still running.
            let tasks = tasks.read().await;
            let name = tasks
                .find_by_seq(task_seq)
                .map(|t| t.name().to_string())
                .unwrap_or_else(|| format!("#{task_seq}"));
            format!(
                "Background task '{name}' (#{task_seq}) did not complete within {timeout_secs} seconds. \
                 It is still running. Check its status with `view_task_status`, or `wait_task` again \
                 with a LARGER timeout_seconds (e.g. 1800) — you are woken the moment it finishes, \
                 so a large timeout costs nothing."
            )
        };

        let _ = tx.send(InternalEvent::MessageInject {
            content: vec![ContentBlock::Text { text: message }],
            origin: agentik_types::MessageOrigin::System,
            delegation_id: None,
        });
    }

    // ── Workflow helpers ──────────────────────────────────

    pub(crate) fn stop(&mut self) {
        self.set_lifecycle(agentik_types::AgentLifecycleStatus::Idle);
    }

    async fn build_context(&mut self) -> Result<Vec<Message>> {
        let builder = system_prompt_builder::SystemPromptBuilder::default().build_wiki_guidance();
        let mut builder = match self.toolset.script_entrypoint() {
            Some("js") => builder.build_js_tooluse_guidance(),
            _ => builder.build_tooluse_guidance(),
        };

        let identity = self
            .core
            .system_prompt_identity
            .as_deref()
            .unwrap_or("You are a helpful assistant.");
        builder = builder.with_identity(format!(
            "{identity}\n\n\
             Your agent path is `{path}`. Your short name is **{name}**. \
             You can see and interact only with your direct children \
             (spawned under your path) and your direct parent. \
             When spawning child agents, their path is derived from yours. \
             Discover visible agents with `list_agents`, \
             delegate to your children with `delegate_to`, and never \
             delegate tasks to yourself.",
            path = self.core.path.as_str(),
            name = self.core.name(),
        ));

        if let Some(ref extra) = self.core.system_prompt_section {
            builder = builder.with_extra_section(extra);
        }

        let memory_enabled = self
            .core
            .memory
            .as_ref()
            .is_some_and(|memory| memory.effective_memory_config().use_memory);
        builder = builder.with_extra_section(if memory_enabled {
            "## Memory tool availability\n\nPersistent memory is enabled for this agent. Generic memory guidance applies; use the configured memory tools when relevant."
        } else {
            "## Memory tool availability\n\nPersistent memory is disabled for this agent. Generic profile or skill references to memory tools apply only when memory is enabled. Do not call memory_search, memory_read, memory_list or memory_note while disabled. Continue using the current conversation and explicitly requested project artifacts; this does not enable memory or authorize additional writes."
        });

        // Inject cross-session memory. with_extra_section appends, so the
        // memory summary supplements the agent's profile section above
        // instead of replacing it.
        if let Some(memory) = &self.core.memory {
            if let Some(section) = memory.prompt_section().await {
                builder = builder.with_extra_section(section);
            }
        }

        // 注:plan 状态不再进 system——它随任务推进高频变化,每次变化
        // 都会重写 instructions(请求体最头部),使 prompt-cache 的最长
        // 公共前缀归零,并轮换 ChatGPT wire 的 prompt_cache_key。改为
        // 变更时向消息流尾部注入通知(inject_state_notices),system 在
        // 会话内保持逐字节稳定。
        let system_prompt = builder.parse();

        self.inject_state_notices().await;

        let context_messages = self.render_context()?.to_vec();

        // Store system prompt on the session so request() can pass it
        // via params.system instead of mixing it into messages.
        self.pending_system_prompt = Some(system_prompt);

        Ok(context_messages)
    }

    /// 将 plan 状态以**消息流尾部通知**同步给模型:仅当状态与
    /// 历史中最近一条同类通知不一致时追加一条 user 消息(前缀
    /// [`PLAN_NOTICE_PREFIX`]);状态未变则不
    /// 注入——幂等,重试与 snapshot 恢复安全。
    ///
    /// 通知经 `remember` 落库;压缩把旧通知摘要掉后,下次构建在历史中
    /// 找不到匹配通知,即按当前状态重发(自愈)。
    async fn inject_state_notices(&mut self) {
        // plan
        let plan = self.plan_snapshot();
        let plan_section = (!plan.is_empty()).then(|| render_plan_prompt_section(&plan));
        if !notice_matches(&self.messages, PLAN_NOTICE_PREFIX, plan_section.as_deref()) {
            let _ = self.remember(Message::injected(notice_text(
                PLAN_NOTICE_PREFIX,
                plan_section.as_deref(),
            )));
        }
    }
}

fn is_retryable_api_request(error: &AgentError) -> bool {
    matches!(error, AgentError::ApiRequestError(e) if e.is_retryable())
}

/// Render the current plan as a system-prompt section.
fn render_plan_prompt_section(plan: &AgentPlan) -> String {
    use agentik_types::StepStatus;

    let mut s = String::from("## Current plan status\n");
    s.push_str("Your task plan for this conversation (persists across turns). ");
    s.push_str("Continue from the `in_progress` step.\n\n");

    for (i, step) in plan.update.plan.iter().enumerate() {
        let marker = match step.status {
            StepStatus::Completed => '✔',
            StepStatus::InProgress => '▶',
            StepStatus::Pending => '○',
        };
        s.push_str(&format!("{}. {} {}\n", i + 1, marker, step.step));
    }

    if let Some((done, total)) = plan.progress() {
        s.push_str(&format!("\nProgress: {done}/{total} completed.\n"));
    }

    s
}

// ── Tail-injected state notices (plan) ─────────────────────────────
//
// 这些状态随任务推进高频变化,放进 system 会打掉 prompt-cache 前缀
// (见 build_context 注释)。改为:变化时在消息流尾部追加一条带前缀
// 标记的 user 通知;未变化时不追加。

/// 尾部通知:plan 状态通知的前缀(同时也是历史扫描标记)。
const PLAN_NOTICE_PREFIX: &str = "[plan-status]\n";
/// 通知正文里表示"状态已清空"的哨兵;历史中出现它等价于当前无状态。
const NOTICE_CLEARED_BODY: &str = "(cleared — no longer active)";

/// 历史中最近一条该前缀通知所反映的状态正文;外层 `None` = 从未注入。
/// `(cleared)` 哨兵归一化为内层 `None`,使"注入过清空通知"与"当前无
/// 状态"可以判等。
fn last_notice_state<'a>(messages: &'a [Message], prefix: &str) -> Option<Option<&'a str>> {
    messages
        .iter()
        .rev()
        .flat_map(|m| m.content.iter())
        .filter_map(|c| match c {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .find_map(|t| t.strip_prefix(prefix))
        .map(|body| (body != NOTICE_CLEARED_BODY).then_some(body))
}

/// 当前状态(`current`,`None` = 未激活)是否已被历史中最近一条通知
/// 如实反映。从未注入且未激活视为一致(不注入)。
fn notice_matches(messages: &[Message], prefix: &str, current: Option<&str>) -> bool {
    match (last_notice_state(messages, prefix), current) {
        (None, None) | (Some(None), None) => true,
        (Some(Some(last)), Some(current)) => last == current,
        _ => false,
    }
}

/// 组装一条通知消息的全文。
fn notice_text(prefix: &str, current: Option<&str>) -> String {
    match current {
        Some(body) => format!("{prefix}{body}"),
        None => format!("{prefix}{NOTICE_CLEARED_BODY}"),
    }
}

/// Read a task ID or timeout that arrived as either a number or its canonical
/// string representation.
fn flexible_u64(value: &serde_json::Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_str()?.parse().ok())
}

#[cfg(test)]
mod tests {
    use super::super::AgentCore;
    use super::*;
    use crate::agent::AgentConfig;

    #[tokio::test]
    async fn context_provider_is_polled_before_each_request() {
        struct Provider(std::sync::atomic::AtomicUsize);

        #[async_trait::async_trait]
        impl ContextProvider for Provider {
            async fn poll(&self) -> Option<String> {
                (self.0.fetch_add(1, Ordering::SeqCst) == 0).then(|| "dynamic context".to_owned())
            }
        }

        let provider = Arc::new(Provider(std::sync::atomic::AtomicUsize::new(0)));
        let mut core = AgentCore::new_for_tests();
        Arc::get_mut(&mut core).unwrap().context_provider = Some(provider.clone());
        let mut context = Context::new_for_tests(core, agentik_types::AgentPath::root());
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();

        for _ in 0..2 {
            assert!(matches!(
                context.agent_workflow(&tx).await,
                Err(AgentError::MissingConfig(_))
            ));
        }

        assert_eq!(provider.0.load(Ordering::SeqCst), 2);
        assert_eq!(context.messages.len(), 1);
        assert!(matches!(
            &context.messages[0].content[0],
            ContentBlock::Text { text } if text == "dynamic context"
        ));
    }

    // ── System prompt per-turn hashing (cache prefix stability) ─────

    /// system 稳定性 + plan 尾部通知注入实证:在模型调用边界
    /// (MockApiClient)捕获每次实际传出的 `system` 与消息列表,验证:
    /// 1. system 在**整个会话**内逐字节稳定(plan 状态变化不再
    ///    重写 instructions——prompt-cache 前缀的关键不变量);
    /// 2. `update_plan` 执行后,plan 状态以**消息流尾部通知**出现在
    ///    同一回合内的下一次请求里(携带渲染后的 plan);
    /// 3. 状态未变的后续回合不重复注入(历史中恰好一条通知)。
    #[tokio::test]
    async fn plan_state_injects_as_tail_notice_and_keeps_system_stable() {
        use crate::testing::dummy_model_info;
        use agentik_sdk::model::Model;
        use agentik_sdk::provider::client::MockApiClient;
        use agentik_sdk::streaming::MessageStream;
        use std::hash::{Hash, Hasher};

        let captured: Arc<std::sync::Mutex<Vec<(Vec<Message>, Option<String>)>>> =
            Arc::new(std::sync::Mutex::new(Vec::new()));

        let responses = [
            Message::assistant_text("hi there"),
            Message::assistant_tool_use(
                "call_plan_1",
                "update_plan",
                serde_json::json!({
                    "plan": [
                        {"step": "Investigate cache prefix", "status": "in_progress"},
                        {"step": "Write fix", "status": "pending"}
                    ]
                }),
            ),
            Message::assistant_text("plan saved"),
            Message::assistant_text("done"),
        ];
        let mut mock = MockApiClient::new();
        for resp in responses {
            let cap = Arc::clone(&captured);
            mock.expect_request_stream_with_system().times(1).returning(
                move |messages, _, _, system| {
                    cap.lock().unwrap().push((messages, system));
                    Ok(MessageStream::from_events(Vec::new(), resp.clone()))
                },
            );
        }
        let model = Model::with_client(dummy_model_info("sys-hash"), mock);

        // 与 AgentBuilder 相同的方式注册 update_plan。plan 状态是
        // per-session 的:Context::new_for_tests 内部创建并接线到
        // Toolset 的 session ctx,这里只需要注册工具本身。
        let mut registry = crate::tools::ToolRegistry::new();
        registry
            .register_all(crate::tools::plan_registrations(
                crate::tools::builtins::PlanHandle::new(Uuid::new_v4(), None, None),
            ))
            .unwrap();
        let shared = Arc::new(AgentCore {
            id: Uuid::new_v4(),
            path: agentik_types::AgentPath::root(),
            config_json: serde_json::json!({}),
            model: Arc::new(arc_swap::ArcSwapOption::from_pointee(Some(model))),
            router: Arc::new(arc_swap::ArcSwapOption::empty()),
            route: Arc::new(arc_swap::ArcSwapOption::empty()),
            config: AgentConfig::default(),
            storage: None,
            context_provider: None,
            system_prompt_section: None,
            system_prompt_identity: None,
            memory: None,
            tool_registry: Arc::new(registry),
            tasks: Arc::new(tokio::sync::RwLock::new(
                crate::tools::task_runtime::TaskStore::new(),
            )),
            event_tx: arc_swap::ArcSwapOption::empty(),
            persist_tx: std::sync::OnceLock::new(),
        });

        let (internal_tx, _internal_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut session = Context::new_for_tests(shared, agentik_types::AgentPath::root());

        session.remember(Message::user("hello")).unwrap();
        session.agent_workflow(&internal_tx).await.unwrap();
        session.remember(Message::user("now make a plan")).unwrap();
        session.agent_workflow(&internal_tx).await.unwrap();
        session.agent_workflow(&internal_tx).await.unwrap();
        session.remember(Message::user("thanks")).unwrap();
        session.agent_workflow(&internal_tx).await.unwrap();

        let calls = std::mem::take(&mut *captured.lock().unwrap());
        assert_eq!(calls.len(), 4, "exactly 4 model calls expected");

        let hash_of = |s: &Option<String>| {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            s.as_deref().unwrap_or("<none>").hash(&mut h);
            format!("{:016x}", h.finish())
        };
        let notice_count = |messages: &[Message]| {
            messages
                .iter()
                .flat_map(|m| m.text())
                .filter(|t| t.starts_with(PLAN_NOTICE_PREFIX))
                .count()
        };
        for (i, (messages, system)) in calls.iter().enumerate() {
            println!(
                "call{} system_hash={} system_len={:4} plan_notices={}",
                i + 1,
                hash_of(system),
                system.as_deref().map(str::len).unwrap_or(0),
                notice_count(messages),
            );
        }

        // 1. system 全程逐字节稳定,且 plan 不再进 system。
        assert!(
            calls.iter().all(|(_, s)| s == &calls[0].1),
            "system must stay byte-identical across the whole conversation"
        );
        assert!(
            !calls.iter().any(|(_, s)| s
                .as_deref()
                .is_some_and(|s| s.contains("## Current plan status"))),
            "plan section must not leak into system"
        );

        // 2. update_plan 执行后的下一次请求以尾部通知携带 plan。
        assert_eq!(notice_count(&calls[0].0), 0, "cold call has no notice");
        assert_eq!(notice_count(&calls[1].0), 0, "pre-tool call has no notice");
        assert_eq!(
            notice_count(&calls[2].0),
            1,
            "post-update_plan continuation must carry exactly one plan notice"
        );
        assert!(
            calls[2].0.iter().any(|m| {
                m.text()
                    .iter()
                    .any(|t| t.contains("## Current plan status"))
            }),
            "the notice must carry the rendered plan"
        );

        // 3. 状态未变 → 不重复注入。
        assert_eq!(
            notice_count(&calls[3].0),
            1,
            "unchanged plan must not trigger a second notice"
        );
    }

    /// 迁移核心行为:plan 是 per-session 状态。同一个 AgentCore(即同
    /// 一个 ToolRegistry / 同一个注册的 update_plan 工具)上跑两个
    /// Context,A 里模型调用 update_plan 只改 A 的 plan;B 保持为空。
    /// 这条链路端到端覆盖 ToolContext 的 session 管道(Toolset 注入 →
    /// 工具解析)。
    #[tokio::test]
    async fn update_plan_through_workflow_only_touches_its_own_context() {
        use crate::testing::dummy_model_info;
        use agentik_sdk::model::Model;
        use agentik_sdk::provider::client::MockApiClient;
        use agentik_sdk::streaming::MessageStream;

        let responses = [
            Message::assistant_tool_use(
                "call_a_1",
                "update_plan",
                serde_json::json!({
                    "plan": [
                        {"step": "Context A step", "status": "in_progress"}
                    ]
                }),
            ),
            Message::assistant_text("done"),
            Message::assistant_text("hi"),
        ];
        let mut mock = MockApiClient::new();
        for resp in responses {
            mock.expect_request_stream_with_system()
                .times(1)
                .returning(move |_, _, _, _| {
                    Ok(MessageStream::from_events(Vec::new(), resp.clone()))
                });
        }
        let model = Model::with_client(dummy_model_info("indep-plans"), mock);

        let mut registry = crate::tools::ToolRegistry::new();
        registry
            .register_all(crate::tools::plan_registrations(
                crate::tools::builtins::PlanHandle::new(Uuid::new_v4(), None, None),
            ))
            .unwrap();
        let shared = Arc::new(AgentCore {
            id: Uuid::new_v4(),
            path: agentik_types::AgentPath::root(),
            config_json: serde_json::json!({}),
            model: Arc::new(arc_swap::ArcSwapOption::from_pointee(Some(model))),
            router: Arc::new(arc_swap::ArcSwapOption::empty()),
            route: Arc::new(arc_swap::ArcSwapOption::empty()),
            config: AgentConfig::default(),
            storage: None,
            context_provider: None,
            system_prompt_section: None,
            system_prompt_identity: None,
            memory: None,
            tool_registry: Arc::new(registry),
            tasks: Arc::new(tokio::sync::RwLock::new(
                crate::tools::task_runtime::TaskStore::new(),
            )),
            event_tx: arc_swap::ArcSwapOption::empty(),
            persist_tx: std::sync::OnceLock::new(),
        });

        let (internal_tx, _internal_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut session_a =
            Context::new_for_tests(Arc::clone(&shared), agentik_types::AgentPath::root());
        let mut session_b = Context::new_for_tests(shared, agentik_types::AgentPath::root());

        session_a.remember(Message::user("make a plan")).unwrap();
        session_a.agent_workflow(&internal_tx).await.unwrap();
        // Consume the post-tool continuation (plain text ends the turn).
        session_a.agent_workflow(&internal_tx).await.unwrap();

        let plan_a = session_a.plan_snapshot();
        assert_eq!(plan_a.revision, 1, "session A's update_plan must apply");
        assert_eq!(plan_a.update.plan.len(), 1);
        assert!(
            session_b.plan_snapshot().is_empty(),
            "session B must not observe session A's plan"
        );

        // B 的注入也必须看不到 A 的 plan:给 B 喂一条消息跑一轮,
        // 消息流中不得出现 plan-status 通知。
        session_b.remember(Message::user("hello")).unwrap();
        session_b.agent_workflow(&internal_tx).await.unwrap();
        assert!(
            !session_b
                .messages
                .iter()
                .flat_map(|m| m.text())
                .any(|t| t.starts_with(PLAN_NOTICE_PREFIX)),
            "session B must not receive a plan notice for session A's plan"
        );
    }

    /// Regression: the memory summary section must *supplement* the agent's
    /// configured `system_prompt_section`, not replace it. The builder's
    /// `with_extra_section` used to overwrite, so any agent with a memory
    /// summary silently lost its profile prompt.
    #[tokio::test]
    async fn memory_summary_appends_to_custom_system_section() {
        use crate::memory::{MEMORY_SCOPE_ID, MemoryBackend, MemoryConfig, MemoryStore};
        use crate::testing::dummy_model_info;
        use agentik_sdk::model::Model;
        use agentik_sdk::provider::client::MockApiClient;
        use agentik_sdk::streaming::MessageStream;

        let captured: Arc<std::sync::Mutex<Vec<Option<String>>>> =
            Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut mock = MockApiClient::new();
        let cap = Arc::clone(&captured);
        mock.expect_request_stream_with_system()
            .times(2)
            .returning(move |_, _, _, system| {
                cap.lock().unwrap().push(system);
                Ok(MessageStream::from_events(
                    Vec::new(),
                    Message::assistant_text("ok"),
                ))
            });
        let model = Model::with_client(dummy_model_info("mem-section"), mock);

        // Seed a memory summary the way phase 2 consolidation would.
        let store: Arc<dyn MemoryStore> = Arc::new(
            crate::memory::TursoMemoryStorage::open_in_memory()
                .await
                .unwrap(),
        );
        store
            .complete_phase2(
                MEMORY_SCOPE_ID,
                "test-source",
                Vec::new(),
                "v1\n\nPrefer targeted tests.",
                Vec::new(),
                Vec::new(),
            )
            .await
            .unwrap();
        let memory = Arc::new(MemoryBackend::new(MemoryConfig::new(), store, None));

        let registry = crate::tools::ToolRegistry::new();
        let shared = Arc::new(AgentCore {
            id: Uuid::new_v4(),
            path: agentik_types::AgentPath::root(),
            config_json: serde_json::json!({}),
            model: Arc::new(arc_swap::ArcSwapOption::from_pointee(Some(model))),
            router: Arc::new(arc_swap::ArcSwapOption::empty()),
            route: Arc::new(arc_swap::ArcSwapOption::empty()),
            config: AgentConfig::default(),
            storage: None,
            context_provider: None,
            system_prompt_section: Some("## Profile\nYou are the orchestrator agent.".into()),
            system_prompt_identity: None,
            memory: Some(memory.clone()),
            tool_registry: Arc::new(registry),
            tasks: Arc::new(tokio::sync::RwLock::new(
                crate::tools::task_runtime::TaskStore::new(),
            )),
            event_tx: arc_swap::ArcSwapOption::empty(),
            persist_tx: std::sync::OnceLock::new(),
        });

        let (internal_tx, _internal_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut session = Context::new_for_tests(shared, agentik_types::AgentPath::root());
        session.remember(Message::user("hello")).unwrap();
        session.agent_workflow(&internal_tx).await.unwrap();

        let calls = std::mem::take(&mut *captured.lock().unwrap());
        assert_eq!(calls.len(), 1, "exactly 1 model call expected");
        let system = calls[0].as_deref().expect("system prompt must be sent");
        assert!(system.contains("Persistent memory is enabled for this agent."));
        let profile_at = system
            .find("## Profile\nYou are the orchestrator agent.")
            .expect("profile section must survive memory injection");
        let memory_at = system
            .find("## Persistent memory")
            .expect("memory section must be injected");
        assert!(
            system.contains("Prefer targeted tests."),
            "memory summary body must be in system"
        );
        assert!(
            profile_at < memory_at,
            "profile section must render before the memory section"
        );
        let mut config = memory.runtime_config();
        config.use_memory = false;
        memory.set_runtime_config(config);
        session
            .remember(Message::user("Continue without persistent memory"))
            .unwrap();
        session.agent_workflow(&internal_tx).await.unwrap();
        let calls = std::mem::take(&mut *captured.lock().unwrap());
        let disabled = calls[0].as_deref().unwrap();
        assert!(disabled.contains("Persistent memory is disabled for this agent."));
        assert!(!disabled.contains("### MEMORY_SUMMARY"));
        assert!(disabled.contains("## Profile\nYou are the orchestrator agent."));
    }

    /// Wiki-hosted procedural guidance reaches the model in the system prompt.
    #[tokio::test]
    async fn wiki_guidance_ships_in_the_system_prompt() {
        use crate::testing::dummy_model_info;
        use agentik_sdk::model::Model;
        use agentik_sdk::provider::client::MockApiClient;
        use agentik_sdk::streaming::MessageStream;

        let captured: Arc<std::sync::Mutex<Option<String>>> = Arc::new(std::sync::Mutex::new(None));
        let mut mock = MockApiClient::new();
        {
            let cap = Arc::clone(&captured);
            mock.expect_request_stream_with_system()
                .times(1)
                .returning(move |_, _, _, system| {
                    *cap.lock().unwrap() = system;
                    Ok(MessageStream::from_events(
                        Vec::new(),
                        Message::assistant_text("ok"),
                    ))
                });
        }
        let model = Model::with_client(dummy_model_info("wiki-guide"), mock);

        let registry = crate::tools::ToolRegistry::new();
        let shared = Arc::new(AgentCore {
            id: Uuid::new_v4(),
            path: agentik_types::AgentPath::root(),
            config_json: serde_json::json!({}),
            model: Arc::new(arc_swap::ArcSwapOption::from_pointee(Some(model))),
            router: Arc::new(arc_swap::ArcSwapOption::empty()),
            route: Arc::new(arc_swap::ArcSwapOption::empty()),
            config: AgentConfig::default(),
            storage: None,
            context_provider: None,
            system_prompt_section: None,
            system_prompt_identity: None,
            memory: None,
            tool_registry: Arc::new(registry),
            tasks: Arc::new(tokio::sync::RwLock::new(
                crate::tools::task_runtime::TaskStore::new(),
            )),
            event_tx: arc_swap::ArcSwapOption::empty(),
            persist_tx: std::sync::OnceLock::new(),
        });

        let (internal_tx, _internal_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut session = Context::new_for_tests(shared, agentik_types::AgentPath::root());
        session.remember(Message::user("hello")).unwrap();
        session.agent_workflow(&internal_tx).await.unwrap();

        let system = captured.lock().unwrap().clone().expect("system captured");
        assert!(
            system.contains("### Skills are ordinary wiki entries"),
            "{system}"
        );
        assert!(
            system.contains("Persistent memory is disabled for this agent."),
            "{system}"
        );
        for tool in ["wiki_search", "wiki_get"] {
            assert!(system.contains(tool), "missing {tool} in guidance");
        }
        assert!(!system.contains("evo_observe"), "{system}");
        for removed in [
            "skill_search",
            "skill_get",
            "skill_workflows",
            "skill_run_workflow",
        ] {
            assert!(
                !system.contains(removed),
                "obsolete tool in prompt: {removed}"
            );
        }
    }

    /// A session without an exclusive entrypoint advertises every registered tool.
    #[tokio::test]
    async fn request_exposes_all_registered_tools_without_entrypoint() {
        use crate::testing::dummy_model_info;
        use agentik_sdk::model::Model;
        use agentik_sdk::provider::client::MockApiClient;
        use agentik_sdk::streaming::MessageStream;

        let captured_tools: Arc<std::sync::Mutex<Option<Vec<agentik_sdk::types::ToolDefinition>>>> =
            Arc::new(std::sync::Mutex::new(None));
        let mut mock = MockApiClient::new();
        {
            let cap = Arc::clone(&captured_tools);
            mock.expect_request_stream_with_system()
                .times(1)
                .returning(move |_, tools, _, _| {
                    *cap.lock().unwrap() = Some(tools);
                    Ok(MessageStream::from_events(
                        Vec::new(),
                        Message::assistant_text("ok"),
                    ))
                });
        }
        let model = Model::with_client(dummy_model_info("all-tools"), mock);

        let tasks = Arc::new(tokio::sync::RwLock::new(
            crate::tools::task_runtime::TaskStore::new(),
        ));
        let mut registry = crate::tools::ToolRegistry::new();
        registry
            .register_all(crate::tools::task_registrations(Arc::clone(&tasks)))
            .unwrap();
        registry
            .register_all(crate::tools::plan_registrations(
                crate::tools::builtins::PlanHandle::new(Uuid::new_v4(), None, None),
            ))
            .unwrap();

        let shared = Arc::new(AgentCore {
            id: Uuid::new_v4(),
            path: agentik_types::AgentPath::root(),
            config_json: serde_json::json!({}),
            model: Arc::new(arc_swap::ArcSwapOption::from_pointee(Some(model))),
            router: Arc::new(arc_swap::ArcSwapOption::empty()),
            route: Arc::new(arc_swap::ArcSwapOption::empty()),
            config: AgentConfig::default(),
            storage: None,
            context_provider: None,
            system_prompt_section: None,
            system_prompt_identity: None,
            memory: None,
            tool_registry: Arc::new(registry),
            tasks,
            event_tx: arc_swap::ArcSwapOption::empty(),
            persist_tx: std::sync::OnceLock::new(),
        });

        let (internal_tx, _internal_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut session = Context::new_for_tests(shared, agentik_types::AgentPath::root());
        let mut expected: Vec<String> = session
            .toolset
            .tools()
            .into_iter()
            .map(|tool| tool.name)
            .collect();
        expected.sort();
        assert!(expected.len() > 1, "test should register multiple tools");

        session.remember(Message::user("hello")).unwrap();
        session.agent_workflow(&internal_tx).await.unwrap();

        let mut actual: Vec<String> = captured_tools
            .lock()
            .unwrap()
            .take()
            .expect("tools captured")
            .into_iter()
            .map(|tool| tool.name)
            .collect();
        actual.sort();
        assert_eq!(actual, expected);
    }

    // ── agent -> session -> turn hierarchy ───────────────────────

    /// Shared fixture: an `AgentCore` whose event channel drains into
    /// `tx`, so turn lifecycle events are observable.
    pub(super) fn turn_test_shared_with(
        model: agentik_sdk::model::Model,
        tx: tokio::sync::mpsc::UnboundedSender<AgentEvent>,
        tool_registry: crate::tools::ToolRegistry,
        tasks: Option<Arc<tokio::sync::RwLock<crate::tools::TaskStore>>>,
    ) -> Arc<super::super::AgentCore> {
        Arc::new(super::super::AgentCore {
            id: Uuid::new_v4(),
            path: agentik_types::AgentPath::root(),
            config_json: serde_json::json!({}),
            model: Arc::new(arc_swap::ArcSwapOption::from_pointee(Some(model))),
            router: Arc::new(arc_swap::ArcSwapOption::empty()),
            route: Arc::new(arc_swap::ArcSwapOption::empty()),
            config: AgentConfig::default(),
            storage: None,
            context_provider: None,
            system_prompt_section: None,
            system_prompt_identity: None,
            memory: None,
            tool_registry: Arc::new(tool_registry),
            tasks: tasks.unwrap_or_else(|| {
                Arc::new(tokio::sync::RwLock::new(crate::tools::TaskStore::new()))
            }),
            event_tx: arc_swap::ArcSwapOption::from_pointee(Some(tx)),
            persist_tx: std::sync::OnceLock::new(),
        })
    }

    /// A model that returns the given responses in order, one per call.
    fn scripted_model(name: &'static str, responses: Vec<Message>) -> agentik_sdk::model::Model {
        use crate::testing::dummy_model_info;
        use agentik_sdk::provider::client::MockApiClient;
        use agentik_sdk::streaming::MessageStream;

        let mut mock = MockApiClient::new();
        for resp in responses {
            mock.expect_request_stream_with_system()
                .times(1)
                .returning(move |_, _, _, _| {
                    Ok(MessageStream::from_events(Vec::new(), resp.clone()))
                });
        }
        agentik_sdk::model::Model::with_client(dummy_model_info(name), mock)
    }

    #[tokio::test]
    async fn truncated_responses_fail_the_turn_retain_evidence_and_execute_no_tool_prefix() {
        use agentik_types::{AgentLifecycleStatus, StopReason};
        let mut thinking = Message::assistant_text("");
        thinking.content = vec![ContentBlock::Thinking {
            thinking: "partial reasoning".into(),
            signature: String::new(),
        }];
        for response in [
            thinking,
            Message::assistant_text("unfinished answer"),
            Message::assistant_tool_use(
                "partial-call",
                "view_task_status",
                serde_json::json!({"task":1}),
            ),
        ] {
            let response = response.with_stop_reason(StopReason::MaxTokens);
            let model = scripted_model("truncated-turn", vec![response.clone()]);
            let (tx, mut events) = tokio::sync::mpsc::unbounded_channel();
            let tasks = Arc::new(tokio::sync::RwLock::new(crate::tools::TaskStore::new()));
            let mut registry = crate::tools::ToolRegistry::new();
            registry
                .register_all(crate::tools::task_registrations(Arc::clone(&tasks)))
                .unwrap();
            let core = turn_test_shared_with(model, tx, registry, Some(tasks));
            let mut session = Context::new_for_tests(core, agentik_types::AgentPath::root());
            session.remember(Message::user("continue work")).unwrap();
            let (internal_tx, mut internal_rx) = tokio::sync::mpsc::unbounded_channel();
            session
                .run_context(&internal_tx, &mut internal_rx, None)
                .await;
            assert_eq!(*session.lifecycle.status(), AgentLifecycleStatus::Error);
            assert!(
                session
                    .messages
                    .iter()
                    .any(|message| message.id == response.id
                        && message.content == response.content
                        && message.stop_reason == Some(StopReason::MaxTokens))
            );
            let mut failed = 0;
            let mut done = 0;
            let mut errors = 0;
            while let Ok(event) = events.try_recv() {
                match event {
                    AgentEvent::TurnCompleted { status, .. } => {
                        assert_eq!(status, TurnExecutionStatus::Failed);
                        failed += 1;
                    }
                    AgentEvent::ToolCall { .. } => {
                        panic!("no prefix tools may run from a truncated response")
                    }
                    AgentEvent::Error(message) => {
                        assert!(message.contains("max_tokens"));
                        errors += 1;
                    }
                    AgentEvent::Done => done += 1,
                    _ => {}
                }
            }
            assert_eq!((failed, done, errors), (1, 1, 1));
        }
    }

    /// Collect the turn lifecycle events in order.
    fn turn_events(rx: &mut UnboundedReceiver<AgentEvent>) -> Vec<String> {
        let mut out = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            match ev {
                AgentEvent::TurnStarted { .. } => out.push("started".into()),
                AgentEvent::TurnCompleted { status, .. } => {
                    out.push(format!("completed:{status:?}"))
                }
                AgentEvent::Done => out.push("done".into()),
                _ => {}
            }
        }
        out
    }

    /// A turn spans resting-state to resting-state, however many
    /// `agent_workflow` iterations that takes. A tool call forces a second
    /// iteration (tool call → results → follow-up request), but both
    /// iterations belong to **one** turn: exactly one `TurnStarted` /
    /// `TurnCompleted` pair, and `turn_count == 1`.
    ///
    /// Regression: closing a turn per iteration made the headless runner
    /// see `TurnCompleted(Completed)` after the first tool round and
    /// terminate the whole run — the agent looked like it went Idle after
    /// a single response.
    #[tokio::test]
    async fn one_turn_spans_multiple_workflow_iterations() {
        // A real registered tool, so the call actually executes and the
        // loop must keep going for the follow-up request.
        let model = scripted_model(
            "turn-bracket",
            vec![
                Message::assistant_tool_use(
                    "call_1",
                    "view_task_status",
                    serde_json::json!({"task": 1}),
                ),
                Message::assistant_text("done"),
            ],
        );
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let tasks = Arc::new(tokio::sync::RwLock::new(crate::tools::TaskStore::new()));
        let mut registry = crate::tools::ToolRegistry::new();
        registry
            .register_all(crate::tools::task_registrations(Arc::clone(&tasks)))
            .unwrap();
        let shared = turn_test_shared_with(model, tx, registry, Some(tasks));
        let mut session = Context::new_for_tests(shared, agentik_types::AgentPath::root());
        session.remember(Message::user("go")).unwrap();

        let (internal_tx, mut internal_rx) = tokio::sync::mpsc::unbounded_channel();
        session
            .run_context(&internal_tx, &mut internal_rx, None)
            .await;

        let calls = turn_events(&mut rx);
        assert_eq!(
            calls,
            vec![
                "started",
                "completed:Completed", // one pair for both iterations
                "done",
            ],
            "two workflow iterations must still be ONE turn"
        );
        assert_eq!(
            session.telemetry.turn_count, 1,
            "turn_count must count turns, not iterations"
        );
    }

    mod slow_tool {
        use crate::tools::error::ToolError;

        pub struct SlowTool {
            pub started: std::sync::Arc<tokio::sync::Notify>,
        }

        #[agentik_proc::tool(name = "slow_tool", description = "blocks until cancelled")]
        pub struct SlowToolInput {}

        #[async_trait::async_trait]
        impl crate::tools::ToolFunction for SlowTool {
            type Input = SlowToolInput;

            async fn run(
                &self,
                _input: SlowToolInput,
            ) -> Result<agentik_sdk::types::ToolResult, ToolError> {
                self.started.notify_one();
                tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                Ok(agentik_sdk::types::ToolResult::success(
                    "slow tool finished",
                ))
            }
        }
    }
    use slow_tool::SlowTool;

    /// Regression: cancelling while a tool is running must terminate the
    /// turn (`TurnAborted` → `TurnCompleted(Interrupted)` → `Done`,
    /// lifecycle `Cancelled`, exactly ONE model call) — not feed the
    /// interrupted tool's error result back to the model and keep the
    /// turn loop running. The old `ResetCancelToken` handler only closed
    /// the turn for the `Waiting` state; an active turn swapped in the
    /// fresh token and continued.
    #[tokio::test]
    async fn cancel_during_tool_terminates_the_turn() {
        use crate::testing::dummy_model_info;
        use agentik_sdk::provider::client::MockApiClient;
        use agentik_sdk::streaming::MessageStream;
        // One scripted response (the tool call); the mock counts calls so
        // the test can assert the follow-up request NEVER happens.
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut mock = MockApiClient::new();
        let response = Message::assistant_tool_use("call_slow", "slow_tool", serde_json::json!({}));
        let counter = Arc::clone(&calls);
        mock.expect_request_stream_with_system()
            .times(1..)
            .returning(move |_, _, _, _| {
                counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(MessageStream::from_events(Vec::new(), response.clone()))
            });
        let model = agentik_sdk::model::Model::with_client(dummy_model_info("turn-cancel"), mock);

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut registry = crate::tools::ToolRegistry::new();
        let started = Arc::new(tokio::sync::Notify::new());
        registry
            .register_all(vec![crate::tools::ToolRegistration::from(SlowTool {
                started: Arc::clone(&started),
            })])
            .unwrap();
        let shared = turn_test_shared_with(model, tx, registry, None);
        let mut session = Context::new_for_tests(shared, agentik_types::AgentPath::root());
        session
            .remember(Message::user("run the slow tool"))
            .unwrap();

        let (internal_tx, mut internal_rx) = tokio::sync::mpsc::unbounded_channel();
        let cancel_tx = internal_tx.clone();
        let cancel_token = session.cancel_token.clone();
        let (ctx_tx, ctx_rx) = tokio::sync::oneshot::channel::<()>();
        let runner = tokio::spawn(async move {
            session
                .run_context(&internal_tx, &mut internal_rx, None)
                .await;
            let _ = ctx_tx.send(());
        });

        // Wait until the tool is actually running, then replay exactly
        // what AgentHandle::cancel does: cancel the live token AND queue
        // ResetCancelToken with a fresh one.
        started.notified().await;
        cancel_token.cancel();
        let fresh = tokio_util::sync::CancellationToken::new();
        let _ = cancel_tx.send(crate::agent::InternalEvent::ResetCancelToken(fresh));

        let done = tokio::time::timeout(std::time::Duration::from_secs(5), ctx_rx).await;
        assert!(
            done.is_ok(),
            "cancel during a running tool must end the session loop, not continue it"
        );
        runner.await.unwrap();

        assert_eq!(
            calls.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "the interrupted tool's error result must not be fed back to the model"
        );
        // Single pass: turn_events consumes (and drops) unmatched variants,
        // so count TurnAborted from the same drain.
        let mut events = Vec::new();
        let mut aborted = 0;
        while let Ok(ev) = rx.try_recv() {
            match ev {
                AgentEvent::TurnStarted { .. } => events.push("started".into()),
                AgentEvent::TurnCompleted { status, .. } => {
                    events.push(format!("completed:{status:?}"))
                }
                AgentEvent::Done => events.push("done".into()),
                AgentEvent::TurnAborted => aborted += 1,
                _ => {}
            }
        }
        assert_eq!(
            events,
            vec!["started", "completed:Interrupted", "done"],
            "the turn must close exactly once, as Interrupted: {events:?}"
        );
        assert_eq!(aborted, 1, "exactly one TurnAborted must be emitted");
    }

    /// Parking on a background task reaches a resting lifecycle (`Waiting`),
    /// which ends the turn. `run_turn` reports `Paused` and the session
    /// loop closes the turn; the watcher's injected message then opens a
    /// new one.
    #[tokio::test]
    async fn run_turn_pauses_on_background_wait() {
        use crate::tools::task_runtime::TaskEntry;

        // One model call: the wait_task tool call. `Paused` returns before
        // any follow-up request, so no second script entry is expected.
        let model = scripted_model(
            "turn-paused",
            vec![Message::assistant_tool_use(
                "call_wait",
                "wait_task",
                serde_json::json!({"task": 1, "timeout_seconds": 300}),
            )],
        );
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let tasks = Arc::new(tokio::sync::RwLock::new(crate::tools::TaskStore::new()));
        let mut registry = crate::tools::ToolRegistry::new();
        registry
            .register_all(crate::tools::task_registrations(Arc::clone(&tasks)))
            .unwrap();
        let shared = turn_test_shared_with(model, tx, registry, Some(Arc::clone(&tasks)));
        let mut session = Context::new_for_tests(shared, agentik_types::AgentPath::root());

        // A genuinely-running task #1, so wait_task returns the "waiting"
        // sentinel rather than an immediate result.
        let cancel = tokio_util::sync::CancellationToken::new();
        tasks.write().await.push(TaskEntry::new(
            1,
            "bg-task".into(),
            "test_tool".into(),
            tokio::spawn(async {
                tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                Ok(agentik_sdk::types::ToolResult::success("done"))
            }),
            cancel.clone(),
        ));

        // Drive a full session so the turn lifecycle is exercised end to end.
        let (internal_tx, mut internal_rx) = tokio::sync::mpsc::unbounded_channel();
        session
            .run_context(&internal_tx, &mut internal_rx, None)
            .await;

        // Waiting is a resting state, so the turn is closed exactly once —
        // with `Pause` (not Completed) and no `Done` (the turn is parked,
        // not terminal; delegation resolution waits for a real Done).
        let calls = turn_events(&mut rx);
        assert_eq!(
            calls,
            vec!["started", "completed:Pause"],
            "a paused turn closes with Pause and no Done: {calls:?}"
        );

        // Cleanup: the watcher we spawned is cancelled with the session.
        cancel.cancel();
    }
}

/// Strategy-group routing in the request loop: one member per turn, the
/// tool loop stays on it, recoverable failures fail over within the
/// `max_retries` budget, and a stream that breaks after publishing ends
/// the inference instead of retrying.
#[cfg(test)]
mod route_tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use super::tests::turn_test_shared_with;
    use super::*;
    use crate::agent::AgentConfig;
    use crate::model_router::{RouteDecision, RouteUnavailable, SwitchReason, set_router};
    use crate::testing::dummy_model_info;
    use agentik_sdk::AgentMessageExt;
    use agentik_sdk::provider::client::MockApiClient;
    use agentik_sdk::streaming::MessageStream;
    use agentik_sdk::types::messages::ImageSource;
    use agentik_sdk::types::{ContentBlockDelta, MessageStreamEvent};
    use agentik_types::TurnExecutionStatus;

    /// One scripted attempt: the stream events, then either the final
    /// message or the error that ends the stream.
    type Attempt = (
        Vec<MessageStreamEvent>,
        std::result::Result<Message, AnthropicError>,
    );

    fn text_attempt(text: &str) -> Attempt {
        (Vec::new(), Ok(Message::assistant_text(text)))
    }

    fn failure(status: u16) -> Attempt {
        (
            Vec::new(),
            Err(AnthropicError::from_status(status, "upstream".into())),
        )
    }

    /// A model answering with `attempts` in order and counting its calls.
    fn attempt_model(
        name: &'static str,
        attempts: Vec<Attempt>,
    ) -> (agentik_sdk::model::Model, Arc<AtomicUsize>) {
        let mut info = dummy_model_info(name);
        info.context_length = 0; // unknown window: no compaction in these tests
        let calls = Arc::new(AtomicUsize::new(0));
        let mut mock = MockApiClient::new();
        let remaining = Mutex::new(attempts.into_iter().collect::<VecDeque<_>>());
        let counter = Arc::clone(&calls);
        mock.expect_request_stream_with_system()
            .times(0..)
            .returning(move |_, _, _, _| {
                counter.fetch_add(1, Ordering::SeqCst);
                let (events, outcome) = remaining
                    .lock()
                    .unwrap()
                    .pop_front()
                    .expect("the model was called more times than its script allows");
                Ok(match outcome {
                    Ok(message) => MessageStream::from_events(events, message),
                    Err(error) => MessageStream::from_events_then_error(events, error),
                })
            });
        (agentik_sdk::model::Model::with_client(info, mock), calls)
    }

    fn member(
        member: &str,
        model: agentik_sdk::model::Model,
    ) -> (String, agentik_sdk::model::Model) {
        (member.to_string(), model)
    }

    /// A two-member "顺序主备" router with a per-member cooldown: a member
    /// reported failed is never offered again, and `select` returns the
    /// first member that is neither excluded nor cooling.
    struct TestRouter {
        members: Vec<(String, agentik_sdk::model::Model)>,
        selects: Mutex<Vec<(Option<String>, Vec<String>)>>,
        failures: Mutex<Vec<String>>,
        earliest_retry: Duration,
        /// Fires whenever a failure is reported.
        failed: tokio::sync::Notify,
    }

    impl TestRouter {
        fn new(
            members: Vec<(String, agentik_sdk::model::Model)>,
            earliest_retry: Duration,
        ) -> Arc<Self> {
            Arc::new(Self {
                members,
                selects: Mutex::new(Vec::new()),
                failures: Mutex::new(Vec::new()),
                earliest_retry,
                failed: tokio::sync::Notify::new(),
            })
        }

        fn select_count(&self) -> usize {
            self.selects.lock().unwrap().len()
        }
    }

    #[async_trait::async_trait]
    impl ModelRouter for TestRouter {
        async fn select(
            &self,
            request: RouteRequest<'_>,
        ) -> std::result::Result<RouteDecision, RouteUnavailable> {
            let tried: Vec<String> = request.tried.to_vec();
            let failed = self.failures.lock().unwrap().clone();
            self.selects
                .lock()
                .unwrap()
                .push((request.sticky.map(str::to_string), tried.clone()));
            self.members
                .iter()
                .find(|(name, model)| {
                    Some(name.as_str()) != request.sticky
                        && !tried.contains(name)
                        && !failed.contains(name)
                        && missing_capability(model, &request.needs).is_none()
                })
                .map(|(name, model)| RouteDecision {
                    model: model.clone(),
                    group_id: "g1".into(),
                    group_name: "test-group".into(),
                    member: name.clone(),
                })
                .ok_or_else(|| RouteUnavailable {
                    message: format!(
                        "no member of group `test-group` is available (tried: {})",
                        tried.join(", ")
                    ),
                    earliest_retry: Some(self.earliest_retry),
                })
        }

        async fn report_failure(&self, failure: &RouteFailure) {
            self.failures.lock().unwrap().push(failure.member.clone());
            self.failed.notify_one();
        }
    }

    fn shared_with_router(
        model: agentik_sdk::model::Model,
        tx: tokio::sync::mpsc::UnboundedSender<AgentEvent>,
        router: Arc<dyn ModelRouter>,
    ) -> Arc<super::super::AgentCore> {
        let mut registry = crate::tools::ToolRegistry::new();
        registry
            .register_all(crate::tools::task_registrations(Arc::new(
                tokio::sync::RwLock::new(crate::tools::TaskStore::new()),
            )))
            .unwrap();
        let shared = turn_test_shared_with(model, tx, registry, None);
        set_router(&shared.router, Some(router));
        shared
    }

    fn drain(rx: &mut UnboundedReceiver<AgentEvent>) -> Vec<AgentEvent> {
        let mut out = Vec::new();
        while let Ok(event) = rx.try_recv() {
            out.push(event);
        }
        out
    }

    fn count(events: &[AgentEvent], matches: impl Fn(&AgentEvent) -> bool) -> usize {
        events.iter().filter(|event| matches(event)).count()
    }

    async fn run_turn(session: &mut Context) {
        let (internal_tx, mut internal_rx) = tokio::sync::mpsc::unbounded_channel();
        session
            .run_context(&internal_tx, &mut internal_rx, None)
            .await;
    }

    /// Primary answers 429 → the backup takes over inside the same
    /// inference, runs the tool, and stays for the follow-up request.
    #[tokio::test]
    async fn failover_moves_to_the_next_member_which_then_runs_the_tool_loop() {
        let (primary_model, primary_calls) = attempt_model("primary", vec![failure(429)]);
        let (backup_model, backup_calls) = attempt_model(
            "backup",
            vec![
                (
                    Vec::new(),
                    Ok(Message::assistant_tool_use(
                        "call_1",
                        "view_task_status",
                        serde_json::json!({"task": 1}),
                    )),
                ),
                text_attempt("done"),
            ],
        );
        let router = TestRouter::new(
            vec![
                member("p:primary", primary_model),
                member("p:backup", backup_model),
            ],
            Duration::from_secs(30),
        );
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let shared = shared_with_router(attempt_model("slot", vec![]).0, tx, router.clone());
        let mut session = Context::new_for_tests(shared, agentik_types::AgentPath::root());
        session.remember(Message::user("go")).unwrap();

        run_turn(&mut session).await;

        assert_eq!(primary_calls.load(Ordering::SeqCst), 1);
        // One inference failed over + the follow-up after the tool result.
        assert_eq!(backup_calls.load(Ordering::SeqCst), 2);
        let events = drain(&mut rx);
        assert_eq!(
            count(&events, |event| matches!(
                event,
                AgentEvent::ToolResult { .. }
            )),
            1,
            "the tool must run exactly once"
        );
        assert_eq!(
            count(
                &events,
                |event| matches!(event, AgentEvent::LlmResponse(text) if text == "done")
            ),
            1
        );
        assert_eq!(router.failures.lock().unwrap().as_slice(), ["p:primary"]);
        assert_eq!(
            router.select_count(),
            2,
            "one selection per attempt, none per tool round"
        );
        assert_eq!(
            router.selects.lock().unwrap()[1],
            (None, vec!["p:primary".to_string()]),
            "the failed member is excluded through `tried`"
        );
        let route = session
            .core
            .route
            .load_full()
            .expect("a route was recorded");
        assert_eq!(route.member, "p:backup");
        assert_eq!(route.reason, SwitchReason::Failover.detail());
        assert_eq!(route.attempt, 2);
        assert_eq!(session.telemetry.turn_count, 1);
    }

    /// Within a turn the tool loop never asks the router again; the next
    /// user turn selects afresh.
    #[tokio::test]
    async fn tool_loop_keeps_one_member_and_the_next_turn_selects_again() {
        let (model, calls) = attempt_model(
            "a",
            vec![
                (
                    Vec::new(),
                    Ok(Message::assistant_tool_use(
                        "call_1",
                        "view_task_status",
                        serde_json::json!({"task": 1}),
                    )),
                ),
                text_attempt("first turn"),
                text_attempt("second turn"),
            ],
        );
        let router = TestRouter::new(vec![member("p:a", model)], Duration::from_secs(30));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let shared = shared_with_router(attempt_model("slot", vec![]).0, tx, router.clone());
        let mut session = Context::new_for_tests(shared, agentik_types::AgentPath::root());

        session.remember(Message::user("go")).unwrap();
        run_turn(&mut session).await;
        assert_eq!(calls.load(Ordering::SeqCst), 2, "tool call + follow-up");
        assert_eq!(router.select_count(), 1, "one selection for the whole turn");
        let route = session.core.route.load_full().unwrap();
        assert_eq!(route.reason, SwitchReason::Initial.detail());
        assert_eq!(route.attempt, 1);

        session.remember(Message::user("again")).unwrap();
        run_turn(&mut session).await;
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        assert_eq!(router.select_count(), 2, "a new turn selects again");
        let events = drain(&mut rx);
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(
                    event,
                    AgentEvent::TurnCompleted {
                        status: TurnExecutionStatus::Completed,
                        ..
                    }
                ))
                .count(),
            2,
            "both turns complete"
        );
    }

    /// Every upstream attempt, on any member, draws from `max_retries`:
    /// once the budget is gone (or every member is cooling with no retry
    /// left worth waiting for) the request fails with a diagnosable error.
    #[tokio::test]
    async fn all_members_failing_is_bounded_by_the_retry_budget() {
        let max_retries = AgentConfig::default().max_retries;
        let (primary_model, primary_calls) =
            attempt_model("primary", vec![failure(429); max_retries + 1]);
        let (backup_model, backup_calls) =
            attempt_model("backup", vec![failure(503); max_retries + 1]);
        let router = TestRouter::new(
            vec![
                member("p:primary", primary_model),
                member("p:backup", backup_model),
            ],
            Duration::from_millis(1),
        );
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let shared = shared_with_router(attempt_model("slot", vec![]).0, tx, router.clone());
        let mut session = Context::new_for_tests(shared, agentik_types::AgentPath::root());
        session.remember(Message::user("go")).unwrap();

        let (internal_tx, _internal_rx) = tokio::sync::mpsc::unbounded_channel();
        let outcome = session.agent_workflow(&internal_tx).await;
        let error = outcome.expect_err("every member failed");
        let message = error.to_string();
        assert!(
            message.contains("test-group") && message.contains("attempts used"),
            "the error must name the group and the spent budget: {message}"
        );
        let total = primary_calls.load(Ordering::SeqCst) + backup_calls.load(Ordering::SeqCst);
        // The unrouted loop allows the first attempt plus `max_retries`
        // retries; failover inside one inference spends the same budget,
        // and stops early once every member is cooling rather than waiting
        // out a cooldown for a last attempt the budget would still allow.
        assert!(
            (2..=max_retries).contains(&total),
            "upstream attempts must stay within the retry budget, got {total}"
        );
        assert_eq!(
            total, max_retries,
            "a fully failing group spends the whole budget"
        );
    }

    /// Cancelling while every member is cooling down stops the wait.
    #[tokio::test]
    async fn cancel_during_the_cooldown_wait_ends_the_request() {
        let (primary_model, primary_calls) = attempt_model("primary", vec![failure(429)]);
        let (backup_model, backup_calls) = attempt_model("backup", vec![failure(429)]);
        let router = TestRouter::new(
            vec![
                member("p:primary", primary_model),
                member("p:backup", backup_model),
            ],
            Duration::from_secs(600),
        );
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let shared = shared_with_router(attempt_model("slot", vec![]).0, tx, router.clone());
        let mut session = Context::new_for_tests(shared, agentik_types::AgentPath::root());
        session.remember(Message::user("go")).unwrap();

        let cancel_token = session.cancel_token.clone();
        let runner = tokio::spawn(async move {
            let (internal_tx, mut internal_rx) = tokio::sync::mpsc::unbounded_channel();
            session
                .run_context(&internal_tx, &mut internal_rx, None)
                .await;
        });
        // Both members failed → the loop is parked on the cooldown wait.
        for _ in 0..2 {
            router.failed.notified().await;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(
            !runner.is_finished(),
            "the request waits for a cooldown instead of failing fast"
        );
        cancel_token.cancel();
        tokio::time::timeout(Duration::from_secs(5), runner)
            .await
            .expect("cancel must end the wait")
            .unwrap();
        assert_eq!(primary_calls.load(Ordering::SeqCst), 1);
        assert_eq!(backup_calls.load(Ordering::SeqCst), 1);
    }

    /// A stream that drops after publishing text ends the inference: no
    /// retry on the same model, no failover, one answer on the wire.
    #[tokio::test]
    async fn stream_break_after_output_is_not_retried_or_failed_over() {
        let partial = vec![
            MessageStreamEvent::ContentBlockStart {
                index: 0,
                content_block: ContentBlock::Text {
                    text: "first ".into(),
                },
            },
            MessageStreamEvent::ContentBlockDelta {
                index: 0,
                delta: ContentBlockDelta::TextDelta {
                    text: "partial".into(),
                },
            },
        ];
        let (primary_model, primary_calls) = attempt_model(
            "primary",
            vec![
                (
                    partial,
                    Err(AnthropicError::StreamError("connection reset".into())),
                ),
                text_attempt("must not be requested"),
            ],
        );
        let (backup_model, backup_calls) =
            attempt_model("backup", vec![text_attempt("must not be requested")]);
        let router = TestRouter::new(
            vec![
                member("p:primary", primary_model),
                member("p:backup", backup_model),
            ],
            Duration::from_secs(30),
        );
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let shared = shared_with_router(attempt_model("slot", vec![]).0, tx, router.clone());
        let mut session = Context::new_for_tests(shared, agentik_types::AgentPath::root());
        session.remember(Message::user("go")).unwrap();

        let (internal_tx, _internal_rx) = tokio::sync::mpsc::unbounded_channel();
        let error = session.agent_workflow(&internal_tx).await;
        assert!(
            matches!(error, Err(AgentError::StreamInterrupted { .. })),
            "a published stream must end the request, got {error:?}"
        );
        assert_eq!(primary_calls.load(Ordering::SeqCst), 1);
        assert_eq!(backup_calls.load(Ordering::SeqCst), 0);
        assert!(router.failures.lock().unwrap().is_empty());
        let events = drain(&mut rx);
        let text_chunks: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                AgentEvent::TextDelta(text) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(text_chunks, ["first ", "partial"]);
        assert_eq!(
            count(&events, |event| matches!(
                event,
                AgentEvent::RetryableError { .. }
            )),
            0
        );
    }

    /// The same boundary without a router: a plain model that drops after
    /// publishing is not retried either (it used to answer twice).
    #[tokio::test]
    async fn plain_model_stream_break_after_output_is_not_retried() {
        let partial = vec![MessageStreamEvent::ContentBlockDelta {
            index: 0,
            delta: ContentBlockDelta::TextDelta {
                text: "partial".into(),
            },
        }];
        let (model, calls) = attempt_model(
            "plain",
            vec![
                (
                    partial,
                    Err(AnthropicError::StreamError("connection reset".into())),
                ),
                text_attempt("must not be requested"),
            ],
        );
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut registry = crate::tools::ToolRegistry::new();
        registry
            .register_all(crate::tools::task_registrations(Arc::new(
                tokio::sync::RwLock::new(crate::tools::TaskStore::new()),
            )))
            .unwrap();
        let shared = turn_test_shared_with(model, tx, registry, None);
        let mut session = Context::new_for_tests(shared, agentik_types::AgentPath::root());
        session.remember(Message::user("go")).unwrap();

        let (internal_tx, _internal_rx) = tokio::sync::mpsc::unbounded_channel();
        let error = session.agent_workflow(&internal_tx).await;
        assert!(
            matches!(error, Err(AgentError::StreamInterrupted { .. })),
            "{error:?}"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    /// A stream that breaks before anything was published is indistinguishable
    /// from a failed request: the member is cooled and the backup answers.
    #[tokio::test]
    async fn stream_break_before_output_fails_over() {
        let (primary_model, primary_calls) = attempt_model(
            "primary",
            vec![(
                Vec::new(),
                Err(AnthropicError::StreamError("stream stalled".into())),
            )],
        );
        let (backup_model, backup_calls) =
            attempt_model("backup", vec![text_attempt("from backup")]);
        let router = TestRouter::new(
            vec![
                member("p:primary", primary_model),
                member("p:backup", backup_model),
            ],
            Duration::from_secs(30),
        );
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let shared = shared_with_router(attempt_model("slot", vec![]).0, tx, router.clone());
        let mut session = Context::new_for_tests(shared, agentik_types::AgentPath::root());
        session.remember(Message::user("go")).unwrap();

        run_turn(&mut session).await;
        assert_eq!(primary_calls.load(Ordering::SeqCst), 1);
        assert_eq!(backup_calls.load(Ordering::SeqCst), 1);
        assert_eq!(router.failures.lock().unwrap().as_slice(), ["p:primary"]);
        let events = drain(&mut rx);
        assert_eq!(
            count(
                &events,
                |event| matches!(event, AgentEvent::LlmResponse(text) if text == "from backup")
            ),
            1
        );
    }

    /// New input that raises the requirements moves the turn off a member
    /// that no longer qualifies.
    #[tokio::test]
    async fn new_input_the_member_cannot_serve_moves_the_turn() {
        let (mut primary_info, mut backup_info) =
            (dummy_model_info("primary"), dummy_model_info("backup"));
        primary_info.vision_ability = false;
        primary_info.context_length = 0;
        let (primary_calls, backup_calls) =
            (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        backup_info.context_length = 0;
        let mut primary = MockApiClient::new();
        let calls = Arc::clone(&primary_calls);
        primary
            .expect_request_stream_with_system()
            .times(1)
            .returning(move |_, _, _, _| {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(MessageStream::from_events(
                    Vec::new(),
                    Message::assistant_text("no vision"),
                ))
            });
        let mut backup = MockApiClient::new();
        let calls = Arc::clone(&backup_calls);
        backup
            .expect_request_stream_with_system()
            .times(1)
            .returning(move |_, _, _, _| {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(MessageStream::from_events(
                    Vec::new(),
                    Message::assistant_text("saw the image"),
                ))
            });
        let primary_model = agentik_sdk::model::Model::with_client(primary_info, primary);
        let backup_model = agentik_sdk::model::Model::with_client(backup_info, backup);
        let router = TestRouter::new(
            vec![
                member("p:primary", primary_model),
                member("p:backup", backup_model),
            ],
            Duration::from_secs(30),
        );
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let shared = shared_with_router(attempt_model("slot", vec![]).0, tx, router.clone());
        let mut session = Context::new_for_tests(shared, agentik_types::AgentPath::root());

        session.remember(Message::user("go")).unwrap();
        let (internal_tx, _internal_rx) = tokio::sync::mpsc::unbounded_channel();
        session.agent_workflow(&internal_tx).await.unwrap();
        assert_eq!(session.core.route.load_full().unwrap().member, "p:primary");
        assert_eq!(router.select_count(), 1);

        // Still the same turn: the member is sticky until new input carries
        // a requirement it cannot serve.
        session
            .remember(Message::user_blocks(vec![
                ContentBlock::Image {
                    source: ImageSource::Base64 {
                        media_type: "image/png".into(),
                        data: "AA==".into(),
                    },
                },
                ContentBlock::Text {
                    text: "what is this?".into(),
                },
            ]))
            .unwrap();
        session.agent_workflow(&internal_tx).await.unwrap();

        assert_eq!(primary_calls.load(Ordering::SeqCst), 1);
        assert_eq!(backup_calls.load(Ordering::SeqCst), 1);
        let route = session.core.route.load_full().unwrap();
        assert_eq!(route.member, "p:backup");
        assert_eq!(
            route.reason,
            SwitchReason::Ineligible {
                requirement: "vision"
            }
            .detail()
        );
        let (sticky, tried) = &router.selects.lock().unwrap()[1];
        assert_eq!(sticky.as_deref(), Some("p:primary"));
        assert!(
            tried.is_empty(),
            "the primary did not fail — it stopped qualifying"
        );
        let events = drain(&mut rx);
        assert_eq!(
            count(
                &events,
                |event| matches!(event, AgentEvent::LlmResponse(text) if text == "saw the image")
            ),
            1
        );
    }
}
