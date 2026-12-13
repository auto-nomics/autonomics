use std::collections::VecDeque;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;

use crate::widgets::input_area::InputArea;
use agentik_sdk::types::{AgentEvent, CompactEvent};
use agentik_types::{CompactPhase, CompactPlan, CompactStats};
use ratatui::text::Line;

// ── Tool task tracking ─────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolTaskStatus {
    Running,
    Done { ok: bool },
}

#[derive(Debug, Clone)]
pub struct ToolTaskInfo {
    pub seq: u64,
    pub name: String,
    pub status: ToolTaskStatus,
    /// Structured destination for a delegation (`delegate_to` background
    /// tasks); lets the Tasks pane jump to the delegated child agent.
    pub target_agent: Option<String>,
}

/// A pending bulk operation awaiting the shared y/n confirmation popup.
pub struct BulkConfirm {
    pub title: String,
    pub detail: String,
    pub action: BulkAction,
}

/// What a confirmed bulk operation does.
pub enum BulkAction {
    /// `PUT /model` with `spec` for every listed agent.
    SetModels { agents: Vec<String>, spec: String },
    /// Apply the effort override to every listed agent; the pairs carry
    /// whether the agent's model is thinking (non-thinking agents skip).
    SetEffort {
        agents: Vec<(String, bool)>,
        stop: Option<agentik_types::ReasoningEffort>,
    },
}

// ── Chat data model ─────────────────────────────────────

/// Token usage for a single LLM turn, attached to the assistant message it
/// produced. `input_tokens` is `Option` because the streaming protocol only
/// reports it on the final delta of a turn.
#[derive(Debug, Clone, Copy)]
pub struct TurnUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: u64,
    pub cache_read_input_tokens: Option<u64>,
}

/// Snapshot of the agent's current task plan, maintained by `apply_event`
/// when `AgentEvent::PlanUpdate` arrives.
#[derive(Debug, Clone, Default)]
pub struct PlanState {
    /// The latest plan snapshot. Empty when no plan has been set.
    pub steps: Vec<agentik_types::PlanStep>,
    /// Optional explanation from the last update.
    /// Revision counter from the agent.
    pub revision: u64,
}

impl PlanState {
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    /// `(completed, total)` or `None` if the plan is empty.
    #[allow(dead_code)] // sidebar header no longer renders the N/M badge
    pub fn progress(&self) -> Option<(usize, usize)> {
        let total = self.steps.len();
        if total == 0 {
            return None;
        }
        let done = self
            .steps
            .iter()
            .filter(|s| s.status == agentik_types::StepStatus::Completed)
            .count();
        Some((done, total))
    }
}

#[derive(Debug, Clone)]
pub enum ChatLine {
    /// A typed user prompt. `ts` is the arrival wall-clock (epoch ms);
    /// `None` on lines reconstructed from persisted history, which the
    /// wire protocol does not timestamp.
    User {
        text: String,
        ts: Option<i64>,
    },
    Assistant {
        text: String,
        usage: Option<TurnUsage>,
        ts: Option<i64>,
    },
    Thinking(String),
    ToolCall {
        name: String,
        input: String,
    },
    ToolResult {
        ok: bool,
        content: String,
    },
    /// Tool is running in the background (sync phase expired).
    ToolBackground {
        seq: u64,
        name: String,
    },
    Error(String),
    /// The user intentionally interrupted the current turn.
    Cancelled,
    /// A retryable error occurred; the agent is backing off before retrying.
    RetryableError {
        message: String,
        attempt: u32,
        max_retries: u32,
    },
    /// Context-compaction outcome (persistent transcript record).
    Compact(CompactResult),
    /// A message injected by a non-user source — delegation, background
    /// task, or harness feedback. Rendered distinctly from typed prompts.
    Injected {
        origin: agentik_types::MessageOrigin,
        text: String,
        ts: Option<i64>,
    },
    Separator,
}

/// Wall-clock epoch milliseconds, stamped onto live dialogue lines for
/// the transcript's time captions.
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Unified agent lifecycle status — re-exported from `agentik-types` so
/// the TUI shares a single source of truth with the core layer.
///
/// See [`agentik_types::AgentLifecycleStatus`] for the full state diagram.
pub use agentik_types::AgentLifecycleStatus as AgentStatus;

/// Modal state of the agent tab's input surface.
///
/// `Browse` scrolls the transcript; `Input` is the composing mode where
/// keystrokes insert text and Enter sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InputMode {
    #[default]
    Browse,
    /// Insert mode — keystrokes insert text; Enter sends.
    Input,
}

/// A runtime-bound user message awaiting commit to the agent context.
///
/// Locally rendered idle messages also use this bookkeeping so their
/// acknowledgement does not create a duplicate transcript row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingUserMessage {
    pub text: String,
    pub rendered: bool,
}

