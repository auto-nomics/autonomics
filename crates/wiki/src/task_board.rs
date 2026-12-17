use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;
use turso::Connection;
use uuid::Uuid;

use crate::cells::{CellKind, PlanCell, PlanStep};
use crate::storage::error::Result;
use crate::storage::turso_wiki_storage::lock_tracked;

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
    completed_at INTEGER,
    step_id TEXT,
    cell_id TEXT,
    run_id TEXT
);
CREATE INDEX IF NOT EXISTS idx_wiki_tasks_entry ON wiki_tasks(entry_id, created_at);
CREATE INDEX IF NOT EXISTS idx_wiki_tasks_queue ON wiki_tasks(status, created_at);
CREATE TABLE IF NOT EXISTS wiki_artifacts (
    id TEXT PRIMARY KEY,
    entry_id TEXT NOT NULL,
    cell_id TEXT,
    step_id TEXT,
    task_id TEXT,
    kind TEXT NOT NULL,
    label TEXT NOT NULL,
    uri TEXT,
    run_id TEXT,
    flow_json TEXT,
    agent TEXT NOT NULL,
    superseded_by TEXT,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_wiki_artifacts_entry ON wiki_artifacts(entry_id, created_at);
";

/// Idempotent legacy-table migration for `wiki_tasks` and `wiki_artifacts`.
/// Must run on the disposable init connection in `TursoWikiStorage::open` after
/// `SCHEMA` has been executed, so `pragma_table_info` reads do not pin an MVCC
/// snapshot on the long-lived connection.
pub(crate) async fn migrate_schema(conn: &Connection) -> Result<()> {
    migrate_wiki_tasks(conn).await?;
    migrate_wiki_artifacts(conn).await?;
    Ok(())
}

async fn migrate_wiki_tasks(conn: &Connection) -> Result<()> {
    let mut existing = std::collections::HashSet::new();
    let mut rows = conn
        .query("SELECT name FROM pragma_table_info('wiki_tasks')", ())
        .await?;
    while let Some(row) = rows.next().await? {
        existing.insert(row.get::<String>(0)?);
    }
    drop(rows);

    for (col, ddl) in [
        ("step_id", "ALTER TABLE wiki_tasks ADD COLUMN step_id TEXT"),
        ("cell_id", "ALTER TABLE wiki_tasks ADD COLUMN cell_id TEXT"),
        ("run_id", "ALTER TABLE wiki_tasks ADD COLUMN run_id TEXT"),
    ] {
        if !existing.contains(col) {
            conn.execute(ddl, ()).await?;
        }
    }
    Ok(())
}

/// Upgrade pre-cell `wiki_artifacts` tables (which lacked `cell_id`, had a
/// `plan_id` column, and constrained `step_id` as `NOT NULL`).
async fn migrate_wiki_artifacts(conn: &Connection) -> Result<()> {
    let mut existing = std::collections::HashMap::new();
    let mut rows = conn
        .query(
            "SELECT name, \"notnull\" FROM pragma_table_info('wiki_artifacts')",
            (),
        )
        .await?;
    while let Some(row) = rows.next().await? {
        let name: String = row.get(0)?;
        let notnull: i64 = row.get(1)?;
        existing.insert(name, notnull != 0);
    }
    drop(rows);

    let has_cell_id = existing.contains_key("cell_id");
    let step_id_notnull = existing.get("step_id").copied().unwrap_or(false);
    if has_cell_id && !step_id_notnull {
        return Ok(());
    }

    let opt_col = |name: &'static str| -> &'static str {
        if existing.contains_key(name) {
            name
        } else {
            "NULL"
        }
    };
    let select_sql = format!(
        "INSERT INTO wiki_artifacts_new
           (id, entry_id, cell_id, step_id, task_id, kind, label, uri, run_id, flow_json, agent, superseded_by, created_at)
         SELECT id, entry_id, {}, {}, {}, kind, label, {}, {}, {}, agent, {}, created_at
         FROM wiki_artifacts",
        opt_col("cell_id"),
        opt_col("step_id"),
        opt_col("task_id"),
        opt_col("uri"),
        opt_col("run_id"),
        opt_col("flow_json"),
        opt_col("superseded_by"),
    );

    conn.execute("BEGIN", ()).await?;
    let rebuild = async {
        conn.execute_batch(
            "DROP TABLE IF EXISTS wiki_artifacts_new;
             CREATE TABLE wiki_artifacts_new (
                 id TEXT PRIMARY KEY,
                 entry_id TEXT NOT NULL,
                 cell_id TEXT,
                 step_id TEXT,
                 task_id TEXT,
                 kind TEXT NOT NULL,
                 label TEXT NOT NULL,
                 uri TEXT,
                 run_id TEXT,
                 flow_json TEXT,
                 agent TEXT NOT NULL,
                 superseded_by TEXT,
                 created_at INTEGER NOT NULL
             );",
        )
        .await?;
        conn.execute(&select_sql, ()).await?;
        conn.execute_batch(
            "DROP TABLE wiki_artifacts;
             ALTER TABLE wiki_artifacts_new RENAME TO wiki_artifacts;
             CREATE INDEX IF NOT EXISTS idx_wiki_artifacts_entry ON wiki_artifacts(entry_id, created_at);",
        )
        .await?;
        Ok(())
    }
    .await;

    match rebuild {
        Ok(()) => {
            conn.execute("COMMIT", ()).await?;
            Ok(())
        }
        Err(err) => {
            let _ = conn.execute("ROLLBACK", ()).await;
            Err(err)
        }
    }
}

const FIELDS: &str = "id, entry_id, entry_mtime, quote, instruction, status, claimant, result, completed_at, step_id, cell_id, run_id";

const ARTIFACT_FIELDS: &str = "id, entry_id, cell_id, step_id, task_id, kind, label, uri, run_id, flow_json, agent, superseded_by, created_at";

#[derive(Clone)]
pub struct TaskBoard(pub(crate) Arc<Mutex<Connection>>);

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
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
    /// Step title inside the plan cell named by `cell_id`.
    pub step_id: Option<String>,
    /// The plan cell a plan-filed task belongs to.
    pub cell_id: Option<String>,
    pub run_id: Option<String>,
}

