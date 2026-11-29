use super::{
    AppendCommand, PendingDispatch, StorageInterface, StoredEvent,
    error::{Error, Result},
};
use crate::service::ProtocolEvent;
use async_trait::async_trait;
use sqlx::{
    Row, SqlitePool,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};
use std::{
    num::NonZeroU32,
    path::Path,
    time::{Duration, SystemTime},
};
use uuid::Uuid;

/// Insert one event unless its command was already stored. The caller owns
/// the transaction, so appends and queue changes commit together.
async fn append_in(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    protocol_id: Uuid,
    command: &AppendCommand,
) -> Result<StoredEvent> {
    let protocol = protocol_id.to_string();
    let command_json = serde_json::to_string(command)?;
    if let Some((stored_json, event_json)) = stored(tx, protocol_id, command.command_id).await? {
        if stored_json != command_json {
            return Err(Error::CommandConflict {
                command_id: command.command_id,
            });
        }
        return Ok(serde_json::from_str(&event_json)?);
    }
    let actual: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(revision), 0) FROM protocol_events WHERE protocol_id = ?",
    )
    .bind(&protocol)
    .fetch_one(&mut **tx)
    .await?;
    if actual as u64 != command.expected_revision {
        return Err(Error::RevisionConflict {
            expected: command.expected_revision,
            actual: actual as u64,
        });
    }
    let revision = actual
        .checked_add(1)
        .ok_or_else(|| Error::Unknown("revision exhausted".into()))?;
    let event = StoredEvent {
        revision: revision as u64,
        command_id: command.command_id,
        recorded_at: SystemTime::now(),
        actor: command.actor.clone(),
        event: command.event.clone(),
    };
    sqlx::query("INSERT INTO protocol_events (protocol_id, revision, command_id, command_json, event_json) VALUES (?, ?, ?, ?, ?)")
        .bind(protocol).bind(revision).bind(event.command_id.to_string())
        .bind(command_json).bind(serde_json::to_string(&event)?).execute(&mut **tx).await?;
    Ok(event)
}

/// The stored command and event of an earlier attempt, when there is one.
async fn stored(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    protocol_id: Uuid,
    command_id: Uuid,
) -> Result<Option<(String, String)>> {
    let row = sqlx::query("SELECT command_json, event_json FROM protocol_events WHERE protocol_id = ? AND command_id = ?")
        .bind(protocol_id.to_string()).bind(command_id.to_string()).fetch_optional(&mut **tx).await?;
    row.map(|row| Ok((row.try_get("command_json")?, row.try_get("event_json")?)))
        .transpose()
}

pub struct SqliteStorage {
    pool: SqlitePool,
}

impl SqliteStorage {
    /// Open or create a database. Parent directories must already exist.
    pub async fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::connect(
            SqliteConnectOptions::new()
                .filename(path)
                .create_if_missing(true),
        )
        .await
    }

    pub async fn in_memory() -> Result<Self> {
        Self::connect(SqliteConnectOptions::new().in_memory(true)).await
    }

    async fn connect(options: SqliteConnectOptions) -> Result<Self> {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options.busy_timeout(Duration::from_secs(30)))
            .await?;
        sqlx::migrate!().run(&pool).await?;
        Ok(Self { pool })
    }
}

#[async_trait]
impl StorageInterface for SqliteStorage {
    async fn append(&self, protocol_id: Uuid, command: AppendCommand) -> Result<StoredEvent> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let event = append_in(&mut tx, protocol_id, &command).await?;
        tx.commit().await?;
        Ok(event)
    }

    async fn enqueue(&self, protocol_id: Uuid, command: AppendCommand) -> Result<StoredEvent> {
        let (run_id, version_id) = match &command.event {
            ProtocolEvent::RunRequested { run_id, version_id } => (run_id, version_id),
            _ => return Err(Error::Unknown("only run requests can be dispatched".into())),
        };
        // Reserve the SQLite writer before reading, including across instances.
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let is_new = stored(&mut tx, protocol_id, command.command_id)
            .await?
            .is_none();
        if is_new {
            sqlx::query(
                "INSERT INTO dispatches (run_id, protocol_id, version_id) VALUES (?, ?, ?)",
            )
            .bind(run_id.to_string())
            .bind(protocol_id.to_string())
            .bind(version_id.to_string())
            .execute(&mut *tx)
            .await?;
        }
        let event = append_in(&mut tx, protocol_id, &command).await?;
        tx.commit().await?;
        Ok(event)
    }

    async fn pending_dispatches(&self) -> Result<Vec<PendingDispatch>> {
        let rows = sqlx::query("SELECT run_id, protocol_id, version_id FROM dispatches")
            .fetch_all(&self.pool)
            .await?;
        rows.into_iter()
            .map(|row| {
                let id = |column: &str| {
                    Uuid::parse_str(&row.try_get::<String, _>(column)?)
                        .map_err(|error| Error::Unknown(error.to_string()))
                };
                Ok(PendingDispatch {
                    run_id: id("run_id")?,
                    protocol_id: id("protocol_id")?,
                    version_id: id("version_id")?,
                })
            })
            .collect()
    }

    async fn release_dispatch(&self, run_id: Uuid) -> Result<()> {
        sqlx::query("DELETE FROM dispatches WHERE run_id = ?")
            .bind(run_id.to_string())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    async fn read(
        &self,
        protocol_id: Uuid,
        after_revision: u64,
        limit: NonZeroU32,
    ) -> Result<Vec<StoredEvent>> {
        let Ok(cursor) = i64::try_from(after_revision) else {
            return Ok(Vec::new());
        };
        let rows = sqlx::query("SELECT event_json FROM protocol_events WHERE protocol_id = ? AND revision > ? ORDER BY revision LIMIT ?")
            .bind(protocol_id.to_string()).bind(cursor).bind(i64::from(limit.get())).fetch_all(&self.pool).await?;
        rows.into_iter()
            .map(|row| {
                Ok(serde_json::from_str(
                    &row.try_get::<String, _>("event_json")?,
                )?)
            })
            .collect()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::ProtocolEvent;

    #[tokio::test]
    async fn concurrent_append_retry_and_pagination() {
        let storage = SqliteStorage::in_memory().await.unwrap();
        let protocol = Uuid::from_u128(1);
        let command = AppendCommand {
            command_id: Uuid::from_u128(2),
            actor: crate::storage::Actor::Agent {
                agent_id: Uuid::from_u128(100),
            },
            expected_revision: 0,
            event: ProtocolEvent::RunRequested {
                run_id: Uuid::from_u128(3),
                version_id: Uuid::from_u128(4),
            },
        };
        let mut competing = command.clone();
        competing.command_id = Uuid::from_u128(5);
        let (a, b) = tokio::join!(
            storage.append(protocol, command.clone()),
            storage.append(protocol, competing)
        );
        assert!(a.is_ok());
        assert!(matches!(b, Err(Error::RevisionConflict { actual: 1, .. })));
        assert_eq!(
            storage.append(protocol, command.clone()).await.unwrap(),
            a.unwrap()
        );
        let mut changed = command.clone();
        changed.actor = crate::storage::Actor::Agent {
            agent_id: Uuid::from_u128(103),
        };
        assert!(matches!(
            storage.append(protocol, changed).await,
            Err(Error::CommandConflict { .. })
        ));
        let page = storage
            .read(protocol, 0, NonZeroU32::new(1).unwrap())
            .await
            .unwrap();
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].actor, command.actor);
        assert!(
            storage
                .read(protocol, page[0].revision, NonZeroU32::new(1).unwrap())
                .await
                .unwrap()
                .is_empty()
        );
    }
}