/// Mutable state for the Agent tab.
pub struct AgentTabState {
    /// Rendered chat viewport height from the last frame; drives the
    /// h/l horizontal scroll step (one viewport per press).
    pub chat_viewport_height: u16,
    pub messages: Vec<ChatLine>,
    /// Local receipt times; historical messages have no timestamp in the wire format.
    pub message_times: Vec<Option<i64>>,
    pub tool_tasks: Vec<ToolTaskInfo>,
    pub scroll_offset: usize,
    pub scroll_target: Option<usize>,
    pub status: AgentStatus,
    pub input: InputArea,
    /// History of submitted prompts, newest at the back. Used by
    /// `Up`/`Down` to recall previous messages.
    pub input_history: VecDeque<String>,
    /// Maximum number of retained history entries. Oldest get evicted
    /// when capacity is reached.
    pub input_history_capacity: usize,
    /// Buffer snapshot saved when the user first presses `Up` so the
    /// in-progress edit is restored on `Down` past the oldest recall.
    pub input_draft: Option<String>,
    /// `None` = editing the user's draft (no recall in progress).
    /// `Some(idx)` = displaying `input_history[idx]`. The first non-`Up`/
    /// `Down` keystroke collapses back to draft mode.
    pub input_recall: Option<usize>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    /// Tokens consumed by the most recent completed turn. Reset at the start
    /// of each turn (on `Requesting`) and updated when the final UsageUpdate
    /// delta arrives. The status bar shows these instead of the cumulative
    /// totals so the user can see per-turn cost at a glance.
    pub latest_turn_input_tokens: u64,
    pub latest_turn_output_tokens: u64,
    pub latest_turn_cache_read_tokens: u64,
    pub latest_turn_cache_creation_tokens: u64,
    /// Total prompt tokens billed for the latest turn, i.e.
    /// `input_tokens + cache_creation + cache_read`. This is the value
    /// that counts against the model's context window, so it powers the
    /// context-window progress bar.
    pub latest_turn_context_used: u64,
    pub input_mode: InputMode,
    /// Runtime-bound user messages awaiting acknowledgement. During an active
    /// turn, the Session commits them at its next safe iteration boundary,
    /// before another model request is built.
    pub pending_queue: VecDeque<PendingUserMessage>,
    /// When true, `clamp_scroll` forces offset to the bottom each frame.
    pub auto_scroll: bool,
    /// True while an incremental Ctrl+R history search is in progress.
    pub in_history_search: bool,
    /// The current Ctrl+R search query (typed by the user).
    pub history_search_query: String,
    /// Indices into `input_history` that match `history_search_query`,
    /// newest-first. Recomputed whenever the query changes.
    pub history_search_matches: Vec<usize>,
    /// Selected position within `history_search_matches` (0 = newest match).
    pub history_search_selected: usize,
    /// Snapshot of the input buffer saved when Ctrl+R starts, restored on Esc.
    pub history_search_draft: Option<String>,
    /// Cached total visual row count (updated every frame).
    pub content_line_count: usize,
    /// Per-message content version (parallel to `messages`). Bumped whenever
    /// the rendered output of that message would change (text append, usage
    /// update, etc.). The render cache compares these to decide which messages
    /// need re-rendering.
    pub msg_versions: Vec<u64>,
    /// Monotonic counter backing `msg_versions`; each push/mutation assigns the
    /// next value.
    msg_version_counter: u64,
    /// Per-message rendered-line cache (parallel to `messages`). Entry *i*
    /// holds the last rendered `Vec<Line>` for `messages[i]`.
    pub cached_msg_lines: Vec<Vec<Line<'static>>>,
    /// Visual row count for each cached message at the current terminal
    /// width. This metadata lets the renderer find the viewport without
    /// flattening the whole transcript every frame.
    pub cached_msg_row_counts: Vec<usize>,
    /// The `msg_versions[i]` value at which `cached_msg_lines[i]` was rendered.
    /// Zero means stale (never rendered).
    pub cached_msg_versions: Vec<u64>,
    /// Terminal width at which the per-message cache was built.
    pub cached_msg_width: u16,
    /// DisplaySettings.version at which cache was built; mismatch = invalidate.
    pub cached_display_version: u64,
    /// `theme::generation()` at which the cache was built. Cached lines bake
    /// in colors from the preset active at render time; mismatch = invalidate.
    pub cached_theme_gen: u64,
    /// Index of the assistant line currently being streamed, so incoming
    /// `UsageUpdate` events can be attributed to the right turn. Reset on each
    /// `Requesting` (one per LLM call); `None` for tool-only turns.
    pub streaming_assistant: Option<usize>,
    /// Monotonic frame counter, incremented each render tick while the agent
    /// is active (Requesting / Streaming). Drives loading animations.
    pub frame: u64,
    pub compact_state: CompactState,
    /// Agent task plan (updated via `update_plan` tool events).
    pub plan: PlanState,
    /// True when the user pressed Ctrl+C and we're waiting for the agent
    /// to actually abort. Drives the "cancelling…" status indicator.
    pub cancel_pending: bool,
}

/// Live state of an in-flight context compaction.
///
/// Fed by `AgentEvent::Compact` progress events; drives the status-bar
/// detail line and the compact preview block above the composer. The
/// backend guarantees a closed `CompactStart`/`CompactFinish` pair (also
/// on failure and on the too-short skip), so `is_compacting` always
/// returns to `false`.
#[derive(Debug, Default)]
pub struct CompactState {
    pub is_compacting: bool,
    /// Active pass's plan (trigger + head/tail split), from `CompactStart`.
    pub plan: Option<CompactPlan>,
    /// Latest phase tick of the active pass.
    pub phase: Option<CompactPhase>,
    /// Summary text accumulated from throttled `CompactSummaryDelta`s.
    pub summary: String,
    /// Wall-clock start of the active pass — drives the elapsed readout.
    pub started_at: Option<Instant>,
}

/// Terminal outcome of a compaction pass, kept as a transcript line.
#[derive(Debug, Clone)]
pub enum CompactResult {
    Done(CompactStats),
    Failed(String),
    /// Conversation was too short to compact.
    Skipped,
}

impl Default for AgentTabState {
    fn default() -> Self {
        Self {
            chat_viewport_height: 0,
            messages: Vec::new(),
            message_times: Vec::new(),
            tool_tasks: Vec::new(),
            scroll_offset: 0,
            scroll_target: None,
            status: AgentStatus::Idle,
            input: InputArea::new(),
            input_history: VecDeque::new(),
            input_history_capacity: 200,
            input_draft: None,
            input_recall: None,
            input_tokens: 0,
            output_tokens: 0,
            cache_read_tokens: 0,
            latest_turn_input_tokens: 0,
            latest_turn_output_tokens: 0,
            latest_turn_cache_read_tokens: 0,
            latest_turn_cache_creation_tokens: 0,
            latest_turn_context_used: 0,
            input_mode: InputMode::Browse,
            pending_queue: VecDeque::new(),
            auto_scroll: true,
            in_history_search: false,
            history_search_query: String::new(),
            history_search_matches: Vec::new(),
            history_search_selected: 0,
            history_search_draft: None,
            content_line_count: 0,
            msg_versions: Vec::new(),
            msg_version_counter: 0,
            cached_msg_lines: Vec::new(),
            cached_msg_row_counts: Vec::new(),
            cached_msg_versions: Vec::new(),
            cached_msg_width: 0,
            cached_display_version: 0,
            cached_theme_gen: 0,
            streaming_assistant: None,
            frame: 0,
            compact_state: CompactState::default(),
            plan: PlanState::default(),
            cancel_pending: false,
        }
    }
}