#[derive(Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct NewTask {
    pub entry_id: Uuid,
    pub entry_mtime: i64,
    pub quote: String,
    pub instruction: String,
    /// Step title; requires `cell_id` and must exist in that plan cell.
    #[serde(default)]
    pub step_id: Option<String>,
    #[serde(default)]
    pub cell_id: Option<Uuid>,
}

/// What an agent produced for an entry or one of its plan steps. The item
/// itself stays where it is; this records where to find it and who made it.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct Artifact {
    pub id: String,
    pub entry_id: String,
    pub cell_id: Option<String>,
    pub step_id: Option<String>,
    pub task_id: Option<String>,
    pub kind: String,
    pub label: String,
    pub uri: Option<String>,
    pub run_id: Option<String>,
    pub flow_json: Option<String>,
    pub agent: String,
    pub superseded_by: Option<String>,
    pub created_at: i64,
}

#[derive(Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct NewArtifact {
    pub entry_id: Uuid,
    pub cell_id: Option<Uuid>,
    pub step_id: Option<String>,
    pub task_id: Option<Uuid>,
    pub kind: String,
    pub label: String,
    pub uri: Option<String>,
    pub run_id: Option<String>,
    pub flow_json: Option<serde_json::Value>,
}

/// Where a completed task lives.
#[derive(Debug)]
pub struct CompletedTask {
    pub entry_id: Uuid,
    pub cell_id: Option<Uuid>,
    pub step_id: Option<String>,
}

