//! `AccountUsageMonitor`: reads every enabled provider's quota on a timer,
//! after each ACP turn of that harness, and on request; keeps the last
//! good reading through short failures (Orca `RateLimitMonitor`).

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use super::credentials::UsageEnv;
use super::providers::{self, FetchContext};
use super::types::*;
use crate::error::{AcpError, Result};
use crate::mcp::credentials::CredentialVault;
use crate::storage::AcpStorage;

/// How long one provider's read may take.
const FETCH_TIMEOUT: Duration = Duration::from_secs(90);
/// Wait before the first full read, so daemon start is not delayed by it.
const INITIAL_DELAY: Duration = Duration::from_secs(2);
/// A turn that just finished only triggers a read this long after the last.
const ACTIVITY_MIN_GAP_MS: i64 = 30_000;
/// Waits after the 1st, 2nd and 3rd+ failure in a row.
const BACKOFF_SECS: [u64; 3] = [5 * 60, 15 * 60, 30 * 60];
/// How long a good reading is kept through failures, by failure kind.
const STALE_TTL_TRANSIENT_MS: i64 = 30 * 60 * 1000;
const STALE_TTL_THROTTLED_MS: i64 = 60 * 60 * 1000;

/// Environment variables a harness configuration may set that move or
/// retarget its account's credentials.
const HARNESS_ENV_KEYS: &[&str] = &[
    "CLAUDE_CONFIG_DIR",
    "CODEX_HOME",
    "COPILOT_HOME",
    "CURSOR_CONFIG_DIR",
    "GROK_HOME",
    "KIMI_HOME",
    "KIMI_CODE_BASE_URL",
    "KIMI_CODE_OAUTH_HOST",
    "KIMI_OAUTH_HOST",
    "GROK_CLI_CHAT_PROXY_BASE_URL",
    "DEEPSEEK_API_KEY",
    "OPENCODE_API_KEY",
    "MINIMAX_API_KEY",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_CACHE_HOME",
    "APPDATA",
];

fn now_ms() -> i64 {
    super::credentials::now_ms()
}

/// When a provider may next be read.
#[derive(Debug, Clone, Copy, Default)]
struct Schedule {
    /// End of the last attempt, successful or not.
    last_attempt_at: Option<i64>,
    /// Failures in a row.
    failures: u32,
}

impl Schedule {
    /// The wait `failures` failures in a row impose.
    fn backoff_ms(failures: u32) -> i64 {
        if failures == 0 {
            return 0;
        }
        BACKOFF_SECS[failures.min(3) as usize - 1] as i64 * 1000
    }
}

/// Every lock below is held only to copy or replace small values, never
/// across an await.
#[derive(Default)]
struct Bookkeeping {
    schedule: BTreeMap<UsageProviderId, Schedule>,
    /// Bumped when a provider's inputs (its preferences or saved
    /// credential) change, so a read started before the change is dropped.
    generation: BTreeMap<UsageProviderId, u64>,
    in_flight: HashSet<UsageProviderId>,
    /// Providers asked for a forced refresh while one was already running.
    queued_force: BTreeSet<UsageProviderId>,
}

pub struct AccountUsageMonitor {
    storage: Arc<AcpStorage>,
    vault: Arc<CredentialVault>,
    home: PathBuf,
    client: reqwest::Client,
    state: RwLock<BTreeMap<UsageProviderId, ProviderUsageSnapshot>>,
    preferences: RwLock<AccountUsagePreferences>,
    book: Mutex<Bookkeeping>,
    last_full_refresh: AtomicU64,
    started: AtomicBool,
    on_change: Box<dyn Fn(AccountUsageState) + Send + Sync>,
}