impl AgentTabState {
    /// Returns true when the user can type and send messages.
    /// Sending is allowed in any non-active state — Idle, Error, Cancelled,
    /// and Waiting all behave like "ready for new work". In Waiting the
    /// agent loop has exited (paused for a background task watcher); a new
    /// message will re-enter run_session immediately.
    pub fn can_send(&self) -> bool {
        !self.status.is_active() && !self.input.is_empty()
    }

    /// Returns true when the composer has text that can be sent into the
    /// runtime's pending-input flow while the agent is actively processing.
    /// When Waiting, the agent loop has exited, so messages go through
    /// immediately via `can_send` instead.
    pub fn can_enqueue(&self) -> bool {
        self.status.is_active() && !self.input.is_empty()
    }

    /// Number of messages waiting in the pending queue.
    #[allow(dead_code)] // used by tests; the live preview reads the texts
    pub fn pending_queue_len(&self) -> usize {
        self.pending_queue.len()
    }

    /// Track a runtime-bound user message until the Session acknowledges it.
    pub fn enqueue_pending(&mut self, text: String, rendered: bool) {
        self.pending_queue
            .push_back(PendingUserMessage { text, rendered });
    }

    /// Text for messages that still need to be promoted into the transcript.
    pub fn pending_queue_preview_texts(&self) -> Vec<String> {
        self.pending_queue
            .iter()
            .filter(|message| !message.rendered)
            .map(|message| message.text.clone())
            .collect()
    }

    /// Match a `UserMessageAcknowledged` event against a locally submitted
    /// message. Returns `false` for messages this tab did not submit.
    pub fn acknowledge_pending_message(&mut self, text: &str) -> bool {
        let Some(index) = self
            .pending_queue
            .iter()
            .position(|message| message.text == text)
        else {
            return false;
        };

        let message = self.pending_queue.remove(index).expect("index found above");
        if !message.rendered {
            self.push_user_message(message.text);
            if self.auto_scroll {
                self.scroll_to_bottom();
            }
        }
        true
    }

    /// Take the current input text and clear the input field.
    pub fn take_input(&mut self) -> String {
        let text = self.input.value();
        self.input.clear();
        text
    }

    /// Push a user message and a separator after the previous assistant response.
    pub fn push_user_message(&mut self, text: String) {
        self.push_line(ChatLine::User {
            text,
            ts: Some(now_ms()),
        });
    }

    // ── Per-message versioning helpers ──
    //
    // These keep `msg_versions` in lockstep with `messages` so the render
    // cache in `AgentLeaf` can skip re-rendering unchanged messages.

    /// Push a new chat line, assigning it a fresh content version.
    pub fn push_line(&mut self, line: ChatLine) {
        self.msg_version_counter = self.msg_version_counter.wrapping_add(1);
        self.messages.push(line);
        self.message_times
            .push(Some(chrono::Utc::now().timestamp_millis()));
        self.msg_versions.push(self.msg_version_counter);
        self.cached_msg_row_counts.push(0);
    }

    /// Feed one compaction progress event into the tab state.
    ///
    /// `CompactStart` resets the live view (plan, phase, summary buffer,
    /// elapsed clock); phase ticks and throttled summary deltas update it
    /// in place; `CompactFinish` closes the pass and appends a transcript
    /// line with the outcome. Preview bookkeeping only — the transcript
    /// line is the durable record.
    pub fn apply_compact_event(&mut self, event: CompactEvent) {
        match event {
            CompactEvent::CompactStart { plan, .. } => {
                self.compact_state = CompactState {
                    is_compacting: true,
                    plan,
                    phase: None,
                    summary: String::new(),
                    started_at: Some(Instant::now()),
                };
            }
            CompactEvent::CompactPhase { phase, .. } => {
                self.compact_state.phase = Some(phase);
            }
            CompactEvent::CompactSummaryDelta { text, .. } => {
                self.compact_state.summary.push_str(&text);
            }
            CompactEvent::CompactFinish { stats, error, .. } => {
                self.compact_state.is_compacting = false;
                self.compact_state.phase = None;
                let result = match (stats, error) {
                    (Some(stats), _) => CompactResult::Done(stats),
                    (None, Some(error)) => CompactResult::Failed(error),
                    (None, None) => CompactResult::Skipped,
                };
                self.push_line(ChatLine::Compact(result));
                if self.auto_scroll {
                    self.scroll_to_bottom();
                }
            }
        }
    }

    /// Replace the entire message list in one shot, keeping render caches and
    /// their metadata vectors in lockstep. Use this
    /// instead of assigning `messages` directly (e.g. when replaying history
    /// from storage).
    pub fn set_messages(&mut self, messages: Vec<ChatLine>) {
        let n = messages.len();
        self.msg_version_counter = self.msg_version_counter.wrapping_add(1);
        self.messages = messages;
        self.message_times = vec![None; n];
        self.msg_versions = (0..n).map(|_| self.msg_version_counter).collect();
        self.cached_msg_lines = vec![Vec::new(); n];
        self.cached_msg_row_counts = vec![0; n];
        self.cached_msg_versions = vec![0; n];
        self.content_line_count = n;
    }