fn read_artifact(row: &turso::Row) -> Result<Artifact> {
    Ok(Artifact {
        id: row.get(0)?,
        entry_id: row.get(1)?,
        cell_id: row.get(2)?,
        step_id: row.get(3)?,
        task_id: row.get(4)?,
        kind: row.get(5)?,
        label: row.get(6)?,
        uri: row.get(7)?,
        run_id: row.get(8)?,
        flow_json: row.get(9)?,
        agent: row.get(10)?,
        superseded_by: row.get(11)?,
        created_at: row.get(12)?,
    })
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
        step_id: row.get(9)?,
        cell_id: row.get(10)?,
        run_id: row.get(11)?,
    })
}

impl TaskBoard {
    /// The selected quote is rendered text. Check its source revision atomically
    /// because Markdown formatting can change how the quote appears in source.
    ///
    /// A task filed from a plan step names the plan cell and the step title;
    /// both must still exist, and the cell must belong to this entry.
    pub async fn create(&self, task: NewTask) -> Result<Option<String>> {
        let id = Uuid::new_v4().to_string();
        let conn = lock_tracked(&self.0).await;
        if let (Some(cell_id), Some(step)) = (&task.cell_id, &task.step_id) {
            let mut rows = conn
                .query(
                    "SELECT content FROM wiki_cells WHERE id=?1 AND entry_id=?2 AND kind='plan'",
                    (cell_id.to_string(), task.entry_id.to_string()),
                )
                .await?;
            let found = match rows.next().await? {
                Some(row) => PlanCell::decode(&row.get::<String>(0)?)?
                    .steps
                    .iter()
                    .any(|known| &known.title == step),
                None => false,
            };
            // Step the statement to completion before reusing the connection.
            while rows.next().await?.is_some() {}
            if !found {
                return Ok(None);
            }
        }
        let inserted = conn
            .execute(
                "INSERT INTO wiki_tasks
                   (id, entry_id, entry_mtime, quote, instruction, created_at, step_id, cell_id)
                 SELECT ?1, id, mtime, ?4, ?5, unixepoch(), ?6, ?7 FROM entries
                 WHERE id=?2 AND mtime=?3 AND deleted_at IS NULL",
                (
                    id.as_str(),
                    task.entry_id.to_string(),
                    task.entry_mtime,
                    task.quote,
                    task.instruction,
                    task.step_id,
                    task.cell_id.map(|id| id.to_string()),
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
        let conn = lock_tracked(&self.0).await;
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
        let conn = lock_tracked(&self.0).await;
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
        let conn = lock_tracked(&self.0).await;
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

    /// Returns the completed task's entry, cell and step when this agent
    /// still holds the claim, so the caller can attach artifacts to the right
    /// place.
    pub async fn complete(
        &self,
        agent: &str,
        id: Uuid,
        token: Uuid,
        result: &str,
        run_id: Option<&str>,
    ) -> Result<Option<CompletedTask>> {
        let token = token.to_string();
        let conn = lock_tracked(&self.0).await;
        let mut rows = conn
            .query(
                "UPDATE wiki_tasks SET status='completed', result=?4, completed_at=unixepoch(), run_id=?5
                 WHERE id=?1 AND claimant=?2 AND claim_token=?3 AND status='claimed' AND lease_until>unixepoch()
                 RETURNING entry_id, cell_id, step_id",
                (id.to_string(), agent, token, result, run_id),
            )
            .await?;
        let corrupt = |what: &str| crate::storage::error::Error::CorruptRow(what.into());
        let owned = match rows.next().await? {
            Some(row) => Some(CompletedTask {
                entry_id: row
                    .get::<String>(0)?
                    .parse()
                    .map_err(|_| corrupt("bad entry id"))?,
                cell_id: row
                    .get::<Option<String>>(1)?
                    .map(|id| id.parse().map_err(|_| corrupt("bad cell id")))
                    .transpose()?,
                step_id: row.get(2)?,
            }),
            None => None,
        };
        // Step the statement to completion so the update commits.
        let _ = rows.next().await?;
        Ok(owned)
    }

    /// Steps of a plan cell. An unknown cell yields no steps.
    pub async fn plan_steps(&self, cell_id: Uuid) -> Result<Vec<PlanStep>> {
        let conn = lock_tracked(&self.0).await;
        let mut rows = conn
            .query(
                "SELECT content FROM wiki_cells WHERE id=?1 AND kind='plan'",
                (cell_id.to_string(),),
            )
            .await?;
        let steps = match rows.next().await? {
            Some(row) => PlanCell::decode(&row.get::<String>(0)?)?.steps,
            None => Vec::new(),
        };
        while rows.next().await?.is_some() {}
        Ok(steps)
    }

    /// Register what an agent produced. A new artifact with the same cell,
    /// step and label supersedes the earlier one, which keeps the history of
    /// re-runs.
    pub async fn add_artifact(&self, agent: &str, artifact: NewArtifact) -> Result<String> {
        let id = Uuid::new_v4().to_string();
        let flow_json = match artifact.flow_json {
            Some(flow) => {
                Some(serde_json::to_string(&flow).map_err(crate::storage::error::Error::from)?)
            }
            None => None,
        };
        let cell_id = artifact.cell_id.map(|id| id.to_string());
        let conn = lock_tracked(&self.0).await;
        conn.execute(
            "UPDATE wiki_artifacts SET superseded_by=?1
             WHERE entry_id=?2 AND cell_id IS ?3 AND step_id IS ?4 AND label=?5 AND superseded_by IS NULL",
            (
                id.clone(),
                artifact.entry_id.to_string(),
                cell_id.clone(),
                artifact.step_id.clone(),
                artifact.label.clone(),
            ),
        )
        .await?;
        conn.execute(
            "INSERT INTO wiki_artifacts
               (id, entry_id, cell_id, step_id, task_id, kind, label, uri, run_id, flow_json, agent, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, unixepoch())",
            (
                id.clone(),
                artifact.entry_id.to_string(),
                cell_id,
                artifact.step_id,
                artifact.task_id.map(|task| task.to_string()),
                artifact.kind,
                artifact.label,
                artifact.uri,
                artifact.run_id,
                flow_json,
                agent.to_string(),
            ),
        )
        .await?;
        Ok(id)
    }

    /// Artifacts of one entry, or of one plan cell's steps.
    pub async fn list_artifacts(
        &self,
        entry_id: Option<Uuid>,
        cell_id: Option<Uuid>,
    ) -> Result<Vec<Artifact>> {
        let conn = lock_tracked(&self.0).await;
        let mut rows = conn
            .query(
                &format!(
                    "SELECT {ARTIFACT_FIELDS} FROM wiki_artifacts
                     WHERE entry_id=?1 OR (?2 IS NOT NULL AND cell_id=?2)
                     ORDER BY rowid DESC LIMIT 500"
                ),
                (
                    entry_id.map(|id| id.to_string()),
                    cell_id.map(|id| id.to_string()),
                ),
            )
            .await?;
        let mut artifacts = Vec::new();
        while let Some(row) = rows.next().await? {
            artifacts.push(read_artifact(&row)?);
        }
        Ok(artifacts)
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
            step_id: None,
            cell_id: None,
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
            board
                .complete(loser, id, token, "wrong owner", None)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            board
                .complete(winner, id, token, "verified", Some("run-1"))
                .await
                .unwrap()
                .map(|task| (task.entry_id, task.cell_id.is_none())),
            Some((entry_id, true))
        );
        let tasks = board.list(Some(entry_id), 0, true).await.unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].result.as_deref(), Some("verified"));
    }

