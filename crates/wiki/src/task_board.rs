use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;
use turso::Connection;
use uuid::Uuid;

use crate::storage::error::Result;

pub const WORKER_NAMES: [&str; 2] = ["wiki_task_worker_1", "wiki_task_worker_2"];

pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS wiki_tasks (
    id TEXT PRIMARY KEY,
    entry_id TEXT NOT NULL,
    entry_mtime INTEGER NOT NULL,
    quote TEXT NOT NULL,
    instruction TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending',
    claimant TEXT,
    claim_token TEXT,
    lease_until INTEGER,
    result TEXT,
    completed_at INTEGER
);
CREATE INDEX IF NOT EXISTS idx_wiki_tasks_entry ON wiki_tasks(entry_id, created_at);
CREATE INDEX IF NOT EXISTS idx_wiki_tasks_queue ON wiki_tasks(status, created_at);
";

const FIELDS: &str =
    "id, entry_id, entry_mtime, quote, instruction, status, claimant, result, completed_at";

#[derive(Clone)]
pub struct TaskBoard(pub(crate) Arc<Mutex<Connection>>);

#[derive(Debug, Serialize)]
pub struct Task {
    pub id: String,
    pub entry_id: String,
    pub entry_mtime: i64,
    pub quote: String,
    pub instruction: String,
    pub status: String,
    pub claimant: Option<String>,
    pub result: Option<String>,
    pub completed_at: Option<i64>,
}

#[derive(Deserialize)]
pub struct NewTask {
    pub entry_id: Uuid,
    pub entry_mtime: i64,
    pub quote: String,
    pub instruction: String,
}

fn read(row: &turso::Row) -> Result<Task> {
    Ok(Task {
        id: row.get(0)?,
        entry_id: row.get(1)?,
        entry_mtime: row.get(2)?,
        quote: row.get(3)?,
        instruction: row.get(4)?,
        status: row.get(5)?,
        claimant: row.get(6)?,
        result: row.get(7)?,
        completed_at: row.get(8)?,
    })
}

impl TaskBoard {
    /// The selected quote is rendered text. Check its source revision atomically
    /// because Markdown formatting can change how the quote appears in source.
    pub async fn create(&self, task: NewTask) -> Result<Option<String>> {
        let id = Uuid::new_v4().to_string();
        let conn = self.0.lock().await;
        let inserted = conn
            .execute(
                "INSERT INTO wiki_tasks (id, entry_id, entry_mtime, quote, instruction, created_at)
             SELECT ?1, id, mtime, ?4, ?5, unixepoch() FROM entries
             WHERE id=?2 AND mtime=?3 AND deleted_at IS NULL",
                (
                    id.as_str(),
                    task.entry_id.to_string(),
                    task.entry_mtime,
                    task.quote,
                    task.instruction,
                ),
            )
            .await?;
        Ok((inserted == 1).then_some(id))
    }

    pub async fn list(
        &self,
        entry_id: Option<Uuid>,
        offset: i64,
        completed_only: bool,
    ) -> Result<Vec<Task>> {
        let conn = self.0.lock().await;
        let mut rows = conn
            .query(
                &format!(
                    "SELECT {FIELDS} FROM wiki_tasks WHERE (?1 IS NULL OR entry_id=?1) AND (?3=0 OR status='completed')
                      ORDER BY CASE WHEN ?3=1 THEN completed_at ELSE created_at END DESC, id DESC LIMIT 100 OFFSET ?2"
                ),
                (entry_id.map(|id| id.to_string()), offset, i64::from(completed_only)),
            )
            .await?;
        let mut tasks = Vec::new();
        while let Some(row) = rows.next().await? {
            tasks.push(read(&row)?);
        }
        Ok(tasks)
    }