    /// Bump the content version of the last message (its content mutated in place).
    fn bump_last_version(&mut self) {
        self.msg_version_counter = self.msg_version_counter.wrapping_add(1);
        if let Some(v) = self.msg_versions.last_mut() {
            *v = self.msg_version_counter;
        }
    }

    /// Bump the content version of the message at `idx`.
    fn bump_version_at(&mut self, idx: usize) {
        self.msg_version_counter = self.msg_version_counter.wrapping_add(1);
        if let Some(v) = self.msg_versions.get_mut(idx) {
            *v = self.msg_version_counter;
        }
    }

    /// Re-enable auto-scroll so the next `clamp_scroll` call pins to the bottom.
    pub fn scroll_to_bottom(&mut self) {
        self.scroll_target = None;
        self.auto_scroll = true;
    }

    pub fn scroll_by(&mut self, delta: i32) {
        let max = self
            .content_line_count
            .saturating_sub(self.chat_viewport_height as usize);
        let target = self.scroll_target.unwrap_or(self.scroll_offset);
        self.scroll_target = Some(target.saturating_add_signed(delta as isize).min(max));
        self.auto_scroll = false;
    }

    pub fn advance_scroll(&mut self) -> bool {
        let Some(target) = self.scroll_target else {
            return false;
        };
        let max = self
            .content_line_count
            .saturating_sub(self.chat_viewport_height as usize);
        let target = target.min(max);
        let distance = self.scroll_offset.abs_diff(target);
        if distance == 0 {
            self.scroll_target = None;
            return false;
        }
        let step = distance.div_ceil(4);
        if self.scroll_offset < target {
            self.scroll_offset += step;
        } else {
            self.scroll_offset -= step;
        }
        if self.scroll_offset == target {
            self.scroll_target = None;
        }
        true
    }

    /// Clamp scroll_offset based on content and viewport.
    /// When `auto_scroll` is true, forces offset to the maximum (bottom).
    pub fn clamp_scroll(&mut self, viewport_height: u16) {
        let total = self.content_line_count;
        let max_offset = total.saturating_sub(viewport_height as usize);
        if self.auto_scroll {
            self.scroll_offset = max_offset;
        } else {
            self.scroll_offset = self.scroll_offset.min(max_offset);
        }
    }
}

// ── Event → State mapping ──────────────────────────────