    #[tokio::test]
    async fn a_plan_step_gates_its_tasks_and_keeps_superseded_artifacts() {
        use crate::cells::{CellInput, CellKind, PlanBody, PlanCell, PlanStep};
        use crate::storage::types::WikiEntryStorage;
        let storage = TursoWikiStorage::open_in_memory().await.unwrap();
        let board = storage.task_board().await.unwrap();
        let entry_id = Uuid::new_v4();
        storage
            .create_entry(KnowledgeEntryData {
                id: entry_id.to_string(),
                title: "Planned note".into(),
                content: "Body".into(),
                alias: vec![],
                tags: vec![],
                ctime: 1,
                mtime: 1,
            })
            .await
            .unwrap();
        let step_title = "Survey [[Planned note]]";
        storage
            .set_cells(
                storage.get_entry(entry_id).await.unwrap(),
                &[CellInput {
                    id: None,
                    kind: PlanCell::NAME.into(),
                    content: PlanCell::encode(&PlanBody {
                        steps: vec![PlanStep {
                            title: step_title.into(),
                            targets: vec![],
                        }],
                        notes: String::new(),
                    })
                    .unwrap(),
                    stored: false,
                    layout: Default::default(),
                }],
            )
            .await
            .unwrap();
        let cell_id = storage.list_cells(entry_id).await.unwrap()[0]
            .id
            .parse()
            .unwrap();
        assert_eq!(
            board.plan_steps(cell_id).await.unwrap()[0].targets,
            ["Planned note"],
            "the worker is told which entry the step points at"
        );

        let request = |step: &str| NewTask {
            entry_id,
            entry_mtime: 1,
            quote: "Body".into(),
            instruction: "Do the step".into(),
            step_id: Some(step.into()),
            cell_id: Some(cell_id),
        };
        assert!(
            board
                .create(request("missing step"))
                .await
                .unwrap()
                .is_none()
        );
        let task_id = board.create(request(step_title)).await.unwrap().unwrap();
        assert!(
            board
                .create(NewTask {
                    entry_id: Uuid::new_v4(),
                    ..request(step_title)
                })
                .await
                .unwrap()
                .is_none(),
            "a plan cell cannot file tasks on another entry"
        );

        let (claimed, token) = board.claim("agent-a").await.unwrap().unwrap();
        assert_eq!(claimed.id, task_id);
        assert_eq!(
            claimed.cell_id.as_deref(),
            Some(cell_id.to_string()).as_deref()
        );
        let completed = board
            .complete(
                "agent-a",
                task_id.parse().unwrap(),
                token.parse().unwrap(),
                "done",
                Some("run-1"),
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(completed.cell_id, Some(cell_id));
        assert_eq!(completed.step_id.as_deref(), Some(step_title));

        let artifact = |run: &str| NewArtifact {
            entry_id,
            cell_id: Some(cell_id),
            step_id: Some(step_title.into()),
            task_id: None,
            kind: "flow_run".into(),
            label: "survey".into(),
            uri: None,
            run_id: Some(run.into()),
            flow_json: Some(serde_json::json!({ "processes": [] })),
        };
        board
            .add_artifact("agent-a", artifact("run-1"))
            .await
            .unwrap();
        board
            .add_artifact(
                "agent-a",
                NewArtifact {
                    flow_json: None,
                    ..artifact("run-2")
                },
            )
            .await
            .unwrap();
        let artifacts = board.list_artifacts(Some(entry_id), None).await.unwrap();
        assert_eq!(artifacts.len(), 2);
        assert_eq!(artifacts[0].run_id.as_deref(), Some("run-2"));
        assert_eq!(
            artifacts[1].superseded_by.as_deref(),
            Some(artifacts[0].id.as_str())
        );
        assert!(
            artifacts[1].flow_json.is_some(),
            "the earlier flow stays reproducible"
        );
        assert_eq!(
            board
                .list_artifacts(None, Some(cell_id))
                .await
                .unwrap()
                .len(),
            2
        );
    }

    #[tokio::test]
    async fn migrates_legacy_wiki_artifacts_without_cell_id_and_with_not_null_step_id() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("legacy-wiki.db");
        let db_str = db_path.to_str().unwrap();

        let entry_id = Uuid::new_v4();
        let legacy_artifact_id = Uuid::new_v4();
        let legacy_plan_id = Uuid::new_v4();

        // Seed a database matching commit 8fa1d6ca3: wiki_artifacts lacks
        // `cell_id`, has `plan_id`, and constrains `step_id` as NOT NULL;
        // wiki_tasks also lacks `cell_id`.
        {
            let db = turso::Builder::new_local(db_str).build().await.unwrap();
            let conn = db.connect().unwrap();
            conn.execute_batch(
                "CREATE TABLE wiki_tasks (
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
                     completed_at INTEGER,
                     step_id TEXT,
                     kind TEXT NOT NULL DEFAULT 'note',
                     run_id TEXT,
                     plan_id TEXT
                 );
                 CREATE TABLE wiki_artifacts (
                     id TEXT PRIMARY KEY,
                     entry_id TEXT NOT NULL,
                     step_id TEXT NOT NULL,
                     task_id TEXT,
                     kind TEXT NOT NULL,
                     label TEXT NOT NULL,
                     uri TEXT,
                     run_id TEXT,
                     flow_json TEXT,
                     agent TEXT NOT NULL,
                     superseded_by TEXT,
                     created_at INTEGER NOT NULL,
                     plan_id TEXT
                 );",
            )
            .await
            .unwrap();
            conn.execute(
                "INSERT INTO wiki_artifacts
                   (id, entry_id, step_id, kind, label, uri, agent, created_at, plan_id)
                 VALUES (?1, ?2, ?3, 'file', 'legacy-table', 'file:///legacy.tsv', 'worker', 123, ?4)",
                (
                    legacy_artifact_id.to_string(),
                    entry_id.to_string(),
                    "Legacy step",
                    legacy_plan_id.to_string(),
                ),
            )
            .await
            .unwrap();
        }