impl AccountUsageMonitor {
    pub fn new(
        storage: Arc<AcpStorage>,
        vault: Arc<CredentialVault>,
        home: PathBuf,
        on_change: impl Fn(AccountUsageState) + Send + Sync + 'static,
    ) -> Result<Arc<Self>> {
        let client = reqwest::Client::builder()
            // Cookies and bearer tokens are set per request; a redirect
            // must not forward them somewhere else.
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| AcpError::Storage(format!("usage http client: {e}")))?;
        Ok(Arc::new(Self {
            storage,
            vault,
            home,
            client,
            state: RwLock::new(BTreeMap::new()),
            preferences: RwLock::new(AccountUsagePreferences::default()),
            book: Mutex::new(Bookkeeping::default()),
            last_full_refresh: AtomicU64::new(0),
            started: AtomicBool::new(false),
            on_change: Box::new(on_change),
        }))
    }

    fn book(&self) -> std::sync::MutexGuard<'_, Bookkeeping> {
        self.book
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Read the saved preferences and last readings. Nothing is fetched.
    pub async fn load(&self) -> Result<()> {
        if let Some(prefs) = self.storage.load_usage_preferences().await? {
            *self.preferences.write().unwrap() = prefs;
        }
        *self.state.write().unwrap() = self.storage.load_usage_cache().await?;
        Ok(())
    }

    /// Start polling until `shutdown` fires. Calling it again does nothing.
    pub fn start(self: &Arc<Self>, shutdown: CancellationToken) {
        if self.started.swap(true, Ordering::SeqCst) {
            return;
        }
        let monitor = Arc::clone(self);
        tokio::spawn(async move {
            tokio::select! {
                _ = shutdown.cancelled() => return,
                _ = tokio::time::sleep(INITIAL_DELAY) => {}
            }
            monitor.refresh(None, false).await;
            loop {
                let interval_ms =
                    monitor.preferences.read().unwrap().poll_interval_secs as i64 * 1000;
                // A window that resets makes the reading stale early.
                let next_reset = monitor
                    .state()
                    .providers
                    .values()
                    .flat_map(window_resets)
                    .min()
                    .unwrap_or(i64::MAX);
                let wake = next_reset.min(now_ms() + interval_ms).max(now_ms() + 1_000);
                tokio::select! {
                    _ = shutdown.cancelled() => return,
                    _ = tokio::time::sleep(Duration::from_millis((wake - now_ms()) as u64)) => {}
                }
                monitor.refresh(None, false).await;
            }
        });
    }

    /// The state as the GUI shows it, with windows that already reset
    /// taken out.
    pub fn state(&self) -> AccountUsageState {
        let now = now_ms();
        let mut providers = self.state.read().unwrap().clone();
        for snapshot in providers.values_mut() {
            prune_expired(snapshot, now);
        }
        let credentials = UsageProviderId::ALL
            .iter()
            .filter(|id| id.supports_vault_credentials())
            .map(|id| {
                let secret = self.vault.usage_secret(id.as_str()).unwrap_or_default();
                let fields: Vec<String> = secret.keys().cloned().collect();
                let masked_fields: BTreeMap<String, String> = secret
                    .iter()
                    .map(|(k, v)| (k.clone(), mask_credential_value(v)))
                    .collect();
                (
                    *id,
                    ProviderCredentialStatus {
                        provider: *id,
                        configured_in_vault: !fields.is_empty(),
                        saved_fields: fields,
                        masked_fields,
                        supports_vault_credentials: true,
                    },
                )
            })
            .collect();
        let refreshing = !self.book().in_flight.is_empty();
        let last_full_refresh_at = match self.last_full_refresh.load(Ordering::SeqCst) {
            0 => None,
            at => Some(at as i64),
        };
        AccountUsageState {
            providers,
            preferences: self.preferences.read().unwrap().clone(),
            credentials,
            refreshing,
            last_full_refresh_at,
        }
    }

    fn emit(&self) {
        (self.on_change)(self.state());
    }

    /// The `env` of every configured harness of `provider`, for the keys
    /// that locate its account.
    async fn harness_env(&self, provider: UsageProviderId) -> UsageEnv {
        let mut overrides = BTreeMap::new();
        if let Ok(harnesses) = self.storage.list_harnesses().await {
            for harness in harnesses.iter().filter(|harness| harness.enabled) {
                let found =
                    UsageProviderId::from_harness(harness.preset.as_deref(), &harness.command);
                if found != Some(provider) {
                    continue;
                }
                for (key, value) in &harness.env {
                    if HARNESS_ENV_KEYS.contains(&key.as_str()) {
                        overrides.insert(key.clone(), value.clone());
                    }
                }
            }
        }
        UsageEnv {
            overrides,
            home: self.home.clone(),
        }
    }

    /// Read one provider, or every enabled one. `force` skips the failure
    /// backoff but never a server's `Retry-After`. Returns once the reads
    /// that ran have finished. Does nothing until [`Self::start`].
    pub async fn refresh(
        self: &Arc<Self>,
        provider: Option<UsageProviderId>,
        force: bool,
    ) -> AccountUsageState {
        // Before `start`, nothing on this machine has been read and nothing
        // is: a request only shows the saved state.
        if !self.started.load(Ordering::SeqCst) {
            self.emit();
            return self.state();
        }
        let targets: Vec<UsageProviderId> = match provider {
            Some(provider) => vec![provider],
            None => {
                let prefs = self.preferences.read().unwrap().clone();
                UsageProviderId::ALL
                    .iter()
                    .copied()
                    .filter(|id| prefs.provider_enabled(*id))
                    .collect()
            }
        };
        let all = provider.is_none();
        self.refresh_targets(targets, force, all).await;
        self.state()
    }

    /// Read a set of providers concurrently, then broadcast the updated state.
    async fn refresh_targets(
        self: &Arc<Self>,
        targets: Vec<UsageProviderId>,
        force: bool,
        mark_full: bool,
    ) {
        let mut reads = tokio::task::JoinSet::new();
        for provider in targets {
            let monitor = Arc::clone(self);
            reads.spawn(async move {
                monitor.refresh_one(provider, force).await;
            });
        }
        while reads.join_next().await.is_some() {}
        if mark_full {
            self.last_full_refresh
                .store(now_ms().max(1) as u64, Ordering::SeqCst);
        }
        self.emit();
    }

    /// A harness turn finished: read that provider's quota again, unless
    /// it was read a moment ago. Returns without waiting.
    pub fn notify_harness_activity(self: &Arc<Self>, provider: UsageProviderId) {
        if !self.started.load(Ordering::SeqCst) {
            return;
        }
        let recent = self
            .book()
            .schedule
            .get(&provider)
            .and_then(|schedule| schedule.last_attempt_at)
            .is_some_and(|at| now_ms() - at < ACTIVITY_MIN_GAP_MS);
        if recent {
            return;
        }
        let monitor = Arc::clone(self);
        tokio::spawn(async move {
            monitor.refresh_one(provider, false).await;
            monitor.emit();
        });
    }

    /// Read `provider`, then once more if a forced refresh arrived
    /// meanwhile. A second reader of the same provider folds into the
    /// first instead of duplicating its requests.
    async fn refresh_one(self: &Arc<Self>, provider: UsageProviderId, mut force: bool) {
        {
            let mut book = self.book();
            if !book.in_flight.insert(provider) {
                if force {
                    book.queued_force.insert(provider);
                }
                return;
            }
        }
        loop {
            self.read_provider(provider, force).await;
            let mut book = self.book();
            // A refresh asked for while this one ran goes out once more.
            match book.queued_force.remove(&provider) {
                true => force = true,
                false => {
                    book.in_flight.remove(&provider);
                    return;
                }
            }
        }
    }

    /// Whether a read of `provider` should go out now.
    fn due(&self, provider: UsageProviderId, force: bool, now: i64) -> bool {
        let retry_at = self
            .state
            .read()
            .unwrap()
            .get(&provider)
            .and_then(|snapshot| snapshot.metadata.retry_at_ms);
        // A server's `Retry-After` stands, forced refresh or not.
        if retry_at.is_some_and(|at| now < at) {
            return false;
        }
        if force {
            return true;
        }
        let schedule = self
            .book()
            .schedule
            .get(&provider)
            .copied()
            .unwrap_or_default();
        let Some(last) = schedule.last_attempt_at else {
            return true;
        };
        now >= last + Schedule::backoff_ms(schedule.failures)
    }

    async fn read_provider(&self, provider: UsageProviderId, force: bool) {
        let started = now_ms();
        if !self.due(provider, force, started) {
            return;
        }
        let generation = *self.book().generation.entry(provider).or_insert(0);
        let env = self.harness_env(provider).await;
        let secrets = self
            .vault
            .usage_secret(provider.as_str())
            .unwrap_or_default();
        let prefs = self.preferences.read().unwrap().clone();
        let context = FetchContext {
            client: &self.client,
            env: &env,
            prefs: &prefs,
            secrets: &secrets,
        };
        let fetched =
            tokio::time::timeout(FETCH_TIMEOUT, providers::fetch(provider, &context)).await;
        let mut fresh = match fetched {
            Ok(snapshot) => snapshot,
            Err(_) => providers::failed(
                provider,
                started,
                "The usage request timed out.",
                UsageFailureKind::Network,
            ),
        };
        let finished = now_ms();
        fresh.updated_at = started.max(finished);
        // The inputs changed under this read: it describes the old ones.
        if self.book().generation.get(&provider) != Some(&generation) {
            return;
        }
        let (merged, succeeded) = {
            let mut state = self.state.write().unwrap();
            let (merged, succeeded) = reconcile(state.get(&provider), fresh, finished);
            state.insert(provider, merged.clone());
            (merged, succeeded)
        };
        {
            let mut book = self.book();
            let schedule = book.schedule.entry(provider).or_default();
            schedule.last_attempt_at = Some(finished);
            schedule.failures = if succeeded {
                0
            } else {
                schedule.failures.saturating_add(1)
            };
        }
        if succeeded {
            let _ = self.storage.save_usage_snapshot(&merged).await;
        }
    }

    /// Apply a preferences patch and save it.
    pub async fn update_preferences(
        self: &Arc<Self>,
        patch: UpdateUsagePreferencesRequest,
    ) -> Result<AccountUsageState> {
        let (before, after) = {
            let mut prefs = self.preferences.write().unwrap();
            let before = prefs.clone();
            if let Some(enabled) = patch.enabled_providers {
                // Enabled is the default: only the opt-outs are stored.
                prefs.enabled_providers.retain(|_, value| !*value);
                for (provider, value) in enabled {
                    if value {
                        prefs.enabled_providers.remove(&provider);
                    } else {
                        prefs.enabled_providers.insert(provider, false);
                    }
                }
            }
            if let Some(pinned) = patch.pinned_providers {
                prefs.pinned_providers = pinned;
            }
            if let Some(display) = patch.percentage_display {
                prefs.percentage_display = display;
            }
            if let Some(mode) = patch.status_bar_mode {
                prefs.status_bar_mode = mode;
            }
            if let Some(windows) = patch.status_bar_windows {
                for (provider, window) in windows {
                    if window == UsageWindowPreference::Auto {
                        prefs.status_bar_windows.remove(&provider);
                    } else {
                        prefs.status_bar_windows.insert(provider, window);
                    }
                }
            }
            if let Some(secs) = patch.poll_interval_secs {
                prefs.poll_interval_secs = secs;
            }
            if let Some(enabled) = patch.gemini_cli_oauth_enabled {
                prefs.gemini_cli_oauth_enabled = enabled;
            }
            if let Some(mode) = patch.minimax_endpoint_mode {
                prefs.minimax_endpoint_mode = mode;
            }
            if let Some(site) = patch.zcode_site {
                prefs.zcode_site = site;
            }
            prefs.normalize();
            (before, prefs.clone())
        };
        self.storage.save_usage_preferences(&after).await?;
        *self.preferences.write().unwrap() = after.clone();

        // A setting that changes what a provider would read makes its
        // last reading describe something else.
        let mut reread = Vec::new();
        for (provider, changed) in [
            (
                UsageProviderId::Gemini,
                before.gemini_cli_oauth_enabled != after.gemini_cli_oauth_enabled,
            ),
            (
                UsageProviderId::Minimax,
                before.minimax_endpoint_mode != after.minimax_endpoint_mode,
            ),
            (
                UsageProviderId::Zcode,
                before.zcode_site != after.zcode_site,
            ),
        ] {
            if changed {
                self.drop_reading(provider).await;
                reread.push(provider);
            }
        }
        for provider in UsageProviderId::ALL {
            let turned_on =
                !before.provider_enabled(*provider) && after.provider_enabled(*provider);
            let turned_off =
                before.provider_enabled(*provider) && !after.provider_enabled(*provider);
            if turned_on {
                self.invalidate(*provider);
                reread.push(*provider);
            }
            if turned_off {
                self.drop_reading(*provider).await;
            }
        }
        reread.retain(|provider| after.provider_enabled(*provider));
        reread.sort_unstable();
        reread.dedup();
        self.emit();
        // Re-read only the affected providers in the background so the
        // preferences update returns immediately instead of waiting on
        // external network calls.
        if !reread.is_empty() && self.started.load(Ordering::SeqCst) {
            let monitor = Arc::clone(self);
            tokio::spawn(async move {
                monitor.refresh_targets(reread, true, false).await;
            });
        }
        Ok(self.state())
    }

    /// Forget a provider's reading and any in-flight result for it.
    async fn drop_reading(&self, provider: UsageProviderId) {
        self.invalidate(provider);
        self.state.write().unwrap().remove(&provider);
        let _ = self
            .storage
            .save_usage_snapshot(&ProviderUsageSnapshot::empty(provider, now_ms()))
            .await;
    }

    /// Make results of reads already running for `provider` obsolete, and
    /// lift its failure backoff.
    fn invalidate(&self, provider: UsageProviderId) {
        let mut book = self.book();
        *book.generation.entry(provider).or_insert(0) += 1;
        book.schedule.remove(&provider);
    }

    /// Save optional credential fields for a provider (sealed in the vault).
    pub async fn save_credential(
        self: &Arc<Self>,
        provider: UsageProviderId,
        fields: &BTreeMap<String, String>,
    ) -> Result<AccountUsageState> {
        Self::takes_saved_credential(provider)?;
        self.vault.put_usage_secret(provider.as_str(), fields)?;
        self.credential_changed(provider).await
    }

    /// Forget a provider's saved optional credential.
    pub async fn clear_credential(
        self: &Arc<Self>,
        provider: UsageProviderId,
    ) -> Result<AccountUsageState> {
        Self::takes_saved_credential(provider)?;
        self.vault.remove_usage_secret(provider.as_str())?;
        self.credential_changed(provider).await
    }

    fn takes_saved_credential(provider: UsageProviderId) -> Result<()> {
        if provider.supports_vault_credentials() {
            Ok(())
        } else {
            Err(AcpError::InvalidConfig(format!(
                "{} takes no saved credential",
                provider.display_name()
            )))
        }
    }

    /// After a credential changed, the previous reading is someone else's:
    /// drop it and read again in the background.
    async fn credential_changed(
        self: &Arc<Self>,
        provider: UsageProviderId,
    ) -> Result<AccountUsageState> {
        self.drop_reading(provider).await;
        self.emit();
        if self.started.load(Ordering::SeqCst) {
            let monitor = Arc::clone(self);
            tokio::spawn(async move {
                monitor.refresh_targets(vec![provider], true, false).await;
            });
        }
        Ok(self.state())
    }
}