/// Apply an `AgentEvent` to `AgentTabState`, mutating the conversation view.
pub fn apply_event(state: &mut AgentTabState, event: AgentEvent) {
    match event {
        // ── Lifecycle status changes ──
        // The authoritative source for agent status. Emitted by the core
        // before the corresponding domain event (Requesting, Done, etc.).
        AgentEvent::LifecycleChanged(status) => {
            state.status = status;
        }
        AgentEvent::Requesting => {
            // A new LLM call begins — clear the streaming-assistant handle so
            // usage from this call isn't attributed to a prior turn's line.
            state.streaming_assistant = None;
            // NOTE: do NOT reset `latest_turn_*` here. Anthropic's streaming
            // protocol only emits the final input/cache counts on the last
            // UsageUpdate delta, so during a turn `input_tokens` is `None` and
            // any reset would leave the status bar blank. Keep the previous
            // turn's values visible until the new turn's final UsageUpdate
            // arrives (which will overwrite `latest_turn_*` in the UsageUpdate
            // branch below).
        }
        AgentEvent::TextDelta(text) => {
            // Append to last Assistant line, or create a new one
            let last_is_assistant = state
                .messages
                .last()
                .is_some_and(|l| matches!(l, ChatLine::Assistant { .. }));
            if last_is_assistant {
                if let Some(ChatLine::Assistant { text: s, .. }) = state.messages.last_mut() {
                    s.push_str(&text);
                }
                state.bump_last_version();
            } else {
                state.push_line(ChatLine::Assistant {
                    text,
                    usage: None,
                    ts: Some(now_ms()),
                });
                state.streaming_assistant = Some(state.messages.len() - 1);
            }
            // Only auto-scroll if the user hasn't manually scrolled away.
            if state.auto_scroll {
                state.scroll_to_bottom();
            }
        }
        AgentEvent::ThinkingDelta(text) => {
            let last_is_thinking = state
                .messages
                .last()
                .is_some_and(|l| matches!(l, ChatLine::Thinking(_)));
            if last_is_thinking {
                if let Some(ChatLine::Thinking(s)) = state.messages.last_mut() {
                    s.push_str(&text);
                }
                state.bump_last_version();
            } else {
                state.push_line(ChatLine::Thinking(text));
            }
            if state.auto_scroll {
                state.scroll_to_bottom();
            }
        }
        AgentEvent::UsageUpdate {
            input_tokens,
            output_tokens,
            cache_creation_input_tokens,
            cache_read_input_tokens,
        } => {
            // Attribute this turn's usage to the assistant line being streamed.
            // Overwriting handles multiple deltas within one stream (output_tokens
            // accumulates); tool-only turns have no assistant line and are skipped.
            if let Some(idx) = state.streaming_assistant {
                if let Some(ChatLine::Assistant { usage, .. }) = state.messages.get_mut(idx) {
                    *usage = Some(TurnUsage {
                        input_tokens,
                        output_tokens,
                        cache_read_input_tokens,
                    });
                }
                state.bump_version_at(idx);
            }
            // `input_tokens` is `Some` only on the final delta of a turn — at that
            // point output_tokens and cache_read_input_tokens also hold the
            // complete per-turn totals. Use this as the signal to capture
            // latest-turn usage (status bar) and update cumulative totals
            // (kept for future session-level display).
            if let Some(t) = input_tokens {
                state.latest_turn_input_tokens = t;
                state.latest_turn_output_tokens = output_tokens;
                state.latest_turn_cache_read_tokens = cache_read_input_tokens.unwrap_or(0);
                state.latest_turn_cache_creation_tokens = cache_creation_input_tokens.unwrap_or(0);
                // Anthropic's `input_tokens` is the count of NEW uncached
                // tokens. To get the full prompt size that counted against
                // the context window, add cached reads + cached writes.
                state.latest_turn_context_used = t
                    + state.latest_turn_cache_read_tokens
                    + state.latest_turn_cache_creation_tokens;
                state.input_tokens += t;
                state.output_tokens += output_tokens;
                if let Some(c) = cache_read_input_tokens {
                    state.cache_read_tokens += c;
                }
            }
        }
        AgentEvent::LlmResponse(_text) => {
            // The full aggregated response — we already have it via TextDelta.
            // No-op here; the assistant line was built incrementally.
        }
        AgentEvent::Thinking(_text) => {
            // Aggregated thinking block — already streamed via ThinkingDelta.
        }
        AgentEvent::ToolCall { name, input } => {
            state.push_line(ChatLine::ToolCall {
                name,
                input: input.to_string(),
            });
            if state.auto_scroll {
                state.scroll_to_bottom();
            }
        }
        AgentEvent::ToolResult { ok, content } => {
            state.push_line(ChatLine::ToolResult { ok, content });
            if state.auto_scroll {
                state.scroll_to_bottom();
            }
        }
        AgentEvent::ToolCallBackground {
            seq,
            name,
            target_agent,
        } => {
            state.push_line(ChatLine::ToolBackground {
                seq,
                name: name.clone(),
            });
            state.tool_tasks.push(ToolTaskInfo {
                seq,
                name,
                status: ToolTaskStatus::Running,
                target_agent,
            });
            if state.auto_scroll {
                state.scroll_to_bottom();
            }
        }
        AgentEvent::ToolBackgroundComplete { seq, ok } => {
            state.push_line(ChatLine::ToolResult {
                ok,
                content: format!("Background task #{seq} has completed"),
            });
            if let Some(task) = state.tool_tasks.iter_mut().find(|t| t.seq == seq) {
                task.status = ToolTaskStatus::Done { ok };
            }
            if state.auto_scroll {
                state.scroll_to_bottom();
            }
        }
        AgentEvent::Done => {
            state
                .tool_tasks
                .retain(|t| matches!(t.status, ToolTaskStatus::Running));
            state.push_line(ChatLine::Separator);
            if state.auto_scroll {
                state.scroll_to_bottom();
            }
        }
        AgentEvent::TurnAborted => {
            // User-initiated cancel. Distinct from Error — display a
            // neutral "cancelled" indicator, not a red error.
            state
                .tool_tasks
                .retain(|t| matches!(t.status, ToolTaskStatus::Running));
            state.push_line(ChatLine::Cancelled);
            if state.auto_scroll {
                state.scroll_to_bottom();
            }
        }
        AgentEvent::RetryableError {
            message,
            attempt,
            max_retries,
        } => {
            state.push_line(ChatLine::RetryableError {
                message,
                attempt,
                max_retries,
            });
            if state.auto_scroll {
                state.scroll_to_bottom();
            }
        }
        AgentEvent::Error(msg) => {
            state.push_line(ChatLine::Error(msg));
            if state.auto_scroll {
                state.scroll_to_bottom();
            }
        }
        AgentEvent::MessageInjected { text, origin } => {
            state.push_line(ChatLine::Injected {
                origin,
                text,
                ts: Some(now_ms()),
            });
            if state.auto_scroll {
                state.scroll_to_bottom();
            }
        }
        AgentEvent::UserMessageAcknowledged(text) => {
            state.acknowledge_pending_message(&text);
        }
        // Streaming protocol events — not surfaced directly to the chat view
        AgentEvent::TurnStarted { .. }
        | AgentEvent::TurnCompleted { .. }
        | AgentEvent::StreamStart { .. }
        | AgentEvent::ContentBlockStart { .. }
        | AgentEvent::ContentBlockStop { .. }
        | AgentEvent::StreamDelta { .. } => {}
        AgentEvent::Compact { event } => state.apply_compact_event(event),
        // Context lifecycle events — handled at the AppState level (these
        // need access to the full AgentSession, not just the chat view).
        AgentEvent::ContextActivated { .. } | AgentEvent::ContextList { .. } => {}
        AgentEvent::PlanUpdate {
            session_id: _,
            revision,
            update,
        } => {
            // Which sub-session's tab this lands on is decided by the
            // router in `runtime_events`; here we just apply the payload.
            state.plan = PlanState {
                steps: update.plan,
                revision,
            };
            if state.auto_scroll {
                state.scroll_to_bottom();
            }
        }
    }
}

/// Apply context lifecycle events to the full AppState (mutates the sole
/// context of the agent identified by `agent_idx`).
///
/// `agent_idx` is the leaf index that the event was routed to by agent
/// name. When it differs from `active_agent_idx` (e.g. a delegation
/// announces its context on a background agent), only the target agent's
/// context is touched — the foreground agent's view is untouched.
pub fn apply_context_event(state: &mut AppState, event: AgentEvent, agent_idx: usize) {
    let session = match state.sessions.get_mut(agent_idx) {
        Some(s) => s,
        None => return,
    };
    match event {
        AgentEvent::ContextList { context } => {
            // The agent's sole context. Preserve the existing tab_state
            // when the id matches so hydration never wipes a loaded
            // transcript.
            let old = session.context.take();
            session.context = match context {
                Some(info) => match old {
                    Some(old) if old.id == info.id => Some(AgentContext::from_info(info, old)),
                    _ => Some(AgentContext::new(info)),
                },
                None => old,
            };
        }
        AgentEvent::ContextActivated { id, title } => {
            // The backend activated (usually: just auto-created) the sole
            // context. Adopt it, migrating any pending messages sent before
            // the announcement.
            if session.context.as_ref().is_none_or(|c| c.id != id) {
                let mut context = AgentContext::new(agentik_types::ContextInfo {
                    id,
                    title: title.clone(),
                    created_at: chrono::Utc::now().timestamp_millis(),
                    last_active: chrono::Utc::now().timestamp_millis(),
                    telemetry: Default::default(),
                    parent_session_id: None,
                    fork_point_message_id: None,
                });
                if !session.pending_tab_state.messages.is_empty() {
                    context.tab_state = std::mem::take(&mut session.pending_tab_state);
                    tracing::debug!(
                        migrated = context.tab_state.messages.len(),
                        "migrated pending messages into new context"
                    );
                }
                session.context = Some(context);
            } else if title.is_some() {
                session.context.as_mut().expect("checked above").title = title;
            }
        }
        _ => {}
    }
}