        // Opening TursoWikiStorage must migrate both tables automatically.
        let storage = TursoWikiStorage::open(db_str).await.unwrap();
        let board = storage.task_board().await.unwrap();

        // Creating an entry and filing a task on the migrated `wiki_tasks` table works.
        storage
            .create_entry(KnowledgeEntryData {
                id: entry_id.to_string(),
                title: "Migrated note".into(),
                content: "Body".into(),
                alias: vec![],
                tags: vec![],
                ctime: 1,
                mtime: 1,
            })
            .await
            .unwrap();
        let task_id = board
            .create(NewTask {
                entry_id,
                entry_mtime: 1,
                quote: "Body".into(),
                instruction: "Check migrated wiki_tasks".into(),
                step_id: None,
                cell_id: None,
            })
            .await
            .unwrap();
        assert!(task_id.is_some());

        // Entry-level artifact (cell_id = None, step_id = None) works after migration.
        let new_id = board
            .add_artifact(
                "acp-mcp",
                NewArtifact {
                    entry_id,
                    cell_id: None,
                    step_id: None,
                    task_id: None,
                    kind: "file".into(),
                    label: "manuscript.docx".into(),
                    uri: Some("/workspace/manuscript.docx".into()),
                    run_id: None,
                    flow_json: None,
                },
            )
            .await
            .unwrap();