    pub async fn has_pending(&self, agent: &str) -> Result<bool> {
        let conn = self.0.lock().await;
        let mut rows = conn
            .query(
                "SELECT 1 FROM wiki_tasks t JOIN entries e ON e.id=t.entry_id
             WHERE e.deleted_at IS NULL AND
                (t.status='pending' OR (t.status='claimed' AND t.lease_until<=unixepoch()))
             AND NOT EXISTS (SELECT 1 FROM wiki_tasks active WHERE active.claimant=?1
                     AND active.status='claimed' AND active.lease_until>unixepoch()) LIMIT 1",
                (agent,),
            )
            .await?;
        Ok(rows.next().await?.is_some())
    }

    pub async fn claim(&self, agent: &str) -> Result<Option<(Task, String)>> {
        let token = Uuid::new_v4().to_string();
        let conn = self.0.lock().await;
        let mut rows = conn
            .query(
                &format!(
                    "UPDATE wiki_tasks SET status='claimed', claimant=?1, claim_token=?2,
                       lease_until=unixepoch()+1800
                       WHERE id=(SELECT t.id FROM wiki_tasks t JOIN entries e ON e.id=t.entry_id
                         WHERE e.deleted_at IS NULL AND (t.status='pending'
                             OR (t.status='claimed' AND t.lease_until<=unixepoch()))
                         AND NOT EXISTS (SELECT 1 FROM wiki_tasks active WHERE active.claimant=?1
                           AND active.status='claimed' AND active.lease_until>unixepoch())
                         ORDER BY t.created_at, t.id LIMIT 1)
                       RETURNING {FIELDS}"
                ),
                (agent, token.as_str()),
            )
            .await?;
        let task = rows.next().await?.as_ref().map(read).transpose()?;
        // Step the statement to completion so the update commits.
        let _ = rows.next().await?;
        Ok(task.map(|task| (task, token)))
    }

    pub async fn complete(&self, agent: &str, id: Uuid, token: Uuid, result: &str) -> Result<bool> {
        let conn = self.0.lock().await;
        let updated = conn.execute(
            "UPDATE wiki_tasks SET status='completed', result=?4, completed_at=unixepoch()
             WHERE id=?1 AND claimant=?2 AND claim_token=?3 AND status='claimed' AND lease_until>unixepoch()",
            (id.to_string(), agent, token.to_string(), result),
        ).await?;
        Ok(updated == 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::{
        turso_wiki_storage::TursoWikiStorage,
        types::{KnowledgeEntryData, WikiEntryStorage},
    };

    #[tokio::test]
    async fn only_one_worker_claims_a_task_and_can_publish_its_result() {
        let storage = TursoWikiStorage::open_in_memory().await.unwrap();
        let board = storage.task_board().await.unwrap();
        let entry_id = Uuid::new_v4();
        storage
            .create_entry(KnowledgeEntryData {
                id: entry_id.to_string(),
                title: "Research note".into(),
                content: "An **observation** to verify.\n\n- First detail".into(),
                alias: vec![],
                tags: vec![],
                ctime: 1,
                mtime: 1,
            })
            .await
            .unwrap();
        let request = |entry_mtime| NewTask {
            entry_id,
            entry_mtime,
            quote: "An observation to verify.\n\nFirst detail".into(),
            instruction: "Verify the observation".into(),
        };
        assert!(board.create(request(2)).await.unwrap().is_none());
        let id = board.create(request(1)).await.unwrap().unwrap();
        let (a, b) = tokio::join!(board.claim("agent-a"), board.claim("agent-b"));
        let (a, b) = (a.unwrap(), b.unwrap());
        let (winner, loser, task, token) = match (a, b) {
            (Some((task, token)), None) => ("agent-a", "agent-b", task, token),
            (None, Some((task, token))) => ("agent-b", "agent-a", task, token),
            other => panic!("expected one successful claim, got {other:?}"),
        };
        assert_eq!(task.id, id);
        assert_eq!(task.quote, request(1).quote);
        let id = id.parse().unwrap();
        let token = token.parse().unwrap();
        assert!(
            !board
                .complete(loser, id, token, "wrong owner")
                .await
                .unwrap()
        );
        assert!(board.complete(winner, id, token, "verified").await.unwrap());
        let tasks = board.list(Some(entry_id), 0, true).await.unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].result.as_deref(), Some("verified"));
    }
}
