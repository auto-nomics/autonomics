use super::{
    RecordedEvent, StorageInterface,
    error::{Error, Result},
};
use async_trait::async_trait;
use sqlx::{
    Row, SqlitePool,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};
use std::{
    path::Path,
    time::{Duration, SystemTime},
};
use uuid::Uuid;

use crate::tree::{ResearchSnapshot, TreeEvent};

pub struct SqliteStorage {
    pool: SqlitePool,
}

impl SqliteStorage {
    /// Open or create a database. Parent directories must already exist.
    pub async fn open(path: impl AsRef<Path>) -> Result<Self> {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(
                SqliteConnectOptions::new()
                    .filename(path.as_ref())
                    .create_if_missing(true)
                    .foreign_keys(true)
                    .busy_timeout(Duration::from_secs(30)),
            )
            .await?;
        sqlx::migrate!().run(&pool).await?;
        Ok(Self { pool })
    }
}

/// Refuse a change that was based on a state the tree has moved on from.
/// A tree is identified by the position of its last event, if any.
fn check_head(research_id: Uuid, expected: Option<u64>, actual: Option<u64>) -> Result<()> {
    match (expected, actual) {
        (None, Some(_)) => Err(Error::TreeExists { research_id }),
        (Some(_), None) => Err(Error::TreeNotFound { research_id }),
        (Some(before), Some(after)) if before != after => Err(Error::RevisionConflict {
            research_id,
            expected,
            actual,
        }),
        _ => Ok(()),
    }
}

#[async_trait]
impl StorageInterface for SqliteStorage {
    async fn append(
        &self,
        research_id: Uuid,
        expected_seq: Option<u64>,
        event: &TreeEvent,
        snapshot: &ResearchSnapshot,
    ) -> Result<u64> {
        let research = research_id.to_string();
        // One writer at a time, so the head read below cannot go stale.
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let head: Option<i64> =
            sqlx::query_scalar("SELECT MAX(seq) FROM research_events WHERE research_id = ?")
                .bind(&research)
                .fetch_one(&mut *tx)
                .await?;
        check_head(research_id, expected_seq, head.map(|seq| seq as u64))?;
        if expected_seq.is_none() {
            sqlx::query("INSERT INTO research_trees (research_id) VALUES (?)")
                .bind(&research)
                .execute(&mut *tx)
                .await?;
        }

        let seq = sqlx::query(
            "INSERT INTO research_events (research_id, event_json, recorded_at) VALUES (?, ?, ?)",
        )
        .bind(&research)
        .bind(serde_json::to_string(event)?)
        .bind(unix_seconds())
        .execute(&mut *tx)
        .await?
        .last_insert_rowid();
        sqlx::query("INSERT INTO research_snapshots (research_id, seq, snapshot_json) VALUES (?, ?, ?) ON CONFLICT(research_id) DO UPDATE SET seq = excluded.seq, snapshot_json = excluded.snapshot_json")
            .bind(&research)
            .bind(seq)
            .bind(serde_json::to_string(snapshot)?)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(seq as u64)
    }

    async fn snapshot(&self, research_id: Uuid) -> Result<Option<(u64, ResearchSnapshot)>> {
        let row =
            sqlx::query("SELECT seq, snapshot_json FROM research_snapshots WHERE research_id = ?")
                .bind(research_id.to_string())
                .fetch_optional(&self.pool)
                .await?;
        row.map(|row| {
            Ok((
                row.try_get::<i64, _>("seq")? as u64,
                serde_json::from_str(&row.try_get::<String, _>("snapshot_json")?)?,
            ))
        })
        .transpose()
    }

    async fn events(
        &self,
        research_id: Uuid,
        up_to_seq: Option<u64>,
    ) -> Result<Vec<RecordedEvent>> {
        let up_to = up_to_seq.map(|seq| i64::try_from(seq).unwrap_or(i64::MAX));
        let rows = sqlx::query("SELECT seq, event_json FROM research_events WHERE research_id = ? AND (? IS NULL OR seq <= ?) ORDER BY seq")
            .bind(research_id.to_string())
            .bind(up_to)
            .bind(up_to)
            .fetch_all(&self.pool)
            .await?;
        rows.into_iter()
            .map(|row| {
                Ok(RecordedEvent {
                    seq: row.try_get::<i64, _>("seq")? as u64,
                    event: serde_json::from_str(&row.try_get::<String, _>("event_json")?)?,
                })
            })
            .collect()
    }

    async fn delete_tree(&self, research_id: Uuid) -> Result<bool> {
        let research = research_id.to_string();
        // Events and snapshots follow the tree: both reference it with a cascade.
        let removed = sqlx::query("DELETE FROM research_trees WHERE research_id = ?")
            .bind(&research)
            .execute(&self.pool)
            .await?
            .rows_affected();
        Ok(removed > 0)
    }

