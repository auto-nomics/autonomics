//! Runtime service for the research protocol.

use std::{collections::BTreeMap, num::NonZeroU32, sync::Arc};

use uuid::Uuid;

use crate::{
    error::{Error, Result},
    storage::{Actor, AppendCommand, StorageInterface, StoredEvent},
    tree::{ResearchSnapshot, ResearchTree},
};

mod artifact;
mod event;
mod review;
mod run;

pub use artifact::{ArtifactRef, ArtifactStore, DirectoryArtifacts};
pub use event::ProtocolEvent;
pub use review::ReviewDecision;
pub use run::{ExecutionBackend, ExecutionSpec, Executor, RunOutcome};

/// One registered version, with its plan tree restored and verified.
#[derive(Debug, Clone)]
pub struct RegisteredVersion {
    pub revision: u64,
    pub plan: ResearchTree,
    /// `None` for a version that was registered to be read, not run.
    pub execution: Option<ExecutionSpec>,
}

/// Lifecycle of one run as derived from the protocol stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub version_id: Uuid,
    /// `None` while the run is dispatched but has no recorded outcome.
    pub outcome: Option<RunOutcome>,
    /// The latest review: its decision and rationale.
    pub review: Option<(ReviewDecision, String)>,
}

/// Appends that lose a race with another writer retry against the new head.
const APPEND_ATTEMPTS: usize = 8;

#[derive(Clone)]
pub struct ProtocolService {
    storage: Arc<dyn StorageInterface>,
    artifacts: Arc<dyn ArtifactStore>,
    executors: BTreeMap<ExecutionBackend, Arc<dyn Executor>>,
}

impl ProtocolService {
    pub fn new(storage: Box<dyn StorageInterface>, artifacts: Arc<dyn ArtifactStore>) -> Self {
        Self {
            storage: storage.into(),
            artifacts,
            executors: BTreeMap::new(),
        }
    }

    /// Register the executor that versions of a backend are dispatched to.
    pub fn with_executor(mut self, backend: ExecutionBackend, executor: Arc<dyn Executor>) -> Self {
        self.executors.insert(backend, executor);
        self
    }

    /// Return the complete ordered history. Callers can derive current state.
    pub async fn history(&self, protocol_id: Uuid) -> Result<Vec<StoredEvent>> {
        let mut history = Vec::new();
        let mut cursor = 0;
        let limit = NonZeroU32::new(256).expect("page size is positive");
        loop {
            let page = self.storage.read(protocol_id, cursor, limit).await?;
            let Some(last) = page.last() else {
                return Ok(history);
            };
            cursor = last.revision;
            history.extend(page);
        }
    }

    /// Freeze a plan tree, and how to execute it, as a new immutable version.
    pub async fn register(
        &self,
        protocol_id: Uuid,
        actor: Actor,
        command_id: Uuid,
        expected_revision: u64,
        plan: &ResearchTree,
        execution: Option<ExecutionSpec>,
    ) -> Result<StoredEvent> {
        let plan_snapshot = self
            .artifacts
            .put(&serde_json::to_vec(&plan.snapshot())?)
            .await?;
        self.submit(
            protocol_id,
            AppendCommand {
                command_id,
                actor,
                expected_revision,
                event: ProtocolEvent::Registered {
                    version_id: Uuid::new_v4(),
                    plan_snapshot,
                    execution,
                },
            },
        )
        .await
    }