        // Superseding an entry-level artifact with the same label works.
        let newer_id = board
            .add_artifact(
                "user",
                NewArtifact {
                    entry_id,
                    cell_id: None,
                    step_id: None,
                    task_id: None,
                    kind: "file".into(),
                    label: "manuscript.docx".into(),
                    uri: Some("/workspace/manuscript_v2.docx".into()),
                    run_id: None,
                    flow_json: None,
                },
            )
            .await
            .unwrap();

        // Cell-scoped artifact also works.
        let cell_id = Uuid::new_v4();
        let cell_art_id = board
            .add_artifact(
                "acp-mcp",
                NewArtifact {
                    entry_id,
                    cell_id: Some(cell_id),
                    step_id: Some("Step 1".into()),
                    task_id: None,
                    kind: "file".into(),
                    label: "supp-table.csv".into(),
                    uri: Some("/workspace/supp.csv".into()),
                    run_id: None,
                    flow_json: None,
                },
            )
            .await
            .unwrap();

        let all = board.list_artifacts(Some(entry_id), None).await.unwrap();
        assert_eq!(all.len(), 4);

        let legacy = all
            .iter()
            .find(|a| a.id == legacy_artifact_id.to_string())
            .expect("legacy row preserved");
        assert_eq!(legacy.cell_id, None);
        assert_eq!(legacy.step_id.as_deref(), Some("Legacy step"));
        assert_eq!(legacy.uri.as_deref(), Some("file:///legacy.tsv"));

