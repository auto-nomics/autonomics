//! Per-request model routing — the seam between the agent loop and a
//! multi-model strategy group.
//!
//! The agent loop owns the *policy* (one selection per user turn, the
//! member stays for the tool loop inside that turn, failover shares the
//! `max_retries` budget, no switch once output was published). A
//! [`ModelRouter`] owns the *mechanics*: which members exist, whether they
//! are eligible for the upcoming request, and which one the group's
//! strategy picks. The runtime crate supplies the group implementation;
//! an agent without a router behaves exactly as before (one fixed model).

use std::sync::Arc;
use std::time::Duration;

/// A sized handle to a router. The slot's `Arc` pointee must be `Sized`,
/// which a bare trait object is not.
#[derive(Clone)]
pub struct RouterHandle(Arc<dyn ModelRouter>);

impl std::ops::Deref for RouterHandle {
    type Target = dyn ModelRouter;

    fn deref(&self) -> &Self::Target {
        self.0.as_ref()
    }
}

/// A hot-swappable router slot: empty means "plain model".
pub type RouterSlot = arc_swap::ArcSwapOption<RouterHandle>;

/// Where an agent publishes its current [`RouteInfo`].
pub type RouteCell = arc_swap::ArcSwapOption<RouteInfo>;

/// Install (or, with `None`, remove) an agent's router. Takes effect on
/// the agent's next model request.
pub fn set_router(slot: &RouterSlot, router: Option<Arc<dyn ModelRouter>>) {
    slot.store(router.map(|router| Arc::new(RouterHandle(router))));
}

use agentik_sdk::model::Model;
use async_trait::async_trait;

/// What the upcoming request needs from a model.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RequestNeeds {
    /// Number of tool definitions sent with the request.
    pub tool_count: usize,
    /// Number of image blocks in the context.
    pub image_count: usize,
    /// Best estimate of input tokens (system prompt + context).
    pub input_tokens: u64,
}

/// The first requirement a model cannot satisfy, or `None` when the model
/// is eligible for `needs`. Shared by the loop (re-validating the sticky
/// member) and by routers (filtering candidates) so both agree.
pub fn missing_capability(model: &Model, needs: &RequestNeeds) -> Option<&'static str> {
    let info = &model.model_info;
    if needs.tool_count > 0 && !info.supports_function_calling {
        return Some("tool calling");
    }
    if needs.image_count > 0 && !info.vision_ability {
        return Some("vision");
    }
    if info.context_length > 0 {
        // Reserve half the window at most for the output.
        let output = info.max_output_tokens.min(info.context_length / 2);
        if needs.input_tokens.saturating_add(output) > info.context_length {
            return Some("context window");
        }
    }
    None
}

/// Why a request runs on a different member than the previous one. Decided
/// by the agent loop — only it knows whether the previous member failed or
/// stopped qualifying.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwitchReason {
    /// First request of the turn.
    Initial,
    /// The previous member failed with a recoverable error.
    Failover,
    /// The sticky member no longer satisfies the request.
    Ineligible { requirement: &'static str },
}

impl SwitchReason {
    /// The reason for leaving `previous`, given what happened to it.
    pub fn for_request(previous: bool, failed: bool, requirement: Option<&'static str>) -> Self {
        if !previous {
            Self::Initial
        } else if failed {
            Self::Failover
        } else {
            Self::Ineligible {
                requirement: requirement.unwrap_or("the request's requirements"),
            }
        }
    }

    pub fn detail(&self) -> String {
        match self {
            Self::Initial => "turn start".to_string(),
            Self::Failover => "previous member failed".to_string(),
            Self::Ineligible { requirement } => {
                format!("previous member lacks {requirement}")
            }
        }
    }
}

impl std::fmt::Display for SwitchReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.detail())
    }
}

impl RouteFailure {
    /// Classify a retryable request error on `member`.
    pub fn of(member: &str, error: &agentik_types::AnthropicError) -> Self {
        Self {
            member: member.to_string(),
            detail: error.to_string(),
            retry_after: None,
        }
    }
}

/// How a request on `member` ended. Recoverable failures are the only
/// ones reported — parameter errors never reach a router.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteFailure {
    pub member: String,
    pub detail: String,
    /// Upstream-provided wait hint, when the provider sent one.
    pub retry_after: Option<Duration>,
}

/// One request's input to [`ModelRouter::select`].
pub struct RouteRequest<'a> {
    pub needs: RequestNeeds,
    /// The member the turn is currently pinned to. Ineligible or failed
    /// for this request — it must not be returned again.
    pub sticky: Option<&'a str>,
    /// Members already attempted in the current inference.
    pub tried: &'a [String],
}

/// The router could not offer a member.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteUnavailable {
    pub message: String,
    /// Time until the earliest cooled-down member becomes eligible again.
    /// `None` when waiting would not help (no member satisfies the
    /// request at all).
    pub earliest_retry: Option<Duration>,
}

/// A member chosen for the upcoming request.
pub struct RouteDecision {
    pub model: Model,
    pub group_id: String,
    pub group_name: String,
    /// `provider:model` of the chosen member.
    pub member: String,
}

/// The member a turn is pinned to, as the agent loop keeps it.
pub(crate) struct TurnRoute {
    pub(crate) group_name: String,
    pub(crate) member: String,
    pub(crate) model: Arc<Model>,
}

/// The member a turn is running on — what the embedder reads to show
/// "configured group → actual model" and why the member changed. Lives in
/// [`RouterSlot`]'s sibling on the agent core and is rewritten whenever
/// routing picks a different member.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteInfo {
    pub group_id: String,
    pub group_name: String,
    /// `provider:model` of the member.
    pub member: String,
    /// Human-readable reason this member replaced the previous one.
    pub reason: String,
    /// 1-based attempt number within the inference that selected it.
    pub attempt: u32,
    /// Bumped on every change; lets observers skip unchanged reads.
    pub seq: u64,
    // Facts about the member the status endpoints report; copied so a
    // reader needs no access to the model itself.
    pub context_length: u64,
    pub supports_thinking: bool,
    pub thinking_required: bool,
    pub thinking_enabled: bool,
}

#[async_trait]
pub trait ModelRouter: Send + Sync {
    /// Choose the member for one request. Candidates exclude `sticky`
    /// and `tried`; the sticky member is passed only when it cannot be
    /// reused, so a router never has to special-case it.
    async fn select(&self, request: RouteRequest<'_>) -> Result<RouteDecision, RouteUnavailable>;

    /// Record a recoverable failure for `failure.member` (shared cooldown
    /// state lives behind the router, across every agent using the model).
    async fn report_failure(&self, failure: &RouteFailure);
}

#[async_trait]
impl ModelRouter for RouterHandle {
    async fn select(&self, request: RouteRequest<'_>) -> Result<RouteDecision, RouteUnavailable> {
        self.0.select(request).await
    }

    async fn report_failure(&self, failure: &RouteFailure) {
        self.0.report_failure(failure).await
    }
}
