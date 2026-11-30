//! The runtime's strategy-group router — the [`ModelRouter`] behind a
//! `group:<id>` model selection.
//!
//! Split so the decision itself is pure and testable: [`narrow`] filters
//! the group's members down to the ones that may serve a request, and
//! [`choose`] applies the group's strategy to what is left. [`PoolRouter`]
//! is the thin async shell around them that reads the group snapshot and
//! shares [`Cooldowns`] with every other router in the process.
//!
//! Two exclusion sets answer different questions and are kept apart:
//! the request's `tried`/`sticky` name members this *inference* must not
//! reuse, while a cooldown records that a model misbehaved *recently* and
//! steers every agent away from it until it expires.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agentik_core::model_router::{
    ModelRouter, RequestNeeds, RouteDecision, RouteFailure, RouteRequest, RouteUnavailable,
    missing_capability,
};
use async_trait::async_trait;

use crate::model_actor::{GroupRuntime, ModelHandle, ResolvedMember};
use crate::model_bootstrap::GroupStrategy;

/// Cooldown applied to a member whose failure carried no upstream hint
/// (a rate limit without Retry-After, a transient server fault).
pub const DEFAULT_COOLDOWN: Duration = Duration::from_secs(30);

/// A model barred from selection until its entry expires. Keyed by
/// `(provider, model)` so every group — and every agent — agrees that the
/// same deployment is cooling down.
#[derive(Default)]
pub struct Cooldowns {
    until: Mutex<HashMap<(String, String), Instant>>,
}

impl Cooldowns {
    pub fn mark(&self, provider: &str, model: &str, until: Instant) {
        self.until
            .lock()
            .expect("cooldown mutex poisoned")
            .insert((provider.to_string(), model.to_string()), until);
    }

    /// Time left on `model`'s cooldown, if it has not expired yet.
    pub fn remaining(&self, provider: &str, model: &str, now: Instant) -> Option<Duration> {
        self.until
            .lock()
            .expect("cooldown mutex poisoned")
            .get(&(provider.to_string(), model.to_string()))
            .filter(|until| **until > now)
            .map(|until| until.saturating_duration_since(now))
    }
}

/// Source of the `0.0..1.0` roll weighted selection samples with.
pub trait RandomSource: Send + Sync {
    fn unit(&self) -> f64;
}

/// Process-seeded xorshift: no dependency, uniform enough for splitting
/// traffic, and different on every daemon start.
pub struct SystemRandom {
    state: AtomicU64,
}

impl SystemRandom {
    pub fn new() -> Self {
        use std::hash::{BuildHasher, Hash, Hasher};
        // `RandomState` is freshly seeded per process; hash a constant to
        // get a non-zero 64-bit seed from it.
        let seed =
            std::collections::hash_map::RandomState::new().hash_one(0x9e37_79b9_7f4a_7c15_u128);
        Self {
            state: AtomicU64::new(seed | 1),
        }
    }
}

impl Default for SystemRandom {
    fn default() -> Self {
        Self::new()
    }
}

impl RandomSource for SystemRandom {
    fn unit(&self) -> f64 {
        let mut x = self.state.load(Ordering::Relaxed);
        loop {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            match self.state.compare_exchange(
                self.state.load(Ordering::Relaxed),
                x,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(current) => x = current,
            }
        }
        // Top 53 bits: exactly representable in an f64, in [0, 1).
        f64::from_bits((x >> 11) | 0x3ff0_0000_0000_0000) - 1.0
    }
}

/// A member that passed every filter.
pub(crate) struct Candidate<'a> {
    pub member: &'a ResolvedMember,
    pub weight: u32,
}

/// Why no candidate survived, for the diagnostic error.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Blocked {
    /// At least one member is merely cooling down; waiting helps.
    Cooling { earliest_retry: Duration },
    /// Members exist but none qualifies (or the group has no resolvable
    /// member at all); waiting would not change anything.
    Unqualifying,
}