    async fn list_trees(&self) -> Result<Vec<(Uuid, u64)>> {
        let rows = sqlx::query(
            "SELECT t.research_id, s.seq FROM research_trees t \
             JOIN research_snapshots s ON s.research_id = t.research_id ORDER BY t.research_id",
        )
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|row| {
                Ok((
                    parse_id(row.try_get::<String, _>("research_id")?)?,
                    row.try_get::<i64, _>("seq")? as u64,
                ))
            })
            .collect()
    }
}

fn parse_id(text: String) -> Result<Uuid> {
    Uuid::parse_str(&text)
        .map_err(|error| Error::InvalidData(format!("`{text}` is not an ID: {error}")))
}

fn unix_seconds() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::{ResearchNode, ResearchTree};

    fn added(parent: u128, node: u128) -> TreeEvent {
        TreeEvent::node_added(
            Uuid::from_u128(parent),
            &ResearchNode {
                node_id: Uuid::from_u128(node),
                title: "Analysis".into(),
                description: String::new(),
            },
        )
    }

    /// The tree as it stands after each event, starting before any of them.
    fn snapshots(history: &[TreeEvent]) -> Vec<ResearchSnapshot> {
        let mut tree = ResearchTree::with_root(Uuid::from_u128(1), Uuid::from_u128(10));
        let mut snapshots = vec![tree.snapshot()];
        for event in &history[1..] {
            tree.apply(event).unwrap();
            snapshots.push(tree.snapshot());
        }
        snapshots
    }

    #[tokio::test]
    async fn appends_move_the_head_and_refuse_stale_changes() {
        let storage = SqliteStorage::open(":memory:").await.unwrap();
        let research = Uuid::from_u128(1);
        let history = [
            TreeEvent::Created {
                root_id: Uuid::from_u128(10),
            },
            added(10, 11),
            added(10, 12),
        ];
        let snapshots = snapshots(&history);
        assert_eq!(
            storage
                .append(research, None, &history[0], &snapshots[0])
                .await
                .unwrap(),
            1
        );

        // A tree that exists cannot be created again.
        assert!(matches!(
            storage
                .append(research, None, &history[0], &snapshots[0])
                .await,
            Err(Error::TreeExists { .. })
        ));
        assert_eq!(
            storage
                .append(research, Some(1), &history[1], &snapshots[1])
                .await
                .unwrap(),
            2
        );
        // A change based on an event the tree has moved past changes nothing.
        assert!(matches!(
            storage
                .append(research, Some(1), &history[2], &snapshots[2])
                .await,
            Err(Error::RevisionConflict {
                expected: Some(1),
                actual: Some(2),
                ..
            })
        ));
        assert_eq!(storage.snapshot(research).await.unwrap().unwrap().0, 2);
        assert_eq!(storage.events(research, None).await.unwrap().len(), 2);
        assert_eq!(
            storage
                .append(research, Some(2), &history[2], &snapshots[2])
                .await
                .unwrap(),
            3
        );
        assert_eq!(
            storage.snapshot(research).await.unwrap().unwrap(),
            (3, snapshots[2].clone())
        );

        // The log reads back whole or cut short, and trees are kept apart.
        let events = storage.events(research, None).await.unwrap();
        assert_eq!(
            events.iter().map(|event| event.seq).collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        assert_eq!(events[1].event, history[1]);
        assert_eq!(
            storage.events(research, Some(2)).await.unwrap(),
            events[..2]
        );
        let other = Uuid::from_u128(2);
        assert!(matches!(
            storage
                .append(other, Some(1), &history[1], &snapshots[1])
                .await,
            Err(Error::TreeNotFound { .. })
        ));
        assert!(storage.snapshot(other).await.unwrap().is_none());

        assert_eq!(storage.list_trees().await.unwrap(), vec![(research, 3)]);
        assert!(storage.delete_tree(research).await.unwrap());
        assert!(!storage.delete_tree(research).await.unwrap());
        assert!(storage.snapshot(research).await.unwrap().is_none());
        assert!(storage.events(research, None).await.unwrap().is_empty());
        assert!(storage.list_trees().await.unwrap().is_empty());
        // Foreign keys are enforced: nothing can be recorded for a tree that
        // does not exist.
        for sql in [
            "INSERT INTO research_events (research_id, event_json, recorded_at) VALUES ('00000000-0000-0000-0000-000000000009', '{}', 0)",
            "INSERT INTO research_snapshots (research_id, seq, snapshot_json) VALUES ('00000000-0000-0000-0000-000000000009', 1, '{}')",
        ] {
            assert!(
                sqlx::query(sql).execute(&storage.pool).await.is_err(),
                "{sql}"
            );
        }
        // Positions are never reused: the log keeps counting after a removal.
        assert_eq!(
            storage
                .append(other, None, &history[0], &snapshots[0])
                .await
                .unwrap(),
            4
        );
    }
}