// ── AppState ───────────────────────────────────────────

/// One running agent's UI state.
pub struct AgentSession {
    pub name: String,
    pub agent_id: uuid::Uuid,
    /// The agent's sole working context (see the backend's
    /// one-context-per-agent contract). `None` until the backend announces
    /// it via `ContextList` / `ContextActivated`.
    pub context: Option<AgentContext>,
    /// Per-agent buffer holding messages sent before the backend announces
    /// the context. When the context appears, the pending state migrates
    /// into it and this is cleared.
    ///
    /// This replaces the old shared `agent_tab_state` fallback, preventing
    /// messages from one agent leaking into another's UI.
    pub pending_tab_state: AgentTabState,
}

/// The agent's persistent working context — one conversation per agent.
/// Session-level naming survives for wire/persistence compatibility.
#[allow(dead_code)] // last_active/created_at/telemetry: context metadata for display
pub struct AgentContext {
    pub id: uuid::Uuid,
    pub title: Option<String>,
    /// Epoch-millis of the last activity in this context, as reported by
    /// the agent's session list.
    pub last_active: i64,
    /// Epoch-millis when this context was created.
    pub created_at: i64,
    pub telemetry: agentik_types::ContextTelemetry,
    /// Conversation-level state — chat history, token counts, scroll, etc.
    pub tab_state: AgentTabState,
    /// Set once a plan fetch has been spawned for this context, so
    /// repeated `ContextList` hydrations don't re-fetch.
    pub plan_requested: bool,
}

impl AgentContext {
    pub fn new(info: agentik_types::ContextInfo) -> Self {
        Self {
            id: info.id,
            title: info.title,
            last_active: info.last_active,
            created_at: info.created_at,
            telemetry: info.telemetry,
            tab_state: AgentTabState::default(),
            plan_requested: false,
        }
    }

    /// Refresh metadata from a `ContextInfo`, keeping the loaded
    /// `tab_state` (transcript, scroll, caches) intact.
    pub fn from_info(info: agentik_types::ContextInfo, old: Self) -> Self {
        Self {
            id: info.id,
            title: info.title,
            last_active: info.last_active,
            created_at: info.created_at,
            telemetry: info.telemetry,
            tab_state: old.tab_state,
            plan_requested: old.plan_requested,
        }
    }
}

/// Global display preferences affecting how chat lines are rendered.
/// Persisted in the `settings` table.
#[derive(Debug, Clone, Default)]
pub struct DisplaySettings {
    pub collapse_thinking: bool,
    pub collapse_tool_calls: bool,
    pub collapse_tool_results: bool,
    /// Chat-only view: drop every non-dialogue transcript line entirely
    /// (thinking, tool calls/results, retries, compaction notices) instead
    /// of rendering a collapsed placeholder for it.
    pub chat_only: bool,
    /// Monotonic counter bumped on every toggle. Used by the render cache
    /// to invalidate all cached lines when display settings change.
    pub version: u64,
}

impl DisplaySettings {
    pub fn toggle_thinking(&mut self) {
        self.collapse_thinking = !self.collapse_thinking;
        self.version = self.version.wrapping_add(1);
    }
    pub fn toggle_tool_calls(&mut self) {
        self.collapse_tool_calls = !self.collapse_tool_calls;
        self.version = self.version.wrapping_add(1);
    }
    pub fn toggle_tool_results(&mut self) {
        self.collapse_tool_results = !self.collapse_tool_results;
        self.version = self.version.wrapping_add(1);
    }
    pub fn toggle_chat_only(&mut self) {
        self.chat_only = !self.chat_only;
        self.version = self.version.wrapping_add(1);
    }
}

/// Model info shown in the status bar: spec, context window, and the
/// reasoning effort this agent's next request would send (absent for
/// non-thinking models).
#[derive(Debug, Clone, PartialEq)]
pub struct ModelDisplay {
    pub spec: String,
    pub context_length: u64,
    pub reasoning_effort: Option<String>,
}

/// One live agent instance in the daemon's registry — the TUI's mirror of
/// the host's agent table, maintained from host events. Deliberately
/// independent of [`AgentSession`]: a live agent needs no open leaf, and
/// an open leaf survives its agent's idle-TTL passivation (virtual-actor
/// mode) — the leaf goes dormant until a message re-activates it.
#[derive(Debug, Clone)]
pub struct LiveAgent {
    pub name: String,
    pub agent_id: uuid::Uuid,
    pub status: AgentStatus,
}