        let first = all.iter().find(|a| a.id == new_id).unwrap();
        assert_eq!(first.superseded_by.as_deref(), Some(newer_id.as_str()));
        assert_eq!(first.step_id, None);
        assert_eq!(first.cell_id, None);

        let by_cell = board.list_artifacts(None, Some(cell_id)).await.unwrap();
        assert_eq!(by_cell.len(), 1);
        assert_eq!(by_cell[0].id, cell_art_id);

        // Re-opening is idempotent and keeps all rows intact.
        drop(board);
        drop(storage);
        let reopened = TursoWikiStorage::open(db_str).await.unwrap();
        let reopened_board = reopened.task_board().await.unwrap();
        assert_eq!(
            reopened_board
                .list_artifacts(Some(entry_id), None)
                .await
                .unwrap()
                .len(),
            4
        );
    }

    #[tokio::test]
    async fn migrates_partially_patched_wiki_artifacts_preserving_cell_id() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("partial-wiki.db");
        let db_str = db_path.to_str().unwrap();

        let entry_id = Uuid::new_v4();
        let cell_id = Uuid::new_v4();
        let existing_id = Uuid::new_v4();

        // Simulate a database where `cell_id` was added manually, but `step_id`
        // still carries the legacy NOT NULL constraint.
        {
            let db = turso::Builder::new_local(db_str).build().await.unwrap();
            let conn = db.connect().unwrap();
            conn.execute_batch(
                "CREATE TABLE wiki_artifacts (
                     id TEXT PRIMARY KEY,
                     entry_id TEXT NOT NULL,
                     step_id TEXT NOT NULL,
                     task_id TEXT,
                     kind TEXT NOT NULL,
                     label TEXT NOT NULL,
                     uri TEXT,
                     run_id TEXT,
                     flow_json TEXT,
                     agent TEXT NOT NULL,
                     superseded_by TEXT,
                     created_at INTEGER NOT NULL,
                     cell_id TEXT
                 );",
            )
            .await
            .unwrap();
            conn.execute(
                "INSERT INTO wiki_artifacts
                   (id, entry_id, step_id, kind, label, agent, created_at, cell_id)
                 VALUES (?1, ?2, 'Step A', 'note', 'pinned', 'user', 456, ?3)",
                (
                    existing_id.to_string(),
                    entry_id.to_string(),
                    cell_id.to_string(),
                ),
            )
            .await
            .unwrap();
        }

        let storage = TursoWikiStorage::open(db_str).await.unwrap();
        let board = storage.task_board().await.unwrap();

        // Nullable step_id insert now succeeds.
        board
            .add_artifact(
                "user",
                NewArtifact {
                    entry_id,
                    cell_id: None,
                    step_id: None,
                    task_id: None,
                    kind: "file".into(),
                    label: "pipeline".into(),
                    uri: Some("/pipeline/main.nf".into()),
                    run_id: None,
                    flow_json: None,
                },
            )
            .await
            .unwrap();

        // Pre-existing cell_id value is preserved.
        let by_cell = board.list_artifacts(None, Some(cell_id)).await.unwrap();
        assert_eq!(by_cell.len(), 1);
        assert_eq!(by_cell[0].id, existing_id.to_string());
    }
}
