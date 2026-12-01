use super::{
    AppendCommand, StorageInterface, StoredEvent,
    error::{Error, Result},
};
use crate::tree::ResearchSnapshot;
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
        let protocol = protocol_id.to_string();
        let command_json = serde_json::to_string(&command)?;
        // Reserve the SQLite writer before reading, including across instances.
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        if let Some(row) = sqlx::query("SELECT command_json, event_json FROM protocol_events WHERE protocol_id = ? AND command_id = ?")
            .bind(&protocol).bind(command.command_id.to_string()).fetch_optional(&mut *tx).await? {
            if row.try_get::<String, _>("command_json")? != command_json {
                return Err(Error::CommandConflict { command_id: command.command_id });
            }
            let event = serde_json::from_str(&row.try_get::<String, _>("event_json")?)?;
            tx.commit().await?;
            return Ok(event);
        }
        let actual: i64 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(revision), 0) FROM protocol_events WHERE protocol_id = ?",
        )
        .bind(&protocol)
        .fetch_one(&mut *tx)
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
            actor: command.actor,
            event: command.event,
        };
        sqlx::query("INSERT INTO protocol_events (protocol_id, revision, command_id, command_json, event_json) VALUES (?, ?, ?, ?, ?)")
            .bind(protocol).bind(revision).bind(event.command_id.to_string())
            .bind(command_json).bind(serde_json::to_string(&event)?).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(event)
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

    async fn insert_tree(&self, snapshot: &ResearchSnapshot) -> Result<()> {
        let inserted = sqlx::query("INSERT INTO research_trees (research_id, snapshot_json, updated_at) VALUES (?, ?, ?) ON CONFLICT(research_id) DO NOTHING")
            .bind(snapshot.research_id.to_string())
            .bind(serde_json::to_string(snapshot)?)
            .bind(unix_seconds())
            .execute(&self.pool)
            .await?
            .rows_affected();
        if inserted == 0 {
            return Err(Error::TreeExists {
                research_id: snapshot.research_id,
            });
        }
        Ok(())
    }

    async fn update_tree(&self, snapshot: &ResearchSnapshot) -> Result<()> {
        let updated = sqlx::query(
            "UPDATE research_trees SET snapshot_json = ?, updated_at = ? WHERE research_id = ?",
        )
        .bind(serde_json::to_string(snapshot)?)
        .bind(unix_seconds())
        .bind(snapshot.research_id.to_string())
        .execute(&self.pool)
        .await?
        .rows_affected();
        if updated == 0 {
            return Err(Error::TreeNotFound {
                research_id: snapshot.research_id,
            });
        }
        Ok(())
    }

    async fn get_tree(&self, research_id: Uuid) -> Result<Option<ResearchSnapshot>> {
        let row = sqlx::query("SELECT snapshot_json FROM research_trees WHERE research_id = ?")
            .bind(research_id.to_string())
            .fetch_optional(&self.pool)
            .await?;
        row.map(|row| {
            Ok(serde_json::from_str(
                &row.try_get::<String, _>("snapshot_json")?,
            )?)
        })
        .transpose()
    }

    async fn delete_tree(&self, research_id: Uuid) -> Result<bool> {
        let deleted = sqlx::query("DELETE FROM research_trees WHERE research_id = ?")
            .bind(research_id.to_string())
            .execute(&self.pool)
            .await?
            .rows_affected();
        Ok(deleted > 0)
    }

    async fn list_trees(&self) -> Result<Vec<ResearchSnapshot>> {
        let rows = sqlx::query("SELECT snapshot_json FROM research_trees ORDER BY research_id")
            .fetch_all(&self.pool)
            .await?;
        rows.into_iter()
            .map(|row| {
                Ok(serde_json::from_str(
                    &row.try_get::<String, _>("snapshot_json")?,
                )?)
            })
            .collect()
    }
}

fn unix_seconds() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::ProtocolEvent;

    fn command(id: u128, version: u128) -> AppendCommand {
        AppendCommand {
            command_id: Uuid::from_u128(id),
            actor: crate::storage::Actor::Agent {
                agent_id: Uuid::from_u128(100),
            },
            expected_revision: 0,
            event: ProtocolEvent::Registered {
                version_id: Uuid::from_u128(version),
            },
        }
    }

    #[tokio::test]
    async fn concurrent_append_retry_and_pagination() {
        let storage = SqliteStorage::in_memory().await.unwrap();
        let protocol = Uuid::from_u128(1);
        let command = command(2, 3);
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