/// Filter `members` to those allowed to take the request.
///
/// A member is out when it is the sticky member, already tried in this
/// inference, lacks a capability the request needs, or is cooling down.
pub(crate) fn narrow<'a>(
    members: &'a [ResolvedMember],
    sticky: Option<&str>,
    tried: &[String],
    needs: &RequestNeeds,
    cooldowns: &Cooldowns,
    now: Instant,
) -> Result<Vec<Candidate<'a>>, Blocked> {
    let mut candidates = Vec::new();
    let mut earliest_retry: Option<Duration> = None;
    for member in members {
        if sticky == Some(member.spec().as_str())
            || tried.iter().any(|tried| tried == &member.spec())
        {
            continue;
        }
        if missing_capability(&member.model, needs).is_some() {
            continue;
        }
        if let Some(remaining) = cooldowns.remaining(&member.provider_name, &member.model_name, now)
        {
            earliest_retry =
                Some(earliest_retry.map_or(remaining, |current| current.min(remaining)));
            continue;
        }
        candidates.push(Candidate {
            member,
            weight: member.weight,
        });
    }
    match (candidates.is_empty(), earliest_retry) {
        (true, Some(earliest_retry)) => Err(Blocked::Cooling { earliest_retry }),
        (true, None) => Err(Blocked::Unqualifying),
        (false, _) => Ok(candidates),
    }
}

/// Apply the group's strategy to the surviving candidates. `roll` is the
/// `0.0..1.0` sample weighted selection consumes.
pub(crate) fn choose<'a>(
    strategy: GroupStrategy,
    candidates: &[Candidate<'a>],
    roll: f64,
) -> Option<&'a ResolvedMember> {
    match strategy {
        GroupStrategy::Failover => candidates.first().map(|candidate| candidate.member),
        GroupStrategy::Weighted => {
            let total: u64 = candidates
                .iter()
                .map(|candidate| u64::from(candidate.weight))
                .sum();
            if total == 0 {
                return None;
            }
            let mut threshold = roll.clamp(0.0, 0.999_999) * total as f64;
            candidates
                .iter()
                .find(|candidate| {
                    threshold -= candidate.weight as f64;
                    threshold < 0.0
                })
                .map(|candidate| candidate.member)
        }
    }
}

/// The [`ModelRouter`] for one strategy group.
pub struct PoolRouter {
    models: ModelHandle,
    group_id: String,
    cooldowns: Arc<Cooldowns>,
    random: Box<dyn RandomSource>,
}

impl PoolRouter {
    pub fn new(models: ModelHandle, group_id: String, cooldowns: Arc<Cooldowns>) -> Self {
        Self {
            models,
            group_id,
            cooldowns,
            random: Box::new(SystemRandom::new()),
        }
    }

    fn unavailable(group: &GroupRuntime, tried: &[String], blocked: Blocked) -> RouteUnavailable {
        let tried_label = if tried.is_empty() {
            String::new()
        } else {
            format!(" (tried: {})", tried.join(", "))
        };
        match blocked {
            Blocked::Cooling { earliest_retry } => RouteUnavailable {
                message: format!(
                    "every member of model group `{}` is cooling down{tried_label}",
                    group.name
                ),
                earliest_retry: Some(earliest_retry),
            },
            Blocked::Unqualifying => RouteUnavailable {
                message: if group.members.is_empty() {
                    format!(
                        "model group `{}` has no member that resolves against the current catalogue",
                        group.name
                    )
                } else {
                    format!(
                        "no member of model group `{}` can serve this request{tried_label}",
                        group.name
                    )
                },
                earliest_retry: None,
            },
        }
    }
}

#[async_trait]
impl ModelRouter for PoolRouter {
    async fn select(&self, request: RouteRequest<'_>) -> Result<RouteDecision, RouteUnavailable> {
        // Fresh snapshot per selection: group edits and catalogue changes
        // apply from the next turn on.
        let group = self
            .models
            .load_group(&self.group_id)
            .await
            .map_err(|message| RouteUnavailable {
                message,
                earliest_retry: None,
            })?;
        let candidates = narrow(
            &group.members,
            request.sticky,
            request.tried,
            &request.needs,
            &self.cooldowns,
            Instant::now(),
        )
        .map_err(|blocked| Self::unavailable(&group, request.tried, blocked))?;
        let chosen = choose(group.strategy, &candidates, self.random.unit())
            .ok_or_else(|| Self::unavailable(&group, request.tried, Blocked::Unqualifying))?;
        Ok(RouteDecision {
            model: chosen.model.clone(),
            group_id: group.id.clone(),
            group_name: group.name.clone(),
            member: chosen.spec(),
        })
    }

