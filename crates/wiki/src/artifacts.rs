use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;
use turso::Connection;
use uuid::Uuid;

use crate::storage::error::Result;
use crate::storage::turso_wiki_storage::lock_tracked;

/// The retired task board's table is dropped so an existing library does not
/// keep carrying experimental rows and its polling indexes.
pub(crate) const SCHEMA: &str = "
DROP TABLE IF EXISTS wiki_tasks;
CREATE TABLE IF NOT EXISTS wiki_artifacts (
    id TEXT PRIMARY KEY,
    entry_id TEXT NOT NULL,
    cell_id TEXT,
    step_id TEXT,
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

/// Upgrade pre-cell `wiki_artifacts` tables (which lacked `cell_id`, had a
/// `plan_id` column, and constrained `step_id` as `NOT NULL`).
pub(crate) async fn migrate_schema(conn: &Connection) -> Result<()> {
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
           (id, entry_id, cell_id, step_id, kind, label, uri, run_id, flow_json, agent, superseded_by, created_at)
         SELECT id, entry_id, {}, {}, kind, label, {}, {}, {}, agent, {}, created_at
         FROM wiki_artifacts",
        opt_col("cell_id"),
        opt_col("step_id"),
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

const ARTIFACT_FIELDS: &str = "id, entry_id, cell_id, step_id, kind, label, uri, run_id, flow_json, agent, superseded_by, created_at";

#[derive(Clone)]
pub struct ArtifactStore(pub(crate) Arc<Mutex<Connection>>);

/// What an agent produced for an entry or one of its plan steps. The item
/// itself stays where it is; this records where to find it and who made it.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct Artifact {
    pub id: String,
    pub entry_id: String,
    pub cell_id: Option<String>,
    pub step_id: Option<String>,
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
    pub kind: String,
    pub label: String,
    pub uri: Option<String>,
    pub run_id: Option<String>,
    pub flow_json: Option<serde_json::Value>,
}

fn read_artifact(row: &turso::Row) -> Result<Artifact> {
    Ok(Artifact {
        id: row.get(0)?,
        entry_id: row.get(1)?,
        cell_id: row.get(2)?,
        step_id: row.get(3)?,
        kind: row.get(4)?,
        label: row.get(5)?,
        uri: row.get(6)?,
        run_id: row.get(7)?,
        flow_json: row.get(8)?,
        agent: row.get(9)?,
        superseded_by: row.get(10)?,
        created_at: row.get(11)?,
    })
}

impl ArtifactStore {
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
               (id, entry_id, cell_id, step_id, kind, label, uri, run_id, flow_json, agent, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, unixepoch())",
            (
                id.clone(),
                artifact.entry_id.to_string(),
                cell_id,
                artifact.step_id,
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
    use crate::cells::{CellInput, CellKind, PlanBody, PlanCell, PlanStep};
    use crate::storage::{
        turso_wiki_storage::TursoWikiStorage,
        types::{KnowledgeEntryData, WikiEntryStorage},
    };

    async fn planned_entry(storage: &TursoWikiStorage, entry_id: Uuid, title: &str) -> Uuid {
        storage
            .create_entry(KnowledgeEntryData {
                id: entry_id.to_string(),
                title: title.into(),
                content: "Body".into(),
                alias: vec![],
                tags: vec![],
                ctime: 1,
                mtime: 1,
            })
            .await
            .unwrap();
        storage
            .set_cells(
                storage.get_entry(entry_id).await.unwrap(),
                &[CellInput {
                    id: None,
                    kind: PlanCell::NAME.into(),
                    content: PlanCell::encode(&PlanBody {
                        steps: vec![PlanStep {
                            title: format!("Survey [[{title}]]"),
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
        storage.list_cells(entry_id).await.unwrap()[0]
            .id
            .parse()
            .unwrap()
    }

    #[tokio::test]
    async fn plan_step_artifacts_track_supersession_and_list_by_entry_or_cell() {
        let storage = TursoWikiStorage::open_in_memory().await.unwrap();
        let store = storage.artifact_store().await.unwrap();
        let entry_id = Uuid::new_v4();
        let step_title = "Survey [[Planned note]]";
        let cell_id = planned_entry(&storage, entry_id, "Planned note").await;

        let artifact = |run: &str| NewArtifact {
            entry_id,
            cell_id: Some(cell_id),
            step_id: Some(step_title.into()),
            kind: "flow_run".into(),
            label: "survey".into(),
            uri: None,
            run_id: Some(run.into()),
            flow_json: Some(serde_json::json!({ "processes": [] })),
        };
        store
            .add_artifact("agent-a", artifact("run-1"))
            .await
            .unwrap();
        store
            .add_artifact(
                "agent-a",
                NewArtifact {
                    flow_json: None,
                    ..artifact("run-2")
                },
            )
            .await
            .unwrap();
        let artifacts = store.list_artifacts(Some(entry_id), None).await.unwrap();
        assert_eq!(artifacts.len(), 2);
        assert_eq!(artifacts[0].run_id.as_deref(), Some("run-2"));
        assert_eq!(artifacts[0].agent, "agent-a");
        assert_eq!(
            artifacts[0].cell_id.as_deref(),
            Some(cell_id.to_string()).as_deref()
        );
        assert_eq!(artifacts[0].step_id.as_deref(), Some(step_title));
        assert_eq!(
            artifacts[1].superseded_by.as_deref(),
            Some(artifacts[0].id.as_str())
        );
        assert!(
            artifacts[1].flow_json.is_some(),
            "the earlier flow stays reproducible"
        );
        assert_eq!(
            store
                .list_artifacts(None, Some(cell_id))
                .await
                .unwrap()
                .len(),
            2
        );
    }

    #[tokio::test]
    async fn reopening_wiki_retires_tasks_and_migrates_legacy_artifacts() -> Result<()> {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("wiki.db");
        let path = path.to_str().unwrap();
        let storage = TursoWikiStorage::open(path).await?;
        {
            let conn = storage.locked().await;
            conn.execute_batch(
                "CREATE TABLE wiki_tasks (id TEXT PRIMARY KEY, status TEXT NOT NULL DEFAULT 'pending');
                 INSERT INTO wiki_tasks (id) VALUES ('legacy-1');
                 CREATE INDEX idx_wiki_tasks_queue ON wiki_tasks(status);
                 DROP TABLE wiki_artifacts;
                 CREATE TABLE wiki_artifacts (
                    id TEXT PRIMARY KEY, entry_id TEXT NOT NULL, step_id TEXT NOT NULL,
                    kind TEXT NOT NULL, label TEXT NOT NULL, agent TEXT NOT NULL, created_at INTEGER NOT NULL);
                 INSERT INTO wiki_artifacts
                    (id, entry_id, kind, label, step_id, agent, created_at)
                 VALUES ('old-1', 'entry', 'note', 'Kept', 'Legacy step', 'agent-a', 1);",
            )
            .await
            .unwrap();
        }
        drop(storage);
        let storage = TursoWikiStorage::open(path).await?;
        let store = storage.artifact_store().await?;

        let conn = storage.locked().await;
        let mut rows = conn
            .query(
                "SELECT COUNT(*) FROM sqlite_schema WHERE name LIKE 'wiki_tasks%' OR name LIKE 'idx_wiki_tasks%'",
                (),
            )
            .await
            .unwrap();
        assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0)?, 0);
        drop(rows);
        drop(conn);

        // Entry-level artifacts can be added alongside old step artifacts.
        let entry_id = Uuid::new_v4();
        let id = store
            .add_artifact(
                "agent-b",
                NewArtifact {
                    entry_id,
                    cell_id: None,
                    step_id: None,
                    kind: "note".into(),
                    label: "New".into(),
                    uri: None,
                    run_id: None,
                    flow_json: None,
                },
            )
            .await
            .unwrap();
        let artifacts = store.list_artifacts(Some(entry_id), None).await.unwrap();
        let artifact = artifacts.iter().find(|artifact| artifact.id == id).unwrap();
        assert_eq!(artifact.label, "New");
        assert_eq!(artifact.agent, "agent-b");

        let mut rows = storage
            .locked()
            .await
            .query(
                "SELECT id, step_id FROM wiki_artifacts WHERE id='old-1'",
                (),
            )
            .await
            .unwrap();
        let row = rows.next().await.unwrap().unwrap();
        assert_eq!(row.get::<String>(0)?, "old-1");
        assert_eq!(
            row.get::<Option<String>>(1)?.as_deref(),
            Some("Legacy step")
        );
        Ok(())
    }
}