/// State container for the TUI.
#[derive(Default)]
pub struct AppState {
    /// All open agent leaves (view windows). `sessions[active_agent_idx]`
    /// is the one displayed in the workspace and receives user input.
    /// Leaves open only by user action or the initial view — tool-spawned
    /// children never open one.
    pub sessions: Vec<AgentSession>,
    pub active_agent_idx: usize,
    /// Mirror of the daemon's live agent registry (from host events).
    /// Under virtual-actor mode this waxes and wanes with idle-TTL
    /// passivation while `sessions` stays untouched.
    pub live_agents: Vec<LiveAgent>,
    /// Set once any leaf has been opened (initial view or user action).
    /// After that, reconcile/hydrate never auto-opens leaves again.
    pub opened_leaf: bool,
    /// Available agent kinds (from the daemon snapshot).
    pub profiles: Vec<agentik_core::AgentKind>,
    /// Legacy single-agent tab state — kept for backward-compat with
    /// existing code that hasn't been migrated yet. When `sessions` is
    /// non-empty, the active session's `tab_state` is used instead.
    pub agent_tab_state: AgentTabState,
    pub model_config_state: crate::widgets::model_config_widget::ModelConfigState,
    pub embedding_config_state: crate::widgets::embedding_config_widget::EmbeddingConfigState,
    pub command_palette: crate::widgets::command_palette::CommandPaletteState,
    /// Bounded page of stored identities (GET /storage/agents) backing
    /// the unified agents popup's resume section. Refreshed on popup
    /// open and on search; identities outside the page are still live
    /// in the daemon's registry mirror.
    pub stored_records: Vec<agentik_core::storage::AgentRecord>,
    /// Terminal area of the last rendered frame. Used by mouse handlers for
    /// hit-testing (e.g. the tab-bar collapse stub). Refreshed every render.
    pub last_frame_area: ratatui::layout::Rect,
    pub name_input: crate::widgets::name_input::NameInputState,
    /// Message picker popup ("Copy message"). Lists text-bearing
    /// messages from the active session and lets the user copy one to the
    /// system clipboard.
    pub message_picker: crate::widgets::message_picker::MessagePickerState,
    /// Agents popup (Ctrl+T): picker-style switcher over running agents.
    pub agents_popup: crate::widgets::agents_popup::AgentsPopupState,
    /// Plan popup (<leader>p): the active agent's task plan.
    pub plan_popup: crate::widgets::plan_popup::PlanPopupState,
    /// Tasks popup (<leader>T): the active agent's background tool tasks.
    pub tasks_popup: crate::widgets::tasks_popup::TasksPopupState,
    /// Agents-popup model quick-picker (m / M).
    pub agent_model_picker: crate::widgets::agent_model_picker::AgentModelPickerState,
    /// Agents-panel effort quick-picker (E, bulk).
    pub agent_effort_picker: crate::widgets::agent_effort_picker::AgentEffortPickerState,
    /// Pending bulk operation awaiting the shared y/n confirmation popup.
    pub bulk_confirm: Option<BulkConfirm>,
    /// Transient toast notifications (success / error / info / warning).
    /// Auto-dismiss after a variant-specific timeout.
    pub toasts: crate::widgets::toast::ToastManager,
    /// Agent kind selected from the picker, waiting for the user to enter a
    /// name. When `Some`, the name input popup is shown.
    pub pending_profile: Option<agentik_core::AgentKind>,
    /// Bibliography popup visibility plus its display snapshot.
    pub bibliography_visible: bool,
    pub bibliography_state: crate::widgets::bibliography::BibliographyState,
    /// Monotonic tokens used to discard stale async snapshot/detail replies.
    pub bibliography_snapshot_token: u64,
    pub bibliography_detail_token: u64,
    /// Wiki knowledge-base browser overlay state and request tokens.
    pub wiki_browser: crate::widgets::wiki_browser::WikiBrowserState,
    pub wiki_list_token: u64,
    pub wiki_detail_token: u64,
    /// Model config popup visibility.
    pub model_config_visible: bool,
    /// HPC (Slurm) site panel state and visibility.
    pub hpc_panel: crate::widgets::hpc_panel_widget::HpcPanelState,
    pub acp_panel: crate::widgets::acp_panel_widget::AcpPanelState,
    /// VFS browser overlay (browse + preview + file management).
    pub vfs_browser: crate::widgets::vfs_browser::VfsBrowserState,
    pub embedding_config_visible: bool,
    /// Per-agent runtime config popup state.
    pub agent_config: crate::widgets::agent_config_widget::AgentConfigState,
    /// Interactive DAG view visibility.
    pub dag_view_visible: bool,
    /// Latest structured DAG snapshot. `None` while the first load is running.
    pub dag_snapshot: Option<dag_core::dag::DagTuiSnapshot>,
    /// Selection/viewport state for [`crate::widgets::dag_view::DagTuiWidget`].
    pub dag_view_state: crate::widgets::dag_view::DagViewState,
    /// Last DAG snapshot load error, shown inside the DAG overlay.
    pub dag_view_error: Option<String>,
    /// Stage-model flow overlay visibility (Ctrl+G).
    pub flow_view_visible: bool,
    /// Latest flow view (authored flow + last run summary), if loaded.
    pub flow_view: Option<data_engine::flow::FlowView>,
    /// Last flow view load error.
    pub flow_view_error: Option<String>,
    /// Scroll offset of the flow overlay.
    pub flow_view_scroll: usize,
    /// Global display preferences (collapse thinking/tool blocks).
    pub display_settings: DisplaySettings,
    /// Active default model as `provider:model`. Resolved and built by the
    /// gateway daemon — the thin-client TUI never constructs `Model`s.
    pub active_model_spec: Option<String>,
    /// Status-bar fallback when no agent is active: the active default
    /// model's display info.
    pub active_model_display: Option<ModelDisplay>,
    /// When `true`, the delete-active-agent confirmation popup is shown.
    /// The user must press 'y' or Enter to confirm, 'n' or Esc to cancel.
    pub delete_agent_confirm: bool,
    /// When `Some(name)`, the next [`HostEvent::AgentRegistered`] whose
    /// short name matches will steal focus to the newly-created leaf.
    /// Set when the user explicitly invokes `spawn_agent_from_profile`
    /// (via the agent picker or the profile picker + name input). Cleared
    /// after the matching registration arrives, on spawn failure, or on
    /// pick-list close so stale flags never mis-route focus.
    pub pending_focus_agent_name: Option<String>,
}