    async fn report_failure(&self, failure: &RouteFailure) {
        let Some((provider, model)) = failure.member.rsplit_once(':') else {
            return;
        };
        // Upstream hint first; otherwise the default cooldown.
        let until = Instant::now() + failure.retry_after.unwrap_or(DEFAULT_COOLDOWN);
        self.cooldowns.mark(provider, model, until);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_bootstrap::GroupStrategy;
    use agentik_sdk::model::ModelInfo;

    fn dummy_model_info(name: &str) -> ModelInfo {
        let mut info = ModelInfo::default();
        info.model_name = name.into();
        info.vision_ability = true;
        info.supports_function_calling = true;
        info
    }
    use agentik_sdk::provider::client::MockApiClient;

    fn member(
        provider: &str,
        name: &str,
        weight: u32,
        adjust: impl FnOnce(&mut agentik_sdk::model::ModelInfo),
    ) -> ResolvedMember {
        let mut info = dummy_model_info(name);
        info.context_length = 200_000;
        info.max_output_tokens = 8_000;
        adjust(&mut info);
        ResolvedMember {
            provider_name: provider.into(),
            model_name: name.into(),
            weight,
            model: agentik_sdk::model::Model::with_client(info, MockApiClient::new()),
        }
    }

    fn spec(provider: &str, name: &str) -> String {
        format!("{provider}:{name}")
    }

    fn choose_spec(
        strategy: GroupStrategy,
        members: &[ResolvedMember],
        roll: f64,
    ) -> Option<String> {
        let candidates = members
            .iter()
            .map(|member| Candidate {
                member,
                weight: member.weight,
            })
            .collect::<Vec<_>>();
        choose(strategy, &candidates, roll).map(|m| m.spec())
    }

    #[test]
    fn failover_takes_the_first_healthy_member_in_order() {
        let members = vec![
            member("local", "small", 1, |_| {}),
            member("cloud", "big", 1, |_| {}),
        ];
        assert_eq!(
            choose_spec(GroupStrategy::Failover, &members, 0.99).as_deref(),
            Some("local:small")
        );
    }

    #[test]
    fn weighted_split_follows_relative_weights() {
        // 3:1 — about three of four new turns land on the first member.
        let members = vec![
            member("a", "heavy", 3, |_| {}),
            member("b", "light", 1, |_| {}),
        ];
        let picks: Vec<Option<String>> = [0.0, 0.24, 0.74, 0.75, 0.99]
            .iter()
            .map(|roll| choose_spec(GroupStrategy::Weighted, &members, *roll))
            .collect();
        assert_eq!(
            picks,
            vec![
                Some("a:heavy".into()),
                Some("a:heavy".into()),
                Some("a:heavy".into()),
                Some("b:light".into()),
                Some("b:light".into()),
            ]
        );
    }

    #[test]
    fn weighted_with_equal_weights_is_uniform() {
        let members = vec![member("a", "one", 1, |_| {}), member("b", "two", 1, |_| {})];
        assert_eq!(
            choose_spec(GroupStrategy::Weighted, &members, 0.49).as_deref(),
            Some("a:one")
        );
        assert_eq!(
            choose_spec(GroupStrategy::Weighted, &members, 0.51).as_deref(),
            Some("b:two")
        );
    }

    #[test]
    fn weighted_ignores_member_order() {
        let members = vec![
            member("a", "light", 1, |_| {}),
            member("b", "heavy", 3, |_| {}),
        ];
        assert_eq!(
            choose_spec(GroupStrategy::Weighted, &members, 0.5).as_deref(),
            Some("b:heavy")
        );
    }

    #[test]
    fn failover_skips_cooling_member_and_reports_the_earliest_retry() {
        let members = vec![
            member("a", "primary", 1, |_| {}),
            member("b", "backup", 1, |_| {}),
        ];
        let cooldowns = Cooldowns::default();
        let now = Instant::now();
        cooldowns.mark("a", "primary", now + Duration::from_secs(20));
        let candidates = narrow(&members, None, &[], &Default::default(), &cooldowns, now);
        assert_eq!(candidates.unwrap()[0].member.spec(), "b:backup");
    }

    #[test]
    fn all_members_cooling_is_blocked_with_earliest_retry() {
        let members = vec![member("a", "one", 1, |_| {}), member("b", "two", 1, |_| {})];
        let cooldowns = Cooldowns::default();
        let now = Instant::now();
        cooldowns.mark("a", "one", now + Duration::from_secs(45));
        cooldowns.mark("b", "two", now + Duration::from_secs(12));
        let blocked = narrow(
            &members,
            None,
            &[],
            &RequestNeeds::default(),
            &cooldowns,
            now,
        )
        .map(|_| ());
        assert_eq!(
            blocked.unwrap_err(),
            Blocked::Cooling {
                earliest_retry: Duration::from_secs(12)
            }
        );
    }

    #[test]
    fn cooldown_expiry_lets_the_member_back_in() {
        let members = vec![member("a", "one", 1, |_| {})];
        let cooldowns = Cooldowns::default();
        let now = Instant::now();
        cooldowns.mark("a", "one", now + Duration::from_millis(20));
        let needs = RequestNeeds::default();
        assert!(narrow(&members, None, &[], &needs, &cooldowns, now).is_err());
        let later = now + Duration::from_secs(1);
        assert!(narrow(&members, None, &[], &needs, &cooldowns, later).is_ok());
    }

    #[test]
    fn capability_and_exclusion_filters_apply() {
        let members = vec![
            member("a", "no-vision", 1, |info| info.vision_ability = false),
            member("a", "no-tools", 1, |info| {
                info.supports_function_calling = false
            }),
            member("a", "tiny", 1, |info| info.context_length = 1_000),
            member("b", "full", 1, |_| {}),
        ];
        let no_filters = RequestNeeds::default();
        let cooldowns = Cooldowns::default();
        let now = Instant::now();
        // Only the capable member survives a request needing everything.
        let candidates = narrow(
            &members,
            None,
            &[],
            &RequestNeeds {
                tool_count: 5,
                image_count: 1,
                input_tokens: 50_000,
            },
            &cooldowns,
            now,
        );
        assert_eq!(candidates.unwrap()[0].member.spec(), "b:full");
        // Sticky and tried members are excluded even when healthy.
        let candidates = narrow(
            &members,
            Some("b:full"),
            &[spec("a", "no-vision")],
            &no_filters,
            &cooldowns,
            now,
        );
        let specs: Vec<String> = candidates
            .unwrap()
            .iter()
            .map(|c| c.member.spec())
            .collect();
        assert_eq!(specs, vec!["a:no-tools".to_string(), "a:tiny".to_string()]);
        // Excluding everyone is "unqualifying", not "cooling".
        let blocked = narrow(
            &members,
            Some("b:full"),
            &[
                spec("a", "no-vision"),
                spec("a", "no-tools"),
                spec("a", "tiny"),
            ],
            &no_filters,
            &cooldowns,
            now,
        )
        .map(|_| ());
        assert_eq!(blocked.unwrap_err(), Blocked::Unqualifying);
    }

    #[test]
    fn same_model_name_on_two_providers_is_two_members() {
        let members = vec![
            member("openai", "gpt", 1, |_| {}),
            member("local", "gpt", 1, |_| {}),
        ];
        let cooldowns = Cooldowns::default();
        cooldowns.mark("openai", "gpt", Instant::now() + Duration::from_secs(60));
        let candidates = narrow(
            &members,
            None,
            &[],
            &RequestNeeds::default(),
            &cooldowns,
            Instant::now(),
        )
        .unwrap();
        assert_eq!(candidates[0].member.spec(), "local:gpt");
    }

    #[test]
    fn system_random_covers_the_unit_interval() {
        let random = SystemRandom::new();
        let mut seen = std::collections::HashSet::new();
        for _ in 0..2_000 {
            let roll = random.unit();
            assert!((0.0..1.0).contains(&roll), "roll out of range: {roll}");
            seen.insert(roll.to_bits());
        }
        assert!(seen.len() > 1_900, "rolls must not repeat: {}", seen.len());
    }
}