/// Every moment a reading's windows reset.
fn window_resets(snapshot: &ProviderUsageSnapshot) -> impl Iterator<Item = i64> {
    snapshot
        .session
        .iter()
        .chain(&snapshot.weekly)
        .chain(&snapshot.fable_weekly)
        .chain(&snapshot.monthly)
        .map(|window| &window.resets_at)
        .chain(snapshot.buckets.iter().map(|bucket| &bucket.resets_at))
        .filter_map(|resets_at| *resets_at)
}

fn window_expired(window: &RateLimitWindow, now: i64) -> bool {
    window.resets_at.is_some_and(|at| at <= now)
}

/// Take out the windows whose reset time has passed.
fn prune_expired(snapshot: &mut ProviderUsageSnapshot, now: i64) {
    let gone = |window: &mut Option<RateLimitWindow>| {
        if window
            .as_ref()
            .is_some_and(|window| window_expired(window, now))
        {
            *window = None;
        }
    };
    gone(&mut snapshot.session);
    gone(&mut snapshot.weekly);
    gone(&mut snapshot.fable_weekly);
    gone(&mut snapshot.monthly);
    snapshot
        .buckets
        .retain(|bucket| bucket.resets_at.is_none_or(|at| at > now));
    if snapshot
        .extra_usage
        .as_ref()
        .is_some_and(|extra| extra.resets_at.is_some_and(|at| at <= now))
    {
        snapshot.extra_usage = None;
    }
}