impl AppState {
    /// Returns a mutable reference to the active agent's context tab state.
    /// If the active agent exists but its context is not announced yet
    /// (before the first `ContextActivated` / `ContextList`), returns that
    /// agent's `pending_tab_state` so messages are buffered per-agent
    /// without cross-contamination. If no agent exists at all, returns the
    /// legacy `agent_tab_state` (never displayed — the workspace renders an
    /// empty state).
    pub fn active_tab_state_mut(&mut self) -> &mut AgentTabState {
        if let Some(session) = self.sessions.get_mut(self.active_agent_idx) {
            if let Some(context) = session.context.as_mut() {
                return &mut context.tab_state;
            }
            return &mut session.pending_tab_state;
        }
        &mut self.agent_tab_state
    }

    /// Returns an immutable reference to the active agent's context tab
    /// state.
    pub fn active_tab_state(&self) -> &AgentTabState {
        if let Some(session) = self.sessions.get(self.active_agent_idx) {
            if let Some(context) = session.context.as_ref() {
                return &context.tab_state;
            }
            return &session.pending_tab_state;
        }
        &self.agent_tab_state
    }

    /// Returns the status of the active session (or Idle if none).
    pub fn active_status(&self) -> AgentStatus {
        self.active_tab_state().status
    }

    // ── Live-registry mirror ──────────────────────────────────────────

    /// Insert or refresh a live agent entry (idempotent by full path).
    pub fn upsert_live_agent(&mut self, name: &str, agent_id: uuid::Uuid, status: AgentStatus) {
        if let Some(entry) = self.live_agents.iter_mut().find(|e| e.name == name) {
            entry.agent_id = agent_id;
            entry.status = status;
        } else {
            self.live_agents.push(LiveAgent {
                name: name.to_string(),
                agent_id,
                status,
            });
        }
    }

    /// Drop a live agent entry (passivation or real unregistration).
    pub fn remove_live_agent(&mut self, name: &str) {
        self.live_agents.retain(|e| e.name != name);
    }

    /// Refresh a live agent's status (host `AgentStatusChanged` frames).
    pub fn set_live_status(&mut self, name: &str, status: AgentStatus) {
        if let Some(entry) = self.live_agents.iter_mut().find(|e| e.name == name) {
            entry.status = status;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_queue_tracks_runtime_acknowledgements() {
        let mut ts = AgentTabState::default();
        assert_eq!(ts.pending_queue_len(), 0);
        assert!(ts.pending_queue_preview_texts().is_empty());

        ts.enqueue_pending("hello".into(), false);
        ts.enqueue_pending("rendered".into(), true);
        assert_eq!(ts.pending_queue_len(), 2);
        assert_eq!(ts.pending_queue_preview_texts(), vec!["hello"]);

        apply_event(&mut ts, AgentEvent::UserMessageAcknowledged("hello".into()));
        assert_eq!(ts.pending_queue_len(), 1);
        assert!(matches!(
            ts.messages.last(),
            Some(ChatLine::User { text, .. }) if text == "hello"
        ));

        apply_event(
            &mut ts,
            AgentEvent::UserMessageAcknowledged("rendered".into()),
        );
        assert_eq!(ts.pending_queue_len(), 0);
        assert_eq!(ts.messages.len(), 1);
    }

    #[test]
    fn external_injected_message_still_renders() {
        let mut ts = AgentTabState::default();
        apply_event(
            &mut ts,
            AgentEvent::MessageInjected {
                text: "external".into(),
                origin: agentik_types::MessageOrigin::agent("/root/peer"),
            },
        );

        assert_eq!(ts.pending_queue_len(), 0);
        assert!(matches!(
            ts.messages.last(),
            Some(ChatLine::Injected {
                text,
                origin: agentik_types::MessageOrigin::Agent { .. },
                ts: _,
            }) if text == "external"
        ));
    }

    #[test]
    fn can_send_vs_can_enqueue() {
        let mut ts = AgentTabState::default();
        // Idle + empty → neither
        assert!(!ts.can_send());
        assert!(!ts.can_enqueue());

        // Idle + text → can send (immediate), NOT enqueue
        ts.input.insert_str("hi");
        assert!(ts.can_send());
        assert!(!ts.can_enqueue());

        // Running + text → can enqueue only
        ts.status = AgentStatus::Streaming;
        assert!(!ts.can_send());
        assert!(ts.can_enqueue());

        // Running + empty → neither
        ts.input.clear();
        assert!(!ts.can_send());
        assert!(!ts.can_enqueue());

        // Error + text → can send (retry), NOT enqueue — Error is a
        // soft-terminal state; the user should be able to send immediately.
        ts.status = AgentStatus::Error;
        ts.input.insert_str("retry");
        assert!(ts.can_send());
        assert!(!ts.can_enqueue());

        // Waiting + text → can send directly — the agent loop has exited
        // (paused for a background task watcher). A new message re-enters
        // run_session immediately, just like Idle/Cancelled.
        ts.status = AgentStatus::Waiting;
        assert!(ts.can_send());
        assert!(!ts.can_enqueue());
    }

    #[test]
    fn apply_done_does_not_reset_status_under_unified_contract() {
        // Under the unified lifecycle contract, the core layer emits
        // `LifecycleChanged(Idle)` as the authoritative status event before
        // `Done`. `apply_event(Done)` itself must NOT touch `status` — that
        // would clobber an error state emitted via `LifecycleChanged(Error)`.
        let mut ts = AgentTabState::default();
        ts.status = AgentStatus::Streaming;
        apply_event(&mut ts, AgentEvent::Done);
        assert_eq!(ts.status, AgentStatus::Streaming);

        // `LifecycleChanged` is the only path that mutates `status`.
        apply_event(&mut ts, AgentEvent::LifecycleChanged(AgentStatus::Idle));
        assert_eq!(ts.status, AgentStatus::Idle);
        assert_eq!(ts.pending_queue_len(), 0);
    }
}