    /// Load a registered version. Content that no longer matches its recorded
    /// digest is an error rather than a silently changed plan.
    pub async fn version(
        &self,
        protocol_id: Uuid,
        version_id: Uuid,
    ) -> Result<Option<RegisteredVersion>> {
        let history = self.history(protocol_id).await?;
        match self.load_version(protocol_id, &history, version_id).await {
            Ok(version) => Ok(Some(version)),
            Err(Error::VersionNotFound(_, _)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    async fn load_version(
        &self,
        protocol_id: Uuid,
        history: &[StoredEvent],
        version_id: Uuid,
    ) -> Result<RegisteredVersion> {
        let entry = history
            .iter()
            .find(|entry| {
                matches!(
                    &entry.event,
                    ProtocolEvent::Registered { version_id: existing, .. } if *existing == version_id
                )
            })
            .ok_or(Error::VersionNotFound(protocol_id, version_id))?;
        let ProtocolEvent::Registered {
            plan_snapshot,
            execution,
            ..
        } = &entry.event
        else {
            unreachable!("matched a registration entry")
        };
        let snapshot: ResearchSnapshot =
            serde_json::from_slice(&self.artifacts.get(plan_snapshot).await?)?;
        Ok(RegisteredVersion {
            revision: entry.revision,
            plan: ResearchTree::from_snapshot(snapshot)?,
            execution: execution.clone(),
        })
    }

    /// Request a run of a registered version. The request and its pending
    /// dispatch commit together; a trusted executor then runs the frozen
    /// specification and records the outcome. Resubmitting `command_id`
    /// returns the original run instead of starting another.
    pub async fn request_run(
        &self,
        protocol_id: Uuid,
        actor: Actor,
        command_id: Uuid,
        version_id: Uuid,
    ) -> Result<StoredEvent> {
        let history = self.history(protocol_id).await?;
        if let Some(entry) = history.iter().find(|entry| entry.command_id == command_id) {
            return match &entry.event {
                ProtocolEvent::RunRequested {
                    run_id,
                    version_id: existing,
                } if *existing == version_id => Ok(entry.clone()),
                _ => Err(crate::storage::error::Error::CommandConflict { command_id }.into()),
            };
        }
        let execution = self
            .load_version(protocol_id, &history, version_id)
            .await?
            .execution;
        let executor = execution
            .as_ref()
            .and_then(|spec| self.executors.get(&spec.backend).cloned())
            .ok_or(Error::ExecutorUnavailable(version_id))?;
        let requested = self
            .storage
            .enqueue(
                protocol_id,
                AppendCommand {
                    command_id,
                    actor,
                    expected_revision: history.last().map_or(0, |entry| entry.revision),
                    event: ProtocolEvent::RunRequested {
                        run_id: Uuid::new_v4(),
                        version_id,
                    },
                },
            )
            .await?;
        let ProtocolEvent::RunRequested { run_id, .. } = requested.event else {
            unreachable!("a queued command is a run request")
        };
        // The service owns the run: its outcome is recorded even if the caller
        // stops waiting. An executor error leaves the dispatch pending.
        let service = self.clone();
        tokio::spawn(async move {
            match executor
                .execute(run_id, &execution.expect("dispatchable version"))
                .await
            {
                Ok(outcome) => {
                    if let Err(error) = service.record_outcome(protocol_id, run_id, outcome).await {
                        tracing::error!(%run_id, %error, "run outcome could not be recorded");
                    }
                }
                Err(error) => tracing::error!(%run_id, %error, "run left pending"),
            }
        });
        Ok(requested)
    }

    /// Read the lifecycle of one run, or `None` when it was never requested.
    pub async fn run(&self, protocol_id: Uuid, run_id: Uuid) -> Result<Option<Run>> {
        let mut run = None;
        for entry in self.history(protocol_id).await? {
            if !is_run(&entry.event, run_id) {
                continue;
            }
            if let ProtocolEvent::RunRequested { version_id, .. } = &entry.event {
                run = Some(Run {
                    version_id: *version_id,
                    outcome: None,
                    review: None,
                });
                continue;
            }
            let Some(run) = run.as_mut() else {
                continue;
            };
            match &entry.event {
                ProtocolEvent::RunFinished { outcome, .. } => run.outcome = Some(outcome.clone()),
                ProtocolEvent::Reviewed {
                    decision,
                    rationale,
                    ..
                } => run.review = Some((*decision, rationale.clone())),
                _ => unreachable!("filtered to this run"),
            }
        }
        Ok(run)
    }

    /// Append the single terminal event of a dispatched run and release it.
    async fn record_outcome(
        &self,
        protocol_id: Uuid,
        run_id: Uuid,
        outcome: RunOutcome,
    ) -> Result<()> {
        for _ in 0..APPEND_ATTEMPTS {
            let head = self
                .history(protocol_id)
                .await?
                .last()
                .map_or(0, |e| e.revision);
            let finished = self
                .submit(
                    protocol_id,
                    AppendCommand {
                        command_id: Uuid::new_v4(),
                        actor: Actor::System,
                        expected_revision: head,
                        event: ProtocolEvent::RunFinished {
                            run_id,
                            outcome: outcome.clone(),
                        },
                    },
                )
                .await;
            match finished {
                Ok(_) => {
                    return self
                        .storage
                        .release_dispatch(run_id)
                        .await
                        .map_err(Into::into);
                }
                Err(Error::Storage(error))
                    if matches!(error, crate::storage::error::Error::RevisionConflict { .. }) => {}
                Err(error) => return Err(error),
            }
        }
        Err(Error::Unknown(format!(
            "the protocol head kept advancing while finishing run {run_id}"
        )))
    }

    /// Validate a lifecycle event and append against the caller's observed
    /// revision. Keep the exact command for retries. Concurrent changes return
    /// a storage conflict so the caller can reload and reconsider its command.
    /// Runs enter through [`Self::request_run`], which also records their
    /// dispatch; a request submitted here is rejected.
    pub async fn submit(&self, protocol_id: Uuid, command: AppendCommand) -> Result<StoredEvent> {
        let history = self.history(protocol_id).await?;
        // Storage checks the entire original command, including its revision.
        // Check retries first, before applying lifecycle rules to current state.
        if history
            .iter()
            .any(|entry| entry.command_id == command.command_id)
        {
            return Ok(self.storage.append(protocol_id, command).await?);
        }
        let actual = history.last().map_or(0, |entry| entry.revision);
        if actual != command.expected_revision {
            return Err(crate::storage::error::Error::RevisionConflict {
                expected: command.expected_revision,
                actual,
            }
            .into());
        }
        let valid = match &command.event {
            ProtocolEvent::Registered { version_id, .. } => !history.iter().any(|entry| {
                matches!(
                    &entry.event,
                    ProtocolEvent::Registered { version_id: existing, .. } if existing == version_id
                )
            }),
            ProtocolEvent::RunRequested { .. } => false,
            ProtocolEvent::RunFinished { run_id, .. } => {
                let mut mine = history
                    .iter()
                    .filter(|entry| is_run(&entry.event, *run_id))
                    .map(|entry| &entry.event);
                matches!(mine.next(), Some(ProtocolEvent::RunRequested { .. }))
                    && mine.all(|event| matches!(event, ProtocolEvent::RunRequested { .. }))
            }
            ProtocolEvent::Reviewed { run_id, .. } => history.iter().any(|entry| {
                matches!(
                    &entry.event,
                    ProtocolEvent::RunFinished {
                        run_id: existing, outcome: RunOutcome::Succeeded { .. },
                    } if existing == run_id
                )
            }),
        };
        if !valid {
            return Err(Error::InvalidTransition(
                "register a unique version, finish a requested run once, and review a successful run"
                    .into(),
            ));
        }
        Ok(self.storage.append(protocol_id, command).await?)
    }
}

fn is_run(event: &ProtocolEvent, run_id: Uuid) -> bool {
    matches!(
        event,
        ProtocolEvent::RunRequested { run_id: existing, .. }
        | ProtocolEvent::RunFinished { run_id: existing, .. }
        | ProtocolEvent::Reviewed { run_id: existing, .. } if *existing == run_id
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::SqliteStorage;

    /// A service over a file database and artifact directory, plus its protocol.
    async fn service() -> (tempfile::TempDir, ProtocolService, Uuid) {
        let directory = tempfile::tempdir().unwrap();
        let storage = Box::new(
            SqliteStorage::open(directory.path().join("protocol.db"))
                .await
                .unwrap(),
        );
        let service =
            ProtocolService::new(storage, Arc::new(DirectoryArtifacts::new(directory.path())));
        (directory, service, Uuid::from_u128(1))
    }

    fn tree() -> ResearchTree {
        let node = |id: u128, title: &str| crate::tree::ResearchNode {
            node_id: Uuid::from_u128(id),
            title: title.into(),
            description: String::new(),
        };
        let mut tree = ResearchTree::new(Uuid::from_u128(9), node(10, "question"));
        let child = tree.add_child(tree.root(), node(11, "analysis")).unwrap();
        tree.add_child(child, node(12, "check")).unwrap();
        tree
    }

    fn spec(backend: ExecutionBackend) -> ExecutionSpec {
        ExecutionSpec {
            backend,
            definition: serde_json::json!({ "flow": "frozen" }),
            inputs: Default::default(),
            software: [("r-base".to_owned(), "sha256:abc".to_owned())].into(),
        }
    }

    fn actor(id: u128) -> Actor {
        Actor::Agent {
            agent_id: Uuid::from_u128(id),
        }
    }

    fn version_of(event: &ProtocolEvent) -> Uuid {
        match event {
            ProtocolEvent::Registered { version_id, .. } => *version_id,
            _ => panic!("registration event"),
        }
    }

    fn run_of(event: &ProtocolEvent) -> Uuid {
        match event {
            ProtocolEvent::RunRequested { run_id, .. } => *run_id,
            _ => panic!("run request"),
        }
    }

    /// Records what it was given and finishes only when released.
    struct FakeExecutor {
        calls: std::sync::Mutex<Vec<(Uuid, ExecutionSpec)>>,
        outcome: RunOutcome,
        gate: tokio::sync::Notify,
    }

    #[async_trait::async_trait]
    impl Executor for FakeExecutor {
        async fn execute(&self, run_id: Uuid, spec: &ExecutionSpec) -> Result<RunOutcome> {
            self.calls.lock().unwrap().push((run_id, spec.clone()));
            self.gate.notified().await;
            Ok(self.outcome.clone())
        }
    }

    fn executor(outcome: RunOutcome) -> Arc<FakeExecutor> {
        Arc::new(FakeExecutor {
            calls: std::sync::Mutex::new(Vec::new()),
            outcome,
            gate: tokio::sync::Notify::new(),
        })
    }

    async fn pending(service: &ProtocolService) -> usize {
        service.storage.pending_dispatches().await.unwrap().len()
    }

    #[tokio::test]
    async fn version_survives_reopen_and_tampering_is_detected() {
        let (directory, service, protocol) = service().await;
        let registered = service
            .register(
                protocol,
                actor(100),
                Uuid::from_u128(20),
                0,
                &tree(),
                Some(spec(ExecutionBackend::Dag)),
            )
            .await
            .unwrap();
        let ProtocolEvent::Registered { plan_snapshot, .. } = &registered.event else {
            panic!("registration event")
        };
        let snapshot = DirectoryArtifacts::new(directory.path()).path(plan_snapshot);
        let frozen = std::fs::read(&snapshot).unwrap();
        drop(service);
        // Another process reopens the same directory.
        let reopened = ProtocolService::new(
            Box::new(
                SqliteStorage::open(directory.path().join("protocol.db"))
                    .await
                    .unwrap(),
            ),
            Arc::new(DirectoryArtifacts::new(directory.path())),
        );
        let version_id = version_of(&registered.event);
        let version = reopened
            .version(protocol, version_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(version.plan.snapshot(), tree().snapshot());
        assert_eq!(version.execution, Some(spec(ExecutionBackend::Dag)));
        assert_eq!(version.revision, 1);
        std::fs::write(&snapshot, b"{}").unwrap();
        assert!(matches!(
            reopened.version(protocol, version_id).await,
            Err(Error::ArtifactTampered { .. })
        ));
        std::fs::write(snapshot, frozen).unwrap();
        assert!(
            reopened
                .version(protocol, Uuid::from_u128(99))
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn dispatched_run_records_its_outcome_once() {
        let (_directory, service, protocol) = service().await;
        let executor = executor(RunOutcome::Succeeded {
            manifest: ArtifactRef::of(b"manifest"),
        });
        let service = service.with_executor(ExecutionBackend::Dag, executor.clone());
        let version_id = version_of(
            &service
                .register(
                    protocol,
                    actor(100),
                    Uuid::from_u128(20),
                    0,
                    &tree(),
                    Some(spec(ExecutionBackend::Dag)),
                )
                .await
                .unwrap()
                .event,
        );
        let request = service
            .request_run(protocol, actor(100), Uuid::from_u128(30), version_id)
            .await
            .unwrap();
        let run_id = run_of(&request.event);
        // The same command returns the original run instead of dispatching again.
        assert_eq!(
            service
                .request_run(protocol, actor(100), Uuid::from_u128(30), version_id)
                .await
                .unwrap(),
            request
        );
        // A new command is a deliberate new attempt with its own run.
        let second = service
            .request_run(protocol, actor(100), Uuid::from_u128(31), version_id)
            .await
            .unwrap();
        assert_ne!(run_of(&second.event), run_id);
        // Both dispatches reach the executor, each with the frozen specification.
        let calls = loop {
            let calls = executor.calls.lock().unwrap().clone();
            if calls.len() == 2 {
                break calls;
            }
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        };
        assert_eq!(calls[0], (run_id, spec(ExecutionBackend::Dag)));
        assert_eq!(
            calls[1],
            (run_of(&second.event), spec(ExecutionBackend::Dag))
        );
        assert!(
            service
                .run(protocol, run_id)
                .await
                .unwrap()
                .unwrap()
                .outcome
                .is_none()
        );
        assert_eq!(pending(&service).await, 2);
        executor.gate.notify_waiters();
        let run = loop {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            let run = service
                .run(protocol, run_id)
                .await
                .unwrap()
                .clone()
                .unwrap();
            if run.outcome.is_some() && pending(&service).await == 0 {
                break run;
            }
        };
        assert_eq!(run.version_id, version_id);
        assert_eq!(
            run.outcome,
            Some(RunOutcome::Succeeded {
                manifest: ArtifactRef::of(b"manifest")
            })
        );
        // Two requests and two outcomes follow the registration, nothing else.
        assert_eq!(service.history(protocol).await.unwrap().len(), 5);
        assert_eq!(
            service
                .submit(
                    protocol,
                    AppendCommand {
                        command_id: Uuid::from_u128(50),
                        actor: actor(100),
                        expected_revision: 5,
                        event: ProtocolEvent::Reviewed {
                            run_id,
                            decision: ReviewDecision::Approved,
                            rationale: "verified".into(),
                        },
                    },
                )
                .await
                .unwrap()
                .event,
            ProtocolEvent::Reviewed {
                run_id,
                decision: ReviewDecision::Approved,
                rationale: "verified".into(),
            }
        );
        assert_eq!(
            service.run(protocol, run_id).await.unwrap().unwrap().review,
            Some((ReviewDecision::Approved, "verified".into()))
        );
    }

    #[tokio::test]
    async fn rejected_requests_never_reach_the_executor() {
        let (_directory, service, protocol) = service().await;
        let executor = executor(RunOutcome::Cancelled { diagnostics: None });
        let service = service.with_executor(ExecutionBackend::Dag, executor.clone());
        let readonly = version_of(
            &service
                .register(protocol, actor(100), Uuid::from_u128(20), 0, &tree(), None)
                .await
                .unwrap()
                .event,
        );
        let unbound = version_of(
            &service
                .register(
                    protocol,
                    actor(100),
                    Uuid::from_u128(21),
                    1,
                    &tree(),
                    Some(spec(ExecutionBackend::Script)),
                )
                .await
                .unwrap()
                .event,
        );
        for (command, version) in [(30, readonly), (31, unbound), (32, Uuid::from_u128(99))] {
            assert!(
                service
                    .request_run(protocol, actor(100), Uuid::from_u128(command), version)
                    .await
                    .is_err()
            );
        }
        // A request submitted directly would leave a run that nothing dispatches.
        assert!(matches!(
            service
                .submit(
                    protocol,
                    AppendCommand {
                        command_id: Uuid::from_u128(40),
                        actor: actor(100),
                        expected_revision: 2,
                        event: ProtocolEvent::RunRequested {
                            run_id: Uuid::from_u128(41),
                            version_id: readonly,
                        },
                    },
                )
                .await,
            Err(Error::InvalidTransition(_))
        ));
        assert!(executor.calls.lock().unwrap().is_empty());
        assert_eq!(pending(&service).await, 0);
        assert_eq!(service.history(protocol).await.unwrap().len(), 2);
    }
}
