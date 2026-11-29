//! Runtime service for the research protocol.

use std::num::NonZeroU32;

use uuid::Uuid;

use crate::error::{Error, Result};
use crate::storage::{AppendCommand, StorageInterface, StoredEvent};

mod artifact;
mod event;
mod review;
mod run;

pub use artifact::ArtifactRef;
pub use event::ProtocolEvent;
pub use review::ReviewDecision;
pub use run::{ExecutionBackend, RunOutcome};

pub struct ProtocolService {
    storage: Box<dyn StorageInterface>,
}

impl ProtocolService {
    pub fn new(storage: Box<dyn StorageInterface>) -> Self {
        Self { storage }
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

    /// Validate a lifecycle event and append against the caller's observed
    /// revision. Keep the exact command for retries. Concurrent changes return
    /// a storage conflict so the caller can reload and reconsider its command.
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
            ProtocolEvent::RunRequested { run_id, version_id } => history.iter().any(|entry| {
                matches!(
                    &entry.event,
                    ProtocolEvent::Registered { version_id: existing, .. } if existing == version_id
                )
            }) && !history.iter().any(
                |entry| {
                    matches!(
                        &entry.event,
                        ProtocolEvent::RunRequested { run_id: existing, .. } if existing == run_id
                    )
                },
            ),
            ProtocolEvent::RunFinished { run_id, .. } => {
                history.iter().any(|entry| {
                    matches!(
                        &entry.event,
                        ProtocolEvent::RunRequested { run_id: existing, .. } if existing == run_id
                    )
                }) && !history.iter().any(|entry| {
                    matches!(
                        &entry.event,
                        ProtocolEvent::RunFinished { run_id: existing, .. } if existing == run_id
                    )
                })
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
                "register a unique version, request a unique run of a registered version, finish it once, and review a successful run".into()
            ));
        }
        Ok(self.storage.append(protocol_id, command).await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::SqliteStorage;

    #[tokio::test]
    async fn lifecycle_and_retry_after_completion() {
        let service = ProtocolService::new(Box::new(SqliteStorage::in_memory().await.unwrap()));
        let protocol = Uuid::from_u128(1);
        let version = Uuid::from_u128(2);
        let run = Uuid::from_u128(3);
        let artifact = ArtifactRef {
            location: "snapshot.json".into(),
            sha256: [0; 32],
        };
        let request = AppendCommand {
            command_id: Uuid::from_u128(10),
            actor: crate::storage::Actor::Agent {
                agent_id: Uuid::from_u128(100),
            },
            expected_revision: 0,
            event: ProtocolEvent::RunRequested {
                run_id: run,
                version_id: version,
            },
        };
        assert!(matches!(
            service.submit(protocol, request.clone()).await,
            Err(Error::InvalidTransition(_))
        ));
        let registration = AppendCommand {
            command_id: Uuid::from_u128(11),
            actor: crate::storage::Actor::Agent {
                agent_id: Uuid::from_u128(100),
            },
            expected_revision: 0,
            event: ProtocolEvent::Registered {
                version_id: version,
                plan_snapshot: artifact.clone(),
            },
        };
        let registered = service
            .submit(protocol, registration.clone())
            .await
            .unwrap();
        let mut request = request;
        request.expected_revision = 1;
        service.submit(protocol, request).await.unwrap();
        let review = AppendCommand {
            command_id: Uuid::from_u128(12),
            actor: crate::storage::Actor::Agent {
                agent_id: Uuid::from_u128(101),
            },
            expected_revision: 2,
            event: ProtocolEvent::Reviewed {
                run_id: run,
                decision: ReviewDecision::Approved,
                rationale: "verified".into(),
            },
        };
        assert!(matches!(
            service.submit(protocol, review.clone()).await,
            Err(Error::InvalidTransition(_))
        ));
        let finish = AppendCommand {
            command_id: Uuid::from_u128(13),
            actor: crate::storage::Actor::Agent {
                agent_id: Uuid::from_u128(102),
            },
            expected_revision: 2,
            event: ProtocolEvent::RunFinished {
                run_id: run,
                outcome: RunOutcome::Succeeded { manifest: artifact },
            },
        };
        service.submit(protocol, finish.clone()).await.unwrap();
        let mut duplicate_finish = finish;
        duplicate_finish.command_id = Uuid::from_u128(14);
        duplicate_finish.expected_revision = 3;
        assert!(matches!(
            service.submit(protocol, duplicate_finish).await,
            Err(Error::InvalidTransition(_))
        ));
        let mut review = review;
        review.expected_revision = 3;
        service.submit(protocol, review).await.unwrap();
        assert_eq!(
            service.submit(protocol, registration).await.unwrap(),
            registered
        );
        assert_eq!(service.history(protocol).await.unwrap().len(), 4);
    }
}