/// Fold a fresh reading into the previous one. Answers the reading to show
/// and whether the read succeeded.
fn reconcile(
    old: Option<&ProviderUsageSnapshot>,
    fresh: ProviderUsageSnapshot,
    now: i64,
) -> (ProviderUsageSnapshot, bool) {
    let succeeded = fresh.status == UsageStatus::Ok;
    if fresh.status != UsageStatus::Error {
        return (fresh, succeeded);
    }
    let Some(old) = old.filter(|old| old.metadata.last_successful_source.is_some()) else {
        return (fresh, false);
    };
    let ttl = match fresh.metadata.failure_kind {
        Some(UsageFailureKind::RateLimited) | Some(UsageFailureKind::DelegatedRefreshRequired) => {
            STALE_TTL_THROTTLED_MS
        }
        _ => STALE_TTL_TRANSIENT_MS,
    };
    // Two readings of two accounts: the old quota is not this one's.
    let other_account = matches!(
        (&old.metadata.auth_provenance, &fresh.metadata.auth_provenance),
        (Some(before), Some(after)) if before != after
    );
    if other_account || now - old.updated_at > ttl {
        return (fresh, false);
    }
    let mut kept = old.clone();
    prune_expired(&mut kept, now);
    if !kept.has_data() {
        return (fresh, false);
    }
    kept.status = UsageStatus::Error;
    kept.error = fresh.error.clone();
    kept.metadata.failure_kind = fresh.metadata.failure_kind;
    kept.metadata.retry_at_ms = fresh.metadata.retry_at_ms;
    kept.metadata.stale = true;
    kept.metadata.source = fresh
        .metadata
        .source
        .clone()
        .or(kept.metadata.source.clone());
    kept.updated_at = now;
    (kept, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(used: f64, resets_at: Option<i64>) -> RateLimitWindow {
        RateLimitWindow {
            used_percent: used,
            window_minutes: 300,
            resets_at,
            reset_description: None,
        }
    }

    fn good(provider: UsageProviderId, at: i64) -> ProviderUsageSnapshot {
        let mut snapshot = ProviderUsageSnapshot::empty(provider, at);
        snapshot.status = UsageStatus::Ok;
        snapshot.session = Some(window(40.0, Some(at + 3_600_000)));
        snapshot.metadata.last_successful_source = Some("oauth".into());
        snapshot.metadata.auth_provenance = Some("a".into());
        snapshot
    }

    fn outage(provider: UsageProviderId, at: i64, kind: UsageFailureKind) -> ProviderUsageSnapshot {
        providers::failed(provider, at, "offline", kind)
    }

    #[test]
    fn a_good_reading_replaces_the_old_one() {
        let old = good(UsageProviderId::Claude, 0);
        let mut fresh = good(UsageProviderId::Claude, 10);
        fresh.session = Some(window(55.0, None));
        let (shown, ok) = reconcile(Some(&old), fresh, 10);
        assert!(ok);
        assert_eq!(shown.session.unwrap().used_percent, 55.0);
        assert!(!shown.metadata.stale);
        assert!(reconcile(None, good(UsageProviderId::Claude, 1), 1).1);
    }

    #[test]
    fn a_short_failure_keeps_the_last_good_reading() {
        let old = good(UsageProviderId::Claude, 0);
        let (shown, ok) = reconcile(
            Some(&old),
            outage(UsageProviderId::Claude, 1_000, UsageFailureKind::Network),
            1_000,
        );
        assert!(!ok);
        assert_eq!(shown.status, UsageStatus::Error);
        assert!(shown.metadata.stale);
        assert_eq!(shown.error.as_deref(), Some("offline"));
        assert_eq!(shown.session.unwrap().used_percent, 40.0);
        assert_eq!(shown.updated_at, 1_000);
    }

    #[test]
    fn retention_lasts_longer_for_throttling_than_for_outages() {
        let old = good(UsageProviderId::Claude, 0);
        let throttled = || outage(UsageProviderId::Claude, 0, UsageFailureKind::RateLimited);
        let network = || outage(UsageProviderId::Claude, 0, UsageFailureKind::Network);
        assert!(
            reconcile(Some(&old), throttled(), 29 * 60_000)
                .0
                .metadata
                .stale
        );
        assert!(
            reconcile(Some(&old), network(), 29 * 60_000)
                .0
                .metadata
                .stale
        );
        assert!(
            reconcile(Some(&old), throttled(), 45 * 60_000)
                .0
                .metadata
                .stale
        );
        let (shown, ok) = reconcile(Some(&old), network(), 45 * 60_000);
        assert!(!ok && !shown.metadata.stale && !shown.has_data());
        let (shown, _) = reconcile(Some(&old), throttled(), 61 * 60_000);
        assert!(!shown.metadata.stale);
    }

    #[test]
    fn another_account_or_a_reset_window_ends_retention() {
        let old = good(UsageProviderId::Claude, 0);
        let mut other = outage(UsageProviderId::Claude, 1_000, UsageFailureKind::Network);
        other.metadata.auth_provenance = Some("b".into());
        assert!(!reconcile(Some(&old), other, 1_000).0.has_data());
        let (shown, _) = reconcile(
            Some(&old),
            outage(
                UsageProviderId::Claude,
                4_000_000,
                UsageFailureKind::Network,
            ),
            4_000_000,
        );
        assert!(!shown.has_data(), "the window reset during the outage");
        // An account that went away is never carried over.
        let gone = providers::unavailable(
            UsageProviderId::Claude,
            1_000,
            "signed out",
            UsageFailureKind::MissingCredentials,
        );
        let (shown, ok) = reconcile(Some(&old), gone, 1_000);
        assert!(!ok && !shown.has_data() && shown.status == UsageStatus::Unavailable);
        // A reading that was never good has nothing to keep.
        let first = outage(UsageProviderId::Claude, 5, UsageFailureKind::Network);
        let (shown, _) = reconcile(
            Some(&first),
            outage(UsageProviderId::Claude, 6, UsageFailureKind::Network),
            6,
        );
        assert!(!shown.metadata.stale);
    }

    #[test]
    fn expired_windows_drop_out_of_the_shown_reading() {
        let mut snapshot = good(UsageProviderId::Kimi, 0);
        snapshot.weekly = Some(RateLimitWindow {
            window_minutes: 10080,
            ..window(10.0, Some(10_000))
        });
        let bucket = window(5.0, Some(500));
        snapshot.buckets = vec![RateLimitBucket {
            name: "Pro".into(),
            used_percent: bucket.used_percent,
            window_minutes: bucket.window_minutes,
            resets_at: bucket.resets_at,
            reset_description: None,
            id: None,
            group: None,
            window_name: None,
        }];
        prune_expired(&mut snapshot, 400);
        assert!(snapshot.weekly.is_some() && snapshot.buckets.len() == 1);
        prune_expired(&mut snapshot, 600);
        assert!(snapshot.buckets.is_empty() && snapshot.session.is_some());
    }

    #[test]
    fn backoff_grows_then_settles() {
        assert_eq!(Schedule::backoff_ms(0), 0);
        assert_eq!(Schedule::backoff_ms(1), 5 * 60_000);
        assert_eq!(Schedule::backoff_ms(2), 15 * 60_000);
        assert_eq!(Schedule::backoff_ms(3), 30 * 60_000);
        assert_eq!(Schedule::backoff_ms(9), 30 * 60_000);
    }
    /// A monitor over an in-memory store and a throwaway vault. Nothing is
    /// started: no provider is ever read.
    async fn monitor() -> (tempfile::TempDir, Arc<AccountUsageMonitor>) {
        let dir = tempfile::tempdir().unwrap();
        let storage = Arc::new(AcpStorage::open_in_memory().await.unwrap());
        let vault = Arc::new(CredentialVault::open(&dir.path().join("vault")).unwrap());
        let monitor =
            AccountUsageMonitor::new(storage, vault, dir.path().to_path_buf(), |_| {}).unwrap();
        monitor.load().await.unwrap();
        (dir, monitor)
    }

    #[tokio::test]
    async fn credentials_are_saved_cleared_and_never_shown() {
        let (_dir, monitor) = monitor().await;
        let key = BTreeMap::from([("api_key".to_string(), " sk-secret-value ".to_string())]);
        let state = monitor
            .save_credential(UsageProviderId::Deepseek, &key)
            .await
            .unwrap();
        let status = &state.credentials[&UsageProviderId::Deepseek];
        assert!(status.configured_in_vault);
        assert_eq!(status.saved_fields, vec!["api_key"]);
        assert_eq!(
            status.masked_fields.get("api_key").map(String::as_str),
            Some("sk-\u{2022}\u{2022}\u{2022}\u{2022}alue")
        );
        assert!(
            !serde_json::to_string(&state)
                .unwrap()
                .contains("sk-secret-value")
        );
        // A blank value drops just its field.
        monitor
            .save_credential(
                UsageProviderId::Deepseek,
                &BTreeMap::from([("api_key".to_string(), "  ".to_string())]),
            )
            .await
            .unwrap();
        assert!(!monitor.state().credentials[&UsageProviderId::Deepseek].configured_in_vault);
        monitor
            .save_credential(UsageProviderId::Zcode, &key)
            .await
            .unwrap();
        assert!(
            monitor
                .clear_credential(UsageProviderId::Zcode)
                .await
                .unwrap()
                .credentials[&UsageProviderId::Zcode]
                .saved_fields
                .is_empty()
        );
        assert!(matches!(
            monitor.save_credential(UsageProviderId::Claude, &key).await,
            Err(AcpError::InvalidConfig(_))
        ));
    }

    #[tokio::test]
    async fn preference_patches_persist_and_dropped_providers_go_away() {
        let (_dir, monitor) = monitor().await;
        let state = monitor
            .update_preferences(UpdateUsagePreferencesRequest {
                percentage_display: Some(UsagePercentageDisplay::Remaining),
                status_bar_mode: Some(StatusBarUsageMode::Verbose),
                status_bar_windows: Some(BTreeMap::from([
                    (UsageProviderId::Codex, UsageWindowPreference::Weekly),
                    (
                        UsageProviderId::Gemini,
                        UsageWindowPreference::Bucket("Pro".into()),
                    ),
                    (UsageProviderId::Claude, UsageWindowPreference::Auto),
                ])),
                pinned_providers: Some(vec![UsageProviderId::Codex, UsageProviderId::Codex]),
                enabled_providers: Some(BTreeMap::from([(UsageProviderId::Claude, false)])),
                gemini_cli_oauth_enabled: Some(true),
                ..UpdateUsagePreferencesRequest::default()
            })
            .await
            .unwrap();
        assert_eq!(
            state.preferences.percentage_display,
            UsagePercentageDisplay::Remaining
        );
        assert_eq!(
            state.preferences.status_bar_mode,
            StatusBarUsageMode::Verbose
        );
        assert_eq!(
            state
                .preferences
                .status_bar_windows
                .get(&UsageProviderId::Codex),
            Some(&UsageWindowPreference::Weekly)
        );
        assert_eq!(
            state
                .preferences
                .status_bar_windows
                .get(&UsageProviderId::Gemini),
            Some(&UsageWindowPreference::Bucket("Pro".into()))
        );
        assert!(
            !state
                .preferences
                .status_bar_windows
                .contains_key(&UsageProviderId::Claude)
        );
        assert_eq!(
            state.preferences.pinned_providers,
            vec![UsageProviderId::Codex]
        );
        assert!(!state.preferences.provider_enabled(UsageProviderId::Claude));
        assert!(state.preferences.provider_enabled(UsageProviderId::Codex));
        // What was saved is what a new daemon loads.
        let (prefs, _cache) = {
            let storage = monitor.storage.clone();
            let loaded = storage.load_usage_preferences().await.unwrap().unwrap();
            (loaded, ())
        };
        assert!(prefs.gemini_cli_oauth_enabled);
        assert_eq!(prefs.percentage_display, UsagePercentageDisplay::Remaining);
    }

    #[tokio::test]
    async fn changing_provider_site_drops_its_old_reading_and_clears_backoff() {
        let (_dir, monitor) = monitor().await;
        {
            let mut state = monitor.state.write().unwrap();
            state.insert(UsageProviderId::Minimax, good(UsageProviderId::Minimax, 10));
            state.insert(UsageProviderId::Claude, good(UsageProviderId::Claude, 10));
        }
        {
            let mut book = monitor.book();
            book.schedule.insert(
                UsageProviderId::Minimax,
                Schedule {
                    last_attempt_at: Some(now_ms()),
                    failures: 2,
                },
            );
        }
        let state = monitor
            .update_preferences(UpdateUsagePreferencesRequest {
                minimax_endpoint_mode: Some("cn-platform".into()),
                ..UpdateUsagePreferencesRequest::default()
            })
            .await
            .unwrap();
        assert_eq!(state.preferences.minimax_endpoint_mode, "cn-platform");
        assert!(
            !state.providers.contains_key(&UsageProviderId::Minimax),
            "old site's reading is cleared"
        );
        assert!(
            state.providers.contains_key(&UsageProviderId::Claude),
            "other providers keep their readings"
        );
        assert!(
            !monitor
                .book()
                .schedule
                .contains_key(&UsageProviderId::Minimax),
            "failure backoff is lifted so the new site can be queried immediately"
        );
    }
}
