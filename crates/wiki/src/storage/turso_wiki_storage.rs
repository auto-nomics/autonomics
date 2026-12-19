//! Turso 后端:工作区既定的嵌入式打开方式 + 手写行解析。
//!
//! 与 bib-base 同款形态:`Builder::new_local` 打开,
//! 非内存库启用 `experimental_multiprocess_wal`(daemon 与 TUI 并发持库)
//! 并设 5 s busy timeout;连接收进 `tokio::sync::Mutex` 串行化访问;多
//! 语句写路径用显式 BEGIN/COMMIT 包裹,失败 ROLLBACK。行解析手写 ——
//! turso 不提供 `FromRow` 派生(与 kms 相同的取舍)。
//!
//! 写路径单事务维护四套衍生数据,与词条行保持原子:
//! - 全文倒排:`search_postings`/`search_docs`(turso 无 FTS,同
//!   bib-base 自建);
//! - 别名/标签索引:`aliases`/`tags`(别名可作 wiki 链接目标与提及
//!   来源,标签供检索过滤);
//! - 出边:`entry_links`,由 content 中的 wiki 链接(`[[...]]`)经标题/
//!   别名解析生成(见 [`crate::markdown`]);悬空目标不入库,自指边跳过;
//! - 版本快照:`entry_versions`,每次写全量快照。
//!
//! 软删除:回收站词条(`deleted_at` 非空)从读取/检索/邻接中隐去,但
//! 继续占用标题;索引行原样保留,`restore_entry` 即恢复。`purge_entry`
//! 才真正删除(含全部衍生行)并释放标题。

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use async_trait::async_trait;
use tokio::sync::Mutex;
use turso::{Connection, Value};

use super::blob::BlobStore;
use super::error::{Error, Result};
use super::types::{
    AttachmentMeta, EntryVersionSummary, KnowledgeEntryData, ListEntrySummary, ListFilter,
    RecycleItem, SearchFilter, SearchHit, WikiAttachmentStorage, WikiEntryStorage,
    WikiIndexStorage, WikiSearchStorage,
};
use crate::markdown::{LinkKind, Parser};
use crate::search::{bm25_term, idf, rerank_with_title_overlap, tokenize};
use sha2::{Digest, Sha256};

/// `IN (...)` 查询单块的参数上限(SQLite 系绑定变量上限 999;80 与
/// bib-base 的分块粒度一致)。
const IN_CHUNK: usize = 80;

const SCHEMA_SQL: &str = "\
CREATE TABLE IF NOT EXISTS wiki_schema_migrations (
    name TEXT PRIMARY KEY NOT NULL
);

CREATE TABLE IF NOT EXISTS entries (
    id         TEXT PRIMARY KEY NOT NULL,
    title      TEXT NOT NULL,
    alias      TEXT NOT NULL DEFAULT '[]',
    content    TEXT NOT NULL,
    ctime      INTEGER NOT NULL,
    mtime      INTEGER NOT NULL,
    deleted_at INTEGER,
    UNIQUE(title)
);

CREATE TABLE IF NOT EXISTS entry_links (
    from_id TEXT NOT NULL,
    to_id   TEXT NOT NULL,
    PRIMARY KEY (from_id, to_id)
);

CREATE INDEX IF NOT EXISTS idx_entry_links_to ON entry_links(to_id);

CREATE TABLE IF NOT EXISTS entry_citations (
    entry_id TEXT NOT NULL,
    citekey  TEXT NOT NULL,
    PRIMARY KEY (entry_id, citekey)
);

CREATE INDEX IF NOT EXISTS idx_entry_citations_citekey ON entry_citations(citekey);

-- 词条正文由 cell 组成;cell 是正文的事实来源,entries.content 只是投影。
CREATE TABLE IF NOT EXISTS wiki_cell_records (
    id      TEXT PRIMARY KEY NOT NULL,
    title   TEXT NOT NULL DEFAULT '',
    kind    TEXT NOT NULL,
    content TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS wiki_entry_cells (
    id        TEXT NOT NULL,
    entry_id  TEXT NOT NULL,
    position  INTEGER NOT NULL,
    stored    INTEGER NOT NULL DEFAULT 0,
    x         REAL,
    y         REAL,
    width     REAL,
    height    REAL,
    color     TEXT NOT NULL DEFAULT '',
    z_index   INTEGER NOT NULL DEFAULT 0,
    collapsed INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (entry_id, id)
);
CREATE INDEX IF NOT EXISTS idx_wiki_entry_cells_id ON wiki_entry_cells(id);

-- 画布边:连接同一词条内的两个可见 cell,可附带关系批注(label)。
CREATE TABLE IF NOT EXISTS wiki_edges (
    id           TEXT PRIMARY KEY NOT NULL,
    entry_id     TEXT NOT NULL,
    from_cell_id TEXT NOT NULL,
    from_side    TEXT NOT NULL DEFAULT 'auto',
    from_end     TEXT NOT NULL DEFAULT 'none',
    to_cell_id   TEXT NOT NULL,
    to_side      TEXT NOT NULL DEFAULT 'auto',
    to_end       TEXT NOT NULL DEFAULT 'arrow',
    label        TEXT NOT NULL DEFAULT '',
    color        TEXT NOT NULL DEFAULT '',
    style        TEXT NOT NULL DEFAULT 'bezier'
);
CREATE INDEX IF NOT EXISTS idx_wiki_edges_entry ON wiki_edges(entry_id);

CREATE TABLE IF NOT EXISTS search_docs (
    entry_id TEXT PRIMARY KEY NOT NULL,
    length   INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS search_postings (
    term     TEXT NOT NULL,
    entry_id TEXT NOT NULL,
    tf       INTEGER NOT NULL,
    PRIMARY KEY (term, entry_id)
);

CREATE INDEX IF NOT EXISTS idx_search_postings_entry ON search_postings(entry_id);

CREATE TABLE IF NOT EXISTS attachments (
    id          TEXT PRIMARY KEY NOT NULL,
    entry_id    TEXT NOT NULL,
    filename    TEXT NOT NULL,
    mime        TEXT NOT NULL,
    size        INTEGER NOT NULL,
    sha256      TEXT NOT NULL,
    storage_key TEXT NOT NULL,
    created_at  INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_attachments_entry ON attachments(entry_id);

CREATE TABLE IF NOT EXISTS aliases (
    alias    TEXT PRIMARY KEY NOT NULL,
    entry_id TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_aliases_entry ON aliases(entry_id);

CREATE TABLE IF NOT EXISTS tags (
    tag      TEXT NOT NULL,
    entry_id TEXT NOT NULL,
    PRIMARY KEY (tag, entry_id)
);

CREATE INDEX IF NOT EXISTS idx_tags_entry ON tags(entry_id);

CREATE TABLE IF NOT EXISTS entry_versions (
    entry_id   TEXT NOT NULL,
    version    INTEGER NOT NULL,
    snapshot   TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (entry_id, version)
);
";

/// One acquisition of the wiki connection, on record until it is released.
pub(crate) struct Held<'a>(tokio::sync::MutexGuard<'a, Connection>, u64);

impl std::ops::Deref for Held<'_> {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        &self.0
    }
}

impl std::ops::DerefMut for Held<'_> {
    fn deref_mut(&mut self) -> &mut Connection {
        &mut self.0
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        let mut holder = HOLDER.lock().expect("wiki holder lock");
        // A later acquisition may already be on record; only clear our own.
        if holder.as_ref().is_some_and(|at| at.id == self.1) {
            *holder = None;
        }
    }
}

struct HeldAt {
    id: u64,
    caller: std::panic::Location<'static>,
    since: std::time::Instant,
}

static HOLDER: std::sync::Mutex<Option<HeldAt>> = std::sync::Mutex::new(None);
static HOLDERS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// The connection, with the holder on record. Every other part of the wiki
/// waits on this one connection, so a holder that never lets go stops the
/// whole wiki; the watchdog below then says where it is.
///
/// For everyone who takes the connection, the storage and the artifact store
/// alike: a holder that is not on record is one the watchdog cannot name.
#[track_caller]
pub(crate) fn lock_tracked(conn: &Arc<Mutex<Connection>>) -> impl Future<Output = Held<'_>> + '_ {
    // Read here and not in the body below: the async block is not
    // `#[track_caller]`, so there the caller would be this function itself.
    let caller = std::panic::Location::caller();
    async move {
        let waited = std::time::Instant::now();
        let guard = conn.lock().await;
        let waited = waited.elapsed();
        if waited > std::time::Duration::from_secs(2) {
            tracing::warn!(
                waited_ms = waited.as_millis() as u64,
                file = caller.file(),
                line = caller.line(),
                "wiki storage: waited for the connection"
            );
        }
        let id = HOLDERS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        *HOLDER.lock().expect("wiki holder lock") = Some(HeldAt {
            id,
            caller: *caller,
            since: std::time::Instant::now(),
        });
        Held(guard, id)
    }
}

/// Say in the log when the connection has been held for long. A normal write
/// takes milliseconds; a holder still there after half a minute is stuck,
/// and the wiki with it.
async fn watch_holder() {
    let mut reported_secs = 0u64;
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        let held = HOLDER
            .lock()
            .expect("wiki holder lock")
            .as_ref()
            .map(|at| (at.caller, at.since.elapsed()));
        let Some((caller, elapsed)) = held else {
            // The next holder starts with a clean slate.
            reported_secs = 0;
            continue;
        };
        let secs = elapsed.as_secs();
        // 10s, then every 30s: enough to see it, not enough to flood.
        if secs >= 10 && (reported_secs == 0 || secs >= reported_secs + 30) {
            reported_secs = secs;
            tracing::warn!(
                held_for_secs = secs,
                file = caller.file(),
                line = caller.line(),
                "wiki storage: connection held for long; the wiki is not answering while this lasts"
            );
        }
    }
}

/// The engine's shared WAL index has room for 262,144 frames in one WAL
/// generation (64 blocks of 4096 in the `.tshm` file). Past that the index is
/// marked overflowed, and the engine stops answering reads that need a frame
/// beyond its cache: each is refused and retried forever, so the connection
/// never comes back and the whole wiki waits on it.
///
/// A WAL is only checkpointed between transactions, so no single transaction
/// may write that many frames (about 1 GB). For a WAL that grew large for any
/// other reason, fold it back well before it gets there: the engine
/// checkpoints on its own after about a thousand frames, so this only comes
/// into play when that is being refused.
const WAL_COMPACT_BYTES: u64 = 64 << 20;

/// Fold the WAL back into the database file and start it over. Returns
/// whether it did: a reader on another connection makes the engine refuse,
/// which is not an error.
///
/// This is the only way out of an oversized WAL, and for one the engine lets
/// it through only as the first thing a connection does, before the
/// connection has read anything of its own.
async fn checkpoint_wal(conn: &Connection) -> Result<bool> {
    let mut rows = conn.query("PRAGMA wal_checkpoint(TRUNCATE)", ()).await?;
    let restarted = match rows.next().await? {
        Some(row) => int_col(&row, 0)? == 0,
        None => false,
    };
    // Step the statement to completion before the connection is reused.
    while rows.next().await?.is_some() {}
    Ok(restarted)
}

/// Look at the WAL's size now and then for as long as the storage lives, and
/// fold it back when it is large.
async fn guard_wal(conn: std::sync::Weak<Mutex<Connection>>, wal: PathBuf) {
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(30)).await;
        let Some(conn) = conn.upgrade() else {
            return;
        };
        let size = std::fs::metadata(&wal).map(|meta| meta.len()).unwrap_or(0);
        if size < WAL_COMPACT_BYTES {
            continue;
        }
        let held = lock_tracked(&conn).await;
        let done = match checkpoint_wal(&held).await {
            Ok(done) => done,
            Err(error) => {
                tracing::warn!(
                    wal = %wal.display(),
                    %error,
                    "wiki storage: WAL checkpoint failed"
                );
                false
            }
        };
        if !done {
            tracing::warn!(
                wal = %wal.display(),
                size,
                "wiki storage: the WAL is large and its checkpoint was refused; it will be tried again"
            );
        }
    }
}

/// Turso 存储后端。
pub struct TursoWikiStorage {
    conn: Arc<Mutex<Connection>>,
    /// 附件 blob 后端;未配置时 attach/get 报错,list(纯元数据)仍可用。
    blob: Option<Arc<dyn BlobStore>>,
}

impl TursoWikiStorage {
    /// 打开(或创建)`path` 处的库并执行幂等 schema 初始化。
    ///
    /// 非 `:memory:` 路径:父目录自动创建,开多进程 WAL + 5 s busy
    /// timeout。若磁盘上的 WAL 边车处于撕裂状态(如 TUI 被 SIGKILL 在
    /// 事务中途),把 `-wal`/`-shm`/`-twal`/`-tshm` 隔离改名后重试一次;
    /// 主 `.db` 文件不动(kms 同款恢复逻辑)。
    pub async fn open(path: &str) -> Result<Self> {
        if path != ":memory:" {
            if let Some(parent) = Path::new(path).parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent).ok();
                }
            }
        }

        match Self::try_open(path).await {
            Ok(storage) => Ok(storage),
            Err(error) if path != ":memory:" && is_torn_wal_error(&error.to_string()) => {
                tracing::warn!(
                    db = path,
                    error = %error,
                    "WAL torn on open — quarantining -wal/-shm sidecars and retrying once"
                );
                quarantine_wal_sidecars(Path::new(path));
                Self::try_open(path).await
            }
            Err(error) => Err(error),
        }
    }

    /// 内存库(测试用)。
    pub async fn open_in_memory() -> Result<Self> {
        Self::open(":memory:").await
    }

    async fn try_open(path: &str) -> Result<Self> {
        let mut builder = turso::Builder::new_local(path);
        if path != ":memory:" {
            builder = builder.experimental_multiprocess_wal(true);
        }
        let db = builder.build().await?;
        // schema 初始化在一次性连接上跑:初始化里的 pragma 探测是读语
        // 句,而 turso 连接自第一条读语句起钉住 MVCC 快照(REPEATABLE
        // READ)——在长驻连接上探测会把快照钉在打开时刻,让本实例永远
        // 看不到其他实例的后续提交。临时连接跑完即弃,不影响后续读。
        {
            let init_conn = db.connect()?;
            if path != ":memory:" {
                init_conn.pragma_update("busy_timeout", 5000).await?;
                // First, before this connection reads anything of its own:
                // an oversized WAL is checkpointed only for such a connection.
                if !checkpoint_wal(&init_conn).await? {
                    tracing::warn!(
                        db = path,
                        "wiki storage: WAL checkpoint refused on open; the WAL stays as it is"
                    );
                }
            }
            init_schema_on(&init_conn).await?;
        }
        let conn = db.connect()?;
        if path != ":memory:" {
            conn.pragma_update("busy_timeout", 5000).await?;
        }
        let conn = Arc::new(Mutex::new(conn));
        tokio::spawn(watch_holder());
        if path != ":memory:" {
            tokio::spawn(guard_wal(
                Arc::downgrade(&conn),
                PathBuf::from(format!("{path}-wal")),
            ));
        }
        Ok(Self { conn, blob: None })
    }

    /// The connection, with the holder on record.
    #[track_caller]
    pub(crate) fn locked(&self) -> impl std::future::Future<Output = Held<'_>> + '_ {
        lock_tracked(&self.conn)
    }

    pub async fn artifact_store(&self) -> Result<crate::artifacts::ArtifactStore> {
        Ok(crate::artifacts::ArtifactStore(self.conn.clone()))
    }

    /// 配置附件 blob 后端(生产用 `local_blob::LocalBlobStore`,测试用
    /// `blob::MemoryBlobStore`)。未配置时 attach/get 报错,list(纯
    /// 元数据)仍可用。
    pub fn with_blob_store(mut self, blob: Arc<dyn BlobStore>) -> Self {
        self.blob = Some(blob);
        self
    }

    /// 覆盖式重写 `from` 的全部出边(目标为词条 id)。
    ///
    /// 写路径正常情况下由 content 的 wiki 链接自动维护(见
    /// [`TursoWikiStorage`]),本方法供测试与工具显式覆写。单事务:旧边
    /// 删净、新边 `INSERT OR IGNORE` 入库,重复目标自动去重。
    pub async fn replace_out_links(&self, from: &str, targets: &[String]) -> Result<()> {
        let conn = self.locked().await;
        run_in_txn(&conn, |conn| {
            Box::pin(async move {
                set_out_links(conn, from, targets).await?;
                Ok(())
            })
        })
        .await
    }
}

#[async_trait]
impl WikiEntryStorage for TursoWikiStorage {
    async fn create_entry(&self, entry: KnowledgeEntryData) -> Result<()> {
        self.create_entry_with_cells(entry, &[]).await
    }

    async fn create_entry_with_cells(
        &self,
        mut entry: KnowledgeEntryData,
        cells: &[crate::cells::CellInput],
    ) -> Result<()> {
        let cells = crate::cells::materialize(cells)?;
        if !cells.is_empty() {
            entry.content = crate::cells::project(&cells);
        }
        let entry = normalize_entry(entry)?;
        let conn = self.locked().await;
        run_in_txn(&conn, |conn| {
            Box::pin(async move {
                insert_entry(conn, &entry).await?;
                replace_cells(conn, &entry.id, &cells).await?;
                write_derived(conn, &entry).await?;
                Ok(())
            })
        })
        .await
    }

    async fn delete_entry(&self, id: uuid::Uuid) -> Result<()> {
        let id = id.to_string();
        let now = unix_now();
        let conn = self.locked().await;
        run_in_txn(&conn, |conn| {
            Box::pin(async move {
                // 软删除:只盖 deleted_at;衍生行(倒排/链接/别名/版本)
                // 原样保留,restore 即恢复。已删则不动(幂等)。
                conn.execute(
                    "UPDATE entries SET deleted_at = ?2 \
                     WHERE id = ?1 AND deleted_at IS NULL",
                    turso::params![id, now],
                )
                .await?;
                Ok(())
            })
        })
        .await
    }

    async fn restore_entry(&self, uuid: uuid::Uuid) -> Result<()> {
        let id = uuid.to_string();
        let conn = self.locked().await;
        run_in_txn(&conn, |conn| {
            Box::pin(async move {
                let mut rows = conn
                    .query(
                        "SELECT deleted_at FROM entries WHERE id = ?1",
                        turso::params![id.as_str()],
                    )
                    .await?;
                let row = rows
                    .next()
                    .await?
                    .ok_or_else(|| Error::NotFound(id.clone()))?;
                let deleted = row.get_value(0)? != Value::Null;
                drop(rows);
                if deleted {
                    conn.execute(
                        "UPDATE entries SET deleted_at = NULL WHERE id = ?1",
                        turso::params![id.as_str()],
                    )
                    .await?;
                    let cells = load_cells(conn, &id).await?;
                    if !cells.is_empty() {
                        let entry = load_entry(conn, uuid).await?;
                        if crate::cells::project(&cells) != entry.content {
                            refresh_cell_projection(conn, &id).await?;
                        }
                    }
                }
                Ok(())
            })
        })
        .await
    }

    async fn purge_entry(&self, id: uuid::Uuid) -> Result<()> {
        let id = id.to_string();
        let conn = self.locked().await;
        // 事务内清行并收集 blob key;COMMIT 成功后再尽力删 blob ——
        // ROLLBACK 时 blob 仍在,不会出现行回滚而数据丢失。
        let mut blob_keys: Vec<String> = Vec::new();
        run_in_txn(&conn, |conn| {
            let keys = &mut blob_keys;
            Box::pin(async move {
                let mut rows = conn
                    .query(
                        "SELECT storage_key FROM attachments WHERE entry_id = ?1",
                        turso::params![id.clone()],
                    )
                    .await?;
                while let Some(row) = rows.next().await? {
                    keys.push(text_col(&row, 0)?);
                }
                let mut attachments = conn
                    .query(
                        "SELECT id FROM attachments WHERE entry_id = ?1",
                        turso::params![id.clone()],
                    )
                    .await?;
                while let Some(row) = attachments.next().await? {
                    ensure_attachment_unused(conn, &id, &text_col(&row, 0)?, Some(&id)).await?;
                }
                conn.execute(
                    "DELETE FROM entry_links WHERE from_id = ?1 OR to_id = ?1",
                    turso::params![id.clone()],
                )
                .await?;
                conn.execute(
                    "DELETE FROM search_postings WHERE entry_id = ?1",
                    turso::params![id.clone()],
                )
                .await?;
                conn.execute(
                    "DELETE FROM search_docs WHERE entry_id = ?1",
                    turso::params![id.clone()],
                )
                .await?;
                conn.execute(
                    "DELETE FROM wiki_edges WHERE entry_id = ?1",
                    turso::params![id.clone()],
                )
                .await?;
                conn.execute(
                    "DELETE FROM wiki_entry_cells WHERE entry_id = ?1",
                    turso::params![id.clone()],
                )
                .await?;
                conn.execute(
                    "DELETE FROM aliases WHERE entry_id = ?1",
                    turso::params![id.clone()],
                )
                .await?;
                conn.execute(
                    "DELETE FROM tags WHERE entry_id = ?1",
                    turso::params![id.clone()],
                )
                .await?;
                conn.execute(
                    "DELETE FROM entry_versions WHERE entry_id = ?1",
                    turso::params![id.clone()],
                )
                .await?;
                conn.execute(
                    "DELETE FROM attachments WHERE entry_id = ?1",
                    turso::params![id.clone()],
                )
                .await?;
                conn.execute("DELETE FROM entries WHERE id = ?1", turso::params![id])
                    .await?;
                Ok(())
            })
        })
        .await?;
        if let Some(blob) = &self.blob {
            for key in &blob_keys {
                if let Err(error) = blob.delete(key).await {
                    // 孤儿 blob(行已删、数据残留)只记日志:无害,可
                    // 由后端侧 GC 兜底。
                    tracing::warn!(key = %key, %error, "purge: failed to delete attachment blob");
                }
            }
        }
        Ok(())
    }

    async fn list_deleted(&self) -> Result<Vec<RecycleItem>> {
        let conn = self.locked().await;
        let mut rows = conn
            .query(
                "SELECT id, title, alias, content, ctime, mtime, deleted_at FROM entries \
                 WHERE deleted_at IS NOT NULL ORDER BY deleted_at, id",
                (),
            )
            .await?;
        let mut items = Vec::new();
        while let Some(row) = rows.next().await? {
            let deleted_at = int_col(&row, 6)?;
            let mut entry = entry_from_row(&row)?;
            entry.tags = fetch_tags(&conn, &entry.id).await?;
            items.push(RecycleItem { entry, deleted_at });
        }
        Ok(items)
    }

    async fn get_entry(&self, id: uuid::Uuid) -> Result<KnowledgeEntryData> {
        let conn = self.locked().await;
        load_entry(&conn, id).await
    }

    async fn list_entries(&self, filter: &ListFilter) -> Result<Vec<ListEntrySummary>> {
        if filter.limit == 0 {
            return Ok(Vec::new());
        }
        // 规范化标签:trim、去空、去重(与写入口径一致)。
        let wanted: Vec<String> = filter
            .tags
            .iter()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();

        let conn = self.locked().await;
        let mut sql = String::from(
            "SELECT e.id, e.title, e.alias, e.ctime, e.mtime FROM entries e \
             WHERE e.deleted_at IS NULL",
        );
        let mut params: Vec<Value> = Vec::new();
        if let Some(since) = filter.mtime_since {
            params.push(Value::Integer(since));
            sql.push_str(&format!(" AND e.mtime >= ?{}", params.len()));
        }
        if let Some(until) = filter.mtime_until {
            params.push(Value::Integer(until));
            sql.push_str(&format!(" AND e.mtime <= ?{}", params.len()));
        }
        if !wanted.is_empty() {
            // AND 语义:词条须含全部标签 → 子查询按词条数标签去重计数。
            let placeholders = (1..=wanted.len())
                .map(|position| format!("?{}", params.len() + position))
                .collect::<Vec<_>>()
                .join(", ");
            params.extend(wanted.iter().map(text_value));
            params.push(Value::Integer(wanted.len() as i64));
            sql.push_str(&format!(
                " AND e.id IN (SELECT entry_id FROM tags WHERE tag IN ({placeholders}) \
                 GROUP BY entry_id HAVING COUNT(DISTINCT tag) = ?{})",
                params.len()
            ));
        }
        // mtime 降序 + id 升序:同 mtime 时输出稳定,分页不重不漏。
        params.push(Value::Integer(filter.limit as i64));
        sql.push_str(&format!(
            " ORDER BY e.mtime DESC, e.id LIMIT ?{}",
            params.len()
        ));
        if filter.offset > 0 {
            params.push(Value::Integer(filter.offset as i64));
            sql.push_str(&format!(" OFFSET ?{}", params.len()));
        }

        let mut rows = conn.query(&sql, turso::params_from_iter(params)).await?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().await? {
            let id = text_col(&row, 0)?;
            let alias: Vec<String> = serde_json::from_str(&text_col(&row, 2)?)?;
            out.push(ListEntrySummary {
                tags: fetch_tags(&conn, &id).await?,
                id,
                title: text_col(&row, 1)?,
                alias,
                ctime: int_col(&row, 3)?,
                mtime: int_col(&row, 4)?,
            });
        }
        Ok(out)
    }

    async fn find_by_title(&self, title: &str) -> Result<Option<KnowledgeEntryData>> {
        let conn = self.locked().await;
        let mut rows = conn
            .query(
                "SELECT id, title, alias, content, ctime, mtime FROM entries \
                 WHERE title = ?1 AND deleted_at IS NULL",
                turso::params![title.to_string()],
            )
            .await?;
        match rows.next().await? {
            Some(row) => {
                let mut entry = entry_from_row(&row)?;
                entry.tags = fetch_tags(&conn, &entry.id).await?;
                Ok(Some(entry))
            }
            None => Ok(None),
        }
    }

    async fn get_entry_batch(&self, ids: Vec<uuid::Uuid>) -> Result<Vec<KnowledgeEntryData>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.locked().await;
        let mut by_id: HashMap<String, KnowledgeEntryData> = HashMap::new();
        for chunk in ids.chunks(IN_CHUNK) {
            let placeholders = (1..=chunk.len())
                .map(|position| format!("?{position}"))
                .collect::<Vec<_>>()
                .join(", ");
            let sql = format!(
                "SELECT id, title, alias, content, ctime, mtime FROM entries \
                 WHERE id IN ({placeholders}) AND deleted_at IS NULL"
            );
            let mut rows = conn
                .query(&sql, turso::params_from_iter(chunk.iter().map(uuid_value)))
                .await?;
            while let Some(row) = rows.next().await? {
                let entry = entry_from_row(&row)?;
                by_id.insert(entry.id.clone(), entry);
            }
        }
        let tag_map = fetch_tags_batch(&conn, by_id.keys()).await?;
        for entry in by_id.values_mut() {
            entry.tags = tag_map.get(&entry.id).cloned().unwrap_or_default();
        }
        // 按入参顺序输出,重复 id 只取一次,未命中的跳过。
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for id in &ids {
            if seen.insert(*id) {
                if let Some(entry) = by_id.get(&id.to_string()) {
                    out.push(entry.clone());
                }
            }
        }
        Ok(out)
    }

    async fn update_entry(&self, entry: KnowledgeEntryData) -> Result<()> {
        let entry = normalize_entry(entry)?;
        let conn = self.locked().await;
        run_in_txn(&conn, |conn| {
            Box::pin(async move {
                reconcile_cells(conn, &entry, false).await?;
                update_entry_row(conn, &entry).await?;
                write_derived(conn, &entry).await?;
                Ok(())
            })
        })
        .await
    }

    async fn update_entry_batch(&self, entries: &[KnowledgeEntryData]) -> Result<()> {
        if entries.is_empty() {
            return Ok(());
        }
        // 规范化全部通过后再开事务:空标题在写任何东西之前就被拒绝。
        let entries: Vec<KnowledgeEntryData> = entries
            .iter()
            .cloned()
            .map(normalize_entry)
            .collect::<Result<_>>()?;
        let conn = self.locked().await;
        run_in_txn(&conn, |conn| {
            Box::pin(async move {
                for entry in &entries {
                    reconcile_cells(conn, entry, false).await?;
                    update_entry_row(conn, entry).await?;
                    write_derived(conn, entry).await?;
                }
                Ok(())
            })
        })
        .await
    }

    async fn rewrite_entry_links(
        &self,
        ids: Vec<uuid::Uuid>,
        old: &str,
        new: &str,
    ) -> Result<Vec<crate::types::RewrittenLinkSource>> {
        let conn = self.locked().await;
        let old = old.to_owned();
        let new = new.to_owned();
        run_in_txn(&conn, |conn| {
            Box::pin(async move {
                let parser = crate::markdown::Parser::new();
                let mut changed = Vec::new();
                for id in ids {
                    let mut entry = match load_entry(conn, id).await {
                        Ok(entry) => entry,
                        Err(Error::NotFound(_)) => continue,
                        Err(error) => return Err(error),
                    };
                    let mut cells = load_cells(conn, &entry.id).await?;
                    if cells.is_empty() {
                        let content = parser.rewrite_wiki_link_target(&entry.content, &old, &new);
                        if content == entry.content {
                            continue;
                        }
                        entry.content = content;
                    } else {
                        if !rewrite_cell_links(conn, &entry.id, &mut cells, &parser, &old, &new)
                            .await?
                        {
                            continue;
                        }
                        entry.content = crate::cells::project(&cells);
                        replace_cells(conn, &entry.id, &cells).await?;
                    }
                    entry.mtime = unix_now().max(entry.mtime.saturating_add(1));
                    update_entry_row(conn, &entry).await?;
                    write_derived(conn, &entry).await?;
                    changed.push(crate::types::RewrittenLinkSource {
                        id: entry.id,
                        title: entry.title,
                    });
                }
                Ok(changed)
            })
        })
        .await
    }

    async fn search_cells(
        &self,
        query: &str,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<crate::cells::Cell>> {
        let conn = self.locked().await;
        let mut rows = conn
            .query(
                "SELECT id, title, kind, content FROM wiki_cell_records
             WHERE instr(lower(title), lower(?1)) > 0 OR instr(lower(content), lower(?1)) > 0
                OR instr(lower(kind), lower(?1)) > 0 OR id = ?1
             ORDER BY CASE WHEN instr(lower(title), lower(?1)) > 0 THEN 0 ELSE 1 END, title, id
             LIMIT ?2 OFFSET ?3",
                turso::params![
                    query.trim(),
                    limit.clamp(1, 200) as i64,
                    i64::try_from(offset).unwrap_or(i64::MAX)
                ],
            )
            .await?;
        let mut cells = Vec::new();
        while let Some(row) = rows.next().await? {
            cells.push(read_cell_record(&row)?);
        }
        Ok(cells)
    }

    async fn get_cell(&self, id: &str) -> Result<crate::cells::Cell> {
        let conn = self.locked().await;
        load_cell_record(&conn, id).await
    }

    async fn cell_references(&self, id: &str) -> Result<Vec<crate::cells::CellReference>> {
        let conn = self.locked().await;
        load_cell_references(&conn, id).await
    }

    async fn edit_cell_body(
        &self,
        id: &str,
        edit: crate::cells::CellBodyEdit,
    ) -> Result<crate::cells::Cell> {
        let conn = self.locked().await;
        let id = id.to_owned();
        run_in_txn(&conn, |conn| {
            Box::pin(async move {
                let mut cell = load_cell_record(conn, &id).await?;
                if cell.kind != edit.kind
                    || crate::cells::CellBody::parse(&cell.kind, &cell.content)?.as_json()
                        != edit.expected_body
                {
                    return Err(Error::Stale);
                }
                let content = crate::cells::encode_json(&cell.kind, &edit.body)
                    .ok_or_else(|| Error::InvalidCellBody(cell.kind.clone()))?
                    .map_err(|error| Error::InvalidCellBody(error.to_string()))?;
                if cell.content == content {
                    return Ok(cell);
                }
                cell.content = content;
                let references = load_cell_references(conn, &id).await?;
                if cell.kind == "plan" {
                    for reference in &references {
                        let mut cells = load_cells(conn, &reference.entry_id).await?;
                        if let Some(placement) =
                            cells.iter_mut().find(|placement| placement.id == id)
                        {
                            placement.content.clone_from(&cell.content);
                            protect_cell_anchors(conn, &reference.entry_id, &cells).await?;
                        }
                    }
                }
                conn.execute(
                    "UPDATE wiki_cell_records SET content = ?2 WHERE id = ?1",
                    turso::params![id.as_str(), cell.content.as_str()],
                )
                .await?;
                for reference in references.iter().filter(|reference| !reference.recycled) {
                    refresh_cell_projection(conn, &reference.entry_id).await?;
                }
                Ok(cell)
            })
        })
        .await
    }

    async fn rename_cell(&self, id: &str, title: &str) -> Result<crate::cells::Cell> {
        let conn = self.locked().await;
        let id = id.to_owned();
        let title = title.trim().to_owned();
        run_in_txn(&conn, |conn| {
            Box::pin(async move {
                let affected = conn
                    .execute(
                        "UPDATE wiki_cell_records SET title = ?2 WHERE id = ?1 AND title <> ?2",
                        turso::params![id.as_str(), title.as_str()],
                    )
                    .await?;
                if affected > 0 {
                    conn.execute(
                        "UPDATE entries SET mtime = max(mtime + 1, ?2)
                     WHERE id IN (SELECT entry_id FROM wiki_entry_cells WHERE id = ?1)
                       AND deleted_at IS NULL",
                        turso::params![id.as_str(), unix_now()],
                    )
                    .await?;
                }
                load_cell_record(conn, &id).await
            })
        })
        .await
    }

    async fn reference_cell(&self, entry_id: uuid::Uuid, id: &str) -> Result<()> {
        let conn = self.locked().await;
        let id = id.to_owned();
        run_in_txn(&conn, |conn| {
            Box::pin(async move {
                let entry = load_entry(conn, entry_id).await?;
                let mut cell = load_cell_record(conn, &id).await?;
                let mut cells = load_cells(conn, &entry.id).await?;
                if cells.iter().any(|cell| cell.id == id) {
                    return Ok(());
                }
                if cells.is_empty() && !entry.content.trim().is_empty() {
                    let attachments = load_attachments(conn, &entry.id).await?;
                    cells = crate::cells::materialize(&crate::cells::from_body(
                        &entry.id,
                        &entry.content,
                        &attachments,
                    ))?;
                }
                cell.position = cells.last().map_or(0, |last| last.position + 1);
                cells.push(cell);
                replace_cells(conn, &entry.id, &cells).await?;
                refresh_cell_projection(conn, &entry.id).await
            })
        })
        .await
    }

    async fn list_cells(&self, id: uuid::Uuid) -> Result<Vec<crate::cells::Cell>> {
        let conn = self.locked().await;
        load_cells(&conn, &id.to_string()).await
    }

    async fn set_cells(
        &self,
        entry: KnowledgeEntryData,
        cells: &[crate::cells::CellInput],
    ) -> Result<()> {
        self.set_cells_checked(entry, cells, None).await
    }

    async fn latest_revision(&self, id: uuid::Uuid) -> Result<i64> {
        let conn = self.locked().await;
        latest_revision(&conn, &id.to_string()).await
    }

    async fn set_cells_checked(
        &self,
        entry: KnowledgeEntryData,
        cells: &[crate::cells::CellInput],
        expected_revision: Option<i64>,
    ) -> Result<()> {
        self.set_cells_and_edges_checked(entry, cells, None, expected_revision)
            .await
    }

    async fn set_cells_and_edges_checked(
        &self,
        entry: KnowledgeEntryData,
        cells: &[crate::cells::CellInput],
        edges: Option<&[crate::cells::CanvasEdgeInput]>,
        expected_revision: Option<i64>,
    ) -> Result<()> {
        let entry = normalize_entry(entry)?;
        let cells = crate::cells::materialize(cells)?;
        let edges_owned = edges.map(|e| e.to_vec());
        let conn = self.locked().await;
        run_in_txn(&conn, |conn| {
            Box::pin(async move {
                if let Some(expected) = expected_revision {
                    if latest_revision(conn, &entry.id).await? != expected {
                        return Err(Error::Stale);
                    }
                    protect_cell_anchors(conn, &entry.id, &cells).await?;
                }
                let cells = split_embedded_cells_in_txn(conn, &entry.id, cells).await?;
                let visible_ids: HashSet<&str> = cells
                    .iter()
                    .filter(|c| !c.stored)
                    .map(|c| c.id.as_str())
                    .collect();
                let entry = KnowledgeEntryData {
                    content: crate::cells::project(&cells),
                    ..entry
                };
                replace_cells(conn, &entry.id, &cells).await?;
                if let Some(edge_inputs) = edges_owned {
                    let edges = crate::cells::materialize_edges(&edge_inputs, &visible_ids)?;
                    replace_edges(conn, &entry.id, &edges).await?;
                } else {
                    prune_dangling_edges(conn, &entry.id, &visible_ids).await?;
                }
                update_entry_row(conn, &entry).await?;
                write_derived(conn, &entry).await?;
                Ok(())
            })
        })
        .await
    }

    async fn list_edges(&self, id: uuid::Uuid) -> Result<Vec<crate::cells::CanvasEdge>> {
        let conn = self.locked().await;
        load_edges(&conn, &id.to_string()).await
    }

    async fn patch_canvas(
        &self,
        id: uuid::Uuid,
        expected_mtime: Option<i64>,
        new_mtime: i64,
        patch: &crate::cells::CanvasPatch,
    ) -> Result<Vec<crate::cells::CanvasEdge>> {
        let entry_id = id.to_string();
        let patch = patch.clone();
        let conn = self.locked().await;
        run_in_txn(&conn, |conn| {
            Box::pin(async move {
                let mut rows = conn
                    .query(
                        "SELECT mtime FROM entries WHERE id = ?1 AND deleted_at IS NULL",
                        turso::params![entry_id.as_str()],
                    )
                    .await?;
                let row = rows
                    .next()
                    .await?
                    .ok_or_else(|| Error::NotFound(entry_id.clone()))?;
                let current_mtime = int_col(&row, 0)?;
                drop(rows);
                if expected_mtime.is_some_and(|expected| expected != current_mtime) {
                    return Err(Error::Stale);
                }

                // 1. 更新 cell 布局列（不触发投影、BM25 或版本快照）
                for layout in &patch.cell_layouts {
                    let mut rows = conn
                        .query(
                            "SELECT x, y, width, height, color, z_index, collapsed
                             FROM wiki_entry_cells WHERE id = ?1 AND entry_id = ?2",
                            turso::params![layout.id.as_str(), entry_id.as_str()],
                        )
                        .await?;
                    let Some(row) = rows.next().await? else {
                        continue;
                    };
                    let cur_x = opt_real_col(&row, 0)?;
                    let cur_y = opt_real_col(&row, 1)?;
                    let cur_w = opt_real_col(&row, 2)?;
                    let cur_h = opt_real_col(&row, 3)?;
                    let cur_color = text_col(&row, 4)?;
                    let cur_z = int_col(&row, 5)?;
                    let cur_collapsed = int_col(&row, 6)? != 0;
                    drop(rows);

                    let next_x = layout.x.or(cur_x);
                    let next_y = layout.y.or(cur_y);
                    let next_w = layout.width.or(cur_w);
                    let next_h = if layout.clear_height {
                        None
                    } else {
                        layout.height.or(cur_h)
                    };
                    let next_color = layout
                        .color
                        .as_deref()
                        .map(|c| c.trim().to_string())
                        .unwrap_or(cur_color);
                    let next_z = layout.z_index.unwrap_or(cur_z);
                    let next_collapsed = layout.collapsed.unwrap_or(cur_collapsed);

                    conn.execute(
                        "UPDATE wiki_entry_cells
                         SET x = ?1, y = ?2, width = ?3, height = ?4, color = ?5, z_index = ?6, collapsed = ?7
                         WHERE id = ?8 AND entry_id = ?9",
                        turso::params![
                            next_x,
                            next_y,
                            next_w,
                            next_h,
                            next_color.as_str(),
                            next_z,
                            i64::from(next_collapsed),
                            layout.id.as_str(),
                            entry_id.as_str(),
                        ],
                    )
                    .await?;
                }

                // 2. 删除指定边
                for edge_id in &patch.edge_ids_delete {
                    conn.execute(
                        "DELETE FROM wiki_edges WHERE id = ?1 AND entry_id = ?2",
                        turso::params![edge_id.as_str(), entry_id.as_str()],
                    )
                    .await?;
                }

                // 3. 校验并 upsert 新增/修改的边
                if !patch.edges_upsert.is_empty() {
                    let cells = load_cells(conn, &entry_id).await?;
                    let visible_ids: HashSet<&str> = cells
                        .iter()
                        .filter(|c| !c.stored)
                        .map(|c| c.id.as_str())
                        .collect();
                    let upserts = crate::cells::materialize_edges(&patch.edges_upsert, &visible_ids)?;
                    for edge in &upserts {
                        conn.execute(
                            "INSERT INTO wiki_edges
                                (id, entry_id, from_cell_id, from_side, from_end, to_cell_id, to_side, to_end, label, color, style)
                             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                             ON CONFLICT(id) DO UPDATE SET
                                from_cell_id = excluded.from_cell_id,
                                from_side = excluded.from_side,
                                from_end = excluded.from_end,
                                to_cell_id = excluded.to_cell_id,
                                to_side = excluded.to_side,
                                to_end = excluded.to_end,
                                label = excluded.label,
                                color = excluded.color,
                                style = excluded.style",
                            turso::params![
                                edge.id.as_str(),
                                entry_id.as_str(),
                                edge.from_cell_id.as_str(),
                                edge.from_side.as_str(),
                                edge.from_end.as_str(),
                                edge.to_cell_id.as_str(),
                                edge.to_side.as_str(),
                                edge.to_end.as_str(),
                                edge.label.as_str(),
                                edge.color.as_str(),
                                edge.style.as_str(),
                            ],
                        )
                        .await?;
                    }
                }

                // 4. 仅推进 mtime（不触发 BM25 与版本快照）
                conn.execute(
                    "UPDATE entries SET mtime = ?1 WHERE id = ?2",
                    turso::params![new_mtime, entry_id.as_str()],
                )
                .await?;

                load_edges(conn, &entry_id).await
            })
        })
        .await
    }

    async fn has_agent_cells(&self, agent_id: &str, agent_path: Option<&str>) -> Result<bool> {
        use crate::cells::{AgentCell, CellKind};

        let conn = self.locked().await;
        let mut rows = conn
            .query(
                "SELECT c.content
                 FROM wiki_cell_records c JOIN wiki_entry_cells p ON p.id = c.id
                 JOIN entries e ON e.id = p.entry_id
                 WHERE c.kind = ?1 AND e.deleted_at IS NULL",
                turso::params![AgentCell::NAME],
            )
            .await?;
        while let Some(row) = rows.next().await? {
            let content = text_col(&row, 0)?;
            if let Ok(body) = AgentCell::decode(&content)
                && agent_cell_matches(&body, agent_id, agent_path)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    async fn sync_agent_cells(
        &self,
        agent_id: &str,
        agent_path: Option<&str>,
        transcript: &str,
    ) -> Result<Vec<String>> {
        use crate::cells::{AgentBody, AgentCell, CellKind};

        let agent_id = agent_id.trim().to_string();
        let agent_path = agent_path
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(str::to_string);
        let transcript = transcript.trim().to_string();

        let conn = self.locked().await;
        run_in_txn(&conn, |conn| {
            Box::pin(async move {
                let mut rows = conn
                    .query(
                        "SELECT c.id, p.entry_id, c.content
                         FROM wiki_cell_records c JOIN wiki_entry_cells p ON p.id = c.id
                         JOIN entries e ON e.id = p.entry_id
                         WHERE c.kind = ?1 AND e.deleted_at IS NULL",
                        turso::params![AgentCell::NAME],
                    )
                    .await?;
                let mut per_entry: HashMap<String, Vec<(String, String)>> = HashMap::new();
                while let Some(row) = rows.next().await? {
                    let cell_id = text_col(&row, 0)?;
                    let entry_id = text_col(&row, 1)?;
                    let content = text_col(&row, 2)?;
                    let Ok(body) = AgentCell::decode(&content) else {
                        continue;
                    };
                    if !agent_cell_matches(&body, &agent_id, agent_path.as_deref()) {
                        continue;
                    }
                    let updated = AgentBody {
                        agent_id: if !agent_id.is_empty() {
                            agent_id.clone()
                        } else {
                            body.agent_id
                        },
                        agent_path: agent_path.clone().unwrap_or(body.agent_path),
                        transcript: transcript.clone(),
                    };
                    let encoded = AgentCell::encode(&updated)?;
                    if encoded == content {
                        continue;
                    }
                    per_entry
                        .entry(entry_id)
                        .or_default()
                        .push((cell_id, encoded));
                }
                drop(rows);

                if per_entry.is_empty() {
                    return Ok(Vec::new());
                }

                let mut changed = Vec::with_capacity(per_entry.len());
                for (entry_id, updates) in per_entry {
                    for (cell_id, encoded) in updates {
                        conn.execute(
                            "UPDATE wiki_cell_records SET content = ?2 WHERE id = ?1",
                            turso::params![cell_id, encoded],
                        )
                        .await?;
                    }
                    let Ok(uuid) = uuid::Uuid::parse_str(&entry_id) else {
                        continue;
                    };
                    let mut entry = match load_entry(conn, uuid).await {
                        Ok(entry) => entry,
                        Err(Error::NotFound(_)) => continue,
                        Err(error) => return Err(error),
                    };
                    let cells = load_cells(conn, &entry.id).await?;
                    entry.content = crate::cells::project(&cells);
                    conn.execute(
                        "UPDATE entries SET content = ?2 WHERE id = ?1 AND deleted_at IS NULL",
                        turso::params![entry.id.as_str(), entry.content.as_str()],
                    )
                    .await?;
                    reindex_entry(conn, &entry).await?;
                    rebuild_out_links(conn, &entry).await?;
                    changed.push(entry.id);
                }
                Ok(changed)
            })
        })
        .await
    }

    async fn has_acp_cells(&self, session_id: &str) -> Result<bool> {
        use crate::cells::{AcpCell, CellKind};

        let target = session_id.trim();
        if target.is_empty() {
            return Ok(false);
        }
        let conn = self.locked().await;
        let mut rows = conn
            .query(
                "SELECT c.content
                 FROM wiki_cell_records c JOIN wiki_entry_cells p ON p.id = c.id
                 JOIN entries e ON e.id = p.entry_id
                 WHERE c.kind = ?1 AND e.deleted_at IS NULL",
                turso::params![AcpCell::NAME],
            )
            .await?;
        while let Some(row) = rows.next().await? {
            let content = text_col(&row, 0)?;
            if let Ok(body) = AcpCell::decode(&content)
                && body.session_id == target
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    async fn sync_acp_cells(
        &self,
        session_id: &str,
        next: &crate::cells::AcpBody,
    ) -> Result<Vec<String>> {
        use crate::cells::{AcpBody, AcpCell, CellKind};

        let target = session_id.trim().to_string();
        if target.is_empty() {
            return Ok(Vec::new());
        }
        let next = next.clone();

        let conn = self.locked().await;
        run_in_txn(&conn, |conn| {
            Box::pin(async move {
                let mut rows = conn
                    .query(
                        "SELECT c.id, p.entry_id, c.content
                         FROM wiki_cell_records c JOIN wiki_entry_cells p ON p.id = c.id
                         JOIN entries e ON e.id = p.entry_id
                         WHERE c.kind = ?1 AND e.deleted_at IS NULL",
                        turso::params![AcpCell::NAME],
                    )
                    .await?;
                let mut per_entry: HashMap<String, Vec<(String, String)>> = HashMap::new();
                while let Some(row) = rows.next().await? {
                    let cell_id = text_col(&row, 0)?;
                    let entry_id = text_col(&row, 1)?;
                    let content = text_col(&row, 2)?;
                    let Ok(body) = AcpCell::decode(&content) else {
                        continue;
                    };
                    if body.session_id != target {
                        continue;
                    }
                    let updated = AcpBody {
                        session_id: target.clone(),
                        title: if next.title.trim().is_empty() {
                            body.title
                        } else {
                            next.title.clone()
                        },
                        harness_id: if next.harness_id.trim().is_empty() {
                            body.harness_id
                        } else {
                            next.harness_id.clone()
                        },
                        harness_name: if next.harness_name.trim().is_empty() {
                            body.harness_name
                        } else {
                            next.harness_name.clone()
                        },
                        transcript: next.transcript.clone(),
                    };
                    let encoded = AcpCell::encode(&updated)?;
                    if encoded == content {
                        continue;
                    }
                    per_entry
                        .entry(entry_id)
                        .or_default()
                        .push((cell_id, encoded));
                }
                drop(rows);

                if per_entry.is_empty() {
                    return Ok(Vec::new());
                }

                let mut changed = Vec::with_capacity(per_entry.len());
                for (entry_id, updates) in per_entry {
                    for (cell_id, encoded) in updates {
                        conn.execute(
                            "UPDATE wiki_cell_records SET content = ?2 WHERE id = ?1",
                            turso::params![cell_id, encoded],
                        )
                        .await?;
                    }
                    let Ok(uuid) = uuid::Uuid::parse_str(&entry_id) else {
                        continue;
                    };
                    let mut entry = match load_entry(conn, uuid).await {
                        Ok(entry) => entry,
                        Err(Error::NotFound(_)) => continue,
                        Err(error) => return Err(error),
                    };
                    let cells = load_cells(conn, &entry.id).await?;
                    entry.content = crate::cells::project(&cells);
                    conn.execute(
                        "UPDATE entries SET content = ?2 WHERE id = ?1 AND deleted_at IS NULL",
                        turso::params![entry.id.as_str(), entry.content.as_str()],
                    )
                    .await?;
                    reindex_entry(conn, &entry).await?;
                    rebuild_out_links(conn, &entry).await?;
                    changed.push(entry.id);
                }
                Ok(changed)
            })
        })
        .await
    }

    async fn list_versions(&self, id: uuid::Uuid) -> Result<Vec<EntryVersionSummary>> {
        let conn = self.locked().await;
        let mut rows = conn
            .query(
                "SELECT version, created_at FROM entry_versions WHERE entry_id = ?1 \
                 ORDER BY version DESC",
                turso::params![id.to_string()],
            )
            .await?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().await? {
            out.push(EntryVersionSummary {
                version: int_col(&row, 0)?,
                created_at: int_col(&row, 1)?,
            });
        }
        Ok(out)
    }

    async fn get_version(&self, id: uuid::Uuid, version: i64) -> Result<KnowledgeEntryData> {
        let conn = self.locked().await;
        Ok(load_version(&conn, id, version).await?.entry)
    }

    async fn restore_version(&self, id: uuid::Uuid, version: i64) -> Result<()> {
        let conn = self.locked().await;
        run_in_txn(&conn, |conn| {
            Box::pin(async move {
                let snapshot = load_version(conn, id, version).await?;
                let mut entry = normalize_entry(snapshot.entry)?;
                let mut rows = conn
                    .query(
                        "SELECT mtime FROM entries WHERE id = ?1 AND deleted_at IS NULL",
                        turso::params![id.to_string()],
                    )
                    .await?;
                let row = rows
                    .next()
                    .await?
                    .ok_or_else(|| Error::NotFound(id.to_string()))?;
                entry.mtime = unix_now().max(int_col(&row, 0)?.saturating_add(1));
                drop(rows);
                match snapshot.cells {
                    Some(cells) => {
                        protect_cell_anchors(conn, &entry.id, &cells).await?;
                        let visible_ids: HashSet<&str> = cells
                            .iter()
                            .filter(|c| !c.stored)
                            .map(|c| c.id.as_str())
                            .collect();
                        replace_cells(conn, &entry.id, &cells).await?;
                        if let Some(edges) = snapshot.edges {
                            let kept: Vec<_> = edges
                                .into_iter()
                                .filter(|e| {
                                    visible_ids.contains(e.from_cell_id.as_str())
                                        && visible_ids.contains(e.to_cell_id.as_str())
                                })
                                .collect();
                            replace_edges(conn, &entry.id, &kept).await?;
                        } else {
                            prune_dangling_edges(conn, &entry.id, &visible_ids).await?;
                        }
                    }
                    None => reconcile_cells(conn, &entry, true).await?,
                }
                update_entry_row(conn, &entry).await?;
                write_derived(conn, &entry).await
            })
        })
        .await
    }
}

#[async_trait]
impl WikiIndexStorage for TursoWikiStorage {
    async fn get_in_links_batch(&self, ids: &[String]) -> Result<Vec<Vec<String>>> {
        fetch_adjacency(&self.conn, ids, "to_id", "from_id").await
    }

    async fn get_out_links_batch(&self, ids: &[String]) -> Result<Vec<Vec<String>>> {
        fetch_adjacency(&self.conn, ids, "from_id", "to_id").await
    }

    async fn get_citations(&self, id: &str) -> Result<Vec<String>> {
        let conn = self.locked().await;
        // 回收站词条的引用同样不可见,与 links 的口径一致。
        let mut rows = conn
            .query(
                "SELECT citekey FROM entry_citations WHERE entry_id = ?1                  AND (SELECT deleted_at FROM entries WHERE id = ?1) IS NULL",
                turso::params![id.to_string()],
            )
            .await?;
        let mut keys = Vec::new();
        while let Some(row) = rows.next().await? {
            keys.push(text_col(&row, 0)?);
        }
        Ok(keys)
    }

    async fn get_citing_entries(&self, citekey: &str) -> Result<Vec<String>> {
        let conn = self.locked().await;
        let mut rows = conn
            .query(
                "SELECT c.entry_id FROM entry_citations c                  JOIN entries e ON e.id = c.entry_id                  WHERE c.citekey = ?1 AND e.deleted_at IS NULL                  ORDER BY c.entry_id",
                turso::params![citekey.to_string()],
            )
            .await?;
        let mut ids = Vec::new();
        while let Some(row) = rows.next().await? {
            ids.push(text_col(&row, 0)?);
        }
        Ok(ids)
    }

    async fn get_mentions(&self, id: &str) -> Result<Vec<String>> {
        let conn = self.locked().await;
        // 目标必须存在且未删除;标题 + 全部别名都是提及探测词。
        let mut rows = conn
            .query(
                "SELECT title, alias FROM entries WHERE id = ?1 AND deleted_at IS NULL",
                turso::params![id.to_string()],
            )
            .await?;
        let Some(row) = rows.next().await? else {
            return Err(Error::NotFound(id.to_string()));
        };
        let title = text_col(&row, 0)?;
        let alias: Vec<String> = serde_json::from_str(&text_col(&row, 1)?)?;
        drop(rows);

        let mut terms: Vec<String> = Vec::new();
        for term in std::iter::once(title).chain(alias) {
            let term = term.trim().to_string();
            if !term.is_empty() && !terms.contains(&term) {
                terms.push(term);
            }
        }

        let mut mentions: Vec<String> = Vec::new();
        for term in &terms {
            // 未链接的纯文本提及:正文含该词,且没有 [[链接]] 指向目标。
            let pattern = format!("%{}%", like_escape(term));
            let mut rows = conn
                .query(
                    "SELECT DISTINCT e.id FROM entries e \
                     WHERE e.deleted_at IS NULL AND e.id != ?1 \
                     AND e.id NOT IN (SELECT from_id FROM entry_links WHERE to_id = ?1) \
                     AND e.content LIKE ?2 ESCAPE '\\' ORDER BY e.id",
                    turso::params![id.to_string(), pattern],
                )
                .await?;
            while let Some(row) = rows.next().await? {
                let hit = text_col(&row, 0)?;
                if !mentions.contains(&hit) {
                    mentions.push(hit);
                }
            }
        }
        mentions.sort();
        Ok(mentions)
    }
}

#[async_trait]
impl WikiSearchStorage for TursoWikiStorage {
    async fn search_with_filter(
        &self,
        query: &str,
        limit: usize,
        filter: &SearchFilter,
    ) -> Result<Vec<SearchHit>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        // 查询 token 去重(保序):重复词不应重复计分。
        let mut terms: Vec<String> = Vec::new();
        for token in tokenize(query) {
            if !terms.contains(&token) {
                terms.push(token);
            }
        }
        if terms.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.locked().await;

        // 全库统计只算未删除词条(N 与平均文档长度)。
        let mut stats_rows = conn
            .query(
                "SELECT COUNT(*), COALESCE(AVG(d.length), 0.0) \
                 FROM search_docs d JOIN entries e ON e.id = d.entry_id \
                 WHERE e.deleted_at IS NULL",
                (),
            )
            .await?;
        let (n_docs, avgdl) = match stats_rows.next().await? {
            Some(row) => (int_col(&row, 0)? as usize, real_col(&row, 1)?),
            None => return Ok(Vec::new()),
        };
        if n_docs == 0 {
            return Ok(Vec::new());
        }

        // 候选 postings(查询词的全部命中,只算未删除词条)。
        let mut tf: HashMap<String, HashMap<String, i64>> = HashMap::new(); // entry -> term -> tf
        let mut df: HashMap<String, usize> = HashMap::new(); // term -> 含该词文档数
        for chunk in terms.chunks(IN_CHUNK) {
            let placeholders = (1..=chunk.len())
                .map(|position| format!("?{position}"))
                .collect::<Vec<_>>()
                .join(", ");
            let sql = format!(
                "SELECT p.term, p.entry_id, p.tf FROM search_postings p \
                 JOIN entries e ON e.id = p.entry_id \
                 WHERE p.term IN ({placeholders}) AND e.deleted_at IS NULL"
            );
            let mut rows = conn
                .query(&sql, turso::params_from_iter(chunk.iter().map(text_value)))
                .await?;
            while let Some(row) = rows.next().await? {
                let term = text_col(&row, 0)?;
                let entry_id = text_col(&row, 1)?;
                let count = int_col(&row, 2)?;
                tf.entry(entry_id).or_default().insert(term.clone(), count);
                *df.entry(term).or_insert(0) += 1;
            }
        }
        if tf.is_empty() {
            return Ok(Vec::new());
        }

        // 候选元数据:文档长度 + mtime + title(时间窗在此过滤,title 用于重叠重排)。
        let candidates: Vec<String> = tf.keys().cloned().collect();
        let mut meta: HashMap<String, (i64, i64, String)> = HashMap::new(); // id -> (mtime, length, title)
        for chunk in candidates.chunks(IN_CHUNK) {
            let placeholders = (1..=chunk.len())
                .map(|position| format!("?{position}"))
                .collect::<Vec<_>>()
                .join(", ");
            let sql = format!(
                "SELECT e.id, e.mtime, d.length, e.title FROM entries e \
                 JOIN search_docs d ON d.entry_id = e.id \
                 WHERE e.id IN ({placeholders}) AND e.deleted_at IS NULL"
            );
            let mut rows = conn
                .query(&sql, turso::params_from_iter(chunk.iter().map(text_value)))
                .await?;
            while let Some(row) = rows.next().await? {
                let entry_id = text_col(&row, 0)?;
                let mtime = int_col(&row, 1)?;
                let length = int_col(&row, 2)?;
                let title = text_col(&row, 3)?;
                let since_ok = filter.mtime_since.is_none_or(|s| mtime >= s);
                let until_ok = filter.mtime_until.is_none_or(|u| mtime <= u);
                if since_ok && until_ok {
                    meta.insert(entry_id, (mtime, length, title));
                }
            }
        }

        // 标签 AND 过滤:每个候选须含全部过滤标签。
        if !filter.tags.is_empty() {
            let wanted: Vec<String> = filter
                .tags
                .iter()
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty())
                .collect::<HashSet<_>>()
                .into_iter()
                .collect();
            if wanted.is_empty() {
                return Ok(Vec::new());
            }
            let mut tag_hits: HashMap<String, usize> = HashMap::new();
            let live: Vec<String> = meta.keys().cloned().collect();
            for chunk in live.chunks(IN_CHUNK) {
                let entry_placeholders = (1..=chunk.len())
                    .map(|position| format!("?{position}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let tag_placeholders = (chunk.len() + 1..=chunk.len() + wanted.len())
                    .map(|position| format!("?{position}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let sql = format!(
                    "SELECT entry_id, tag FROM tags \
                     WHERE entry_id IN ({entry_placeholders}) AND tag IN ({tag_placeholders})"
                );
                let mut params: Vec<Value> = chunk.iter().map(text_value).collect();
                params.extend(wanted.iter().map(text_value));
                let mut rows = conn.query(&sql, turso::params_from_iter(params)).await?;
                while let Some(row) = rows.next().await? {
                    let entry_id = text_col(&row, 0)?;
                    // 同一 (tag, entry) 至多一行,计数即可判「全含」。
                    *tag_hits.entry(entry_id).or_insert(0) += 1;
                }
            }
            meta.retain(|id, _| tag_hits.get(id).is_some_and(|&n| n >= wanted.len()));
        }

        // BM25 打分 + 标题字符重叠度重排。
        let mut hits: Vec<SearchHit> = tf
            .into_iter()
            .filter_map(|(entry_id, term_tf)| {
                let (_mtime, dl, title) = meta.get(&entry_id)?;
                let mut score = 0.0_f64;
                for term in &terms {
                    let Some(&count) = term_tf.get(term) else {
                        continue;
                    };
                    let df = df.get(term).copied().unwrap_or(0);
                    score += idf(n_docs, df) * bm25_term(count, *dl, avgdl);
                }
                let score = rerank_with_title_overlap(score, query, title);
                (score > 0.0).then_some(SearchHit { entry_id, score })
            })
            .collect();
        // 相关性降序,同分按 entry_id 升序,保证确定性。
        hits.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.entry_id.cmp(&b.entry_id))
        });
        hits.truncate(limit);
        Ok(hits)
    }
}

/// 幂等 schema 初始化:建表 + 旧库补列(`CREATE TABLE IF NOT EXISTS`
/// 不会给已存在的表加列,kms 的 pragma 探测同款)。须在一次性连接上
/// 执行,理由见 [`TursoWikiStorage::open`]。
async fn init_schema_on(conn: &Connection) -> Result<()> {
    conn.execute_batch(SCHEMA_SQL).await?;
    // Create the artifact table before any `pragma_table_info` read so schema
    // changes propagate to subsequent connections (including `:memory:`).
    conn.execute_batch(crate::artifacts::SCHEMA).await?;
    let mut columns = conn
        .query(
            "SELECT name FROM pragma_table_info('entries') WHERE name = 'deleted_at'",
            (),
        )
        .await?;
    let has_deleted_at = columns.next().await?.is_some();
    while columns.next().await?.is_some() {}
    drop(columns);
    if !has_deleted_at {
        conn.execute_batch("ALTER TABLE entries ADD COLUMN deleted_at INTEGER;")
            .await?;
    }
    migrate_cell_records(conn).await?;
    crate::artifacts::migrate_schema(conn).await?;
    migrate_attachment_cells(conn).await?;
    migrate_wiki_uri_links(conn).await
}

async fn migrate_cell_records(conn: &Connection) -> Result<()> {
    let mut rows = conn
        .query(
            "SELECT name FROM sqlite_schema WHERE type = 'table' AND name = 'wiki_cells'",
            (),
        )
        .await?;
    let exists = rows.next().await?.is_some();
    drop(rows);
    if !exists {
        return Ok(());
    }
    for (col, ddl) in [
        (
            "stored",
            "ALTER TABLE wiki_cells ADD COLUMN stored INTEGER NOT NULL DEFAULT 0;",
        ),
        ("x", "ALTER TABLE wiki_cells ADD COLUMN x REAL;"),
        ("y", "ALTER TABLE wiki_cells ADD COLUMN y REAL;"),
        ("width", "ALTER TABLE wiki_cells ADD COLUMN width REAL;"),
        ("height", "ALTER TABLE wiki_cells ADD COLUMN height REAL;"),
        (
            "color",
            "ALTER TABLE wiki_cells ADD COLUMN color TEXT NOT NULL DEFAULT '';",
        ),
        (
            "z_index",
            "ALTER TABLE wiki_cells ADD COLUMN z_index INTEGER NOT NULL DEFAULT 0;",
        ),
        (
            "collapsed",
            "ALTER TABLE wiki_cells ADD COLUMN collapsed INTEGER NOT NULL DEFAULT 0;",
        ),
    ] {
        let mut columns = conn
            .query(
                "SELECT name FROM pragma_table_info('wiki_cells') WHERE name = ?1",
                turso::params![col],
            )
            .await?;
        let exists = columns.next().await?.is_some();
        while columns.next().await?.is_some() {}
        drop(columns);
        if !exists {
            conn.execute_batch(ddl).await?;
        }
    }
    run_in_txn(conn, |conn| Box::pin(async move {
        conn.execute(
            "INSERT INTO wiki_cell_records (id, kind, content) SELECT id, kind, content FROM wiki_cells", (),
        ).await?;
        conn.execute(
            "INSERT INTO wiki_entry_cells (id, entry_id, position, stored, x, y, width, height, color, z_index, collapsed)
             SELECT id, entry_id, position, stored, x, y, width, height, color, z_index, collapsed FROM wiki_cells", (),
        ).await?;
        conn.execute("DROP TABLE wiki_cells", ()).await?;
        Ok(())
    })).await
}

impl TursoWikiStorage {
    async fn store_attachment(
        &self,
        entry_id: uuid::Uuid,
        filename: String,
        data: Vec<u8>,
        mime: &str,
        ext: &str,
    ) -> Result<AttachmentMeta> {
        let blob = self
            .blob
            .as_ref()
            .ok_or_else(|| Error::Unknown("未配置附件存储(with_blob_store)".to_string()))?;
        let entry_id_str = entry_id.to_string();
        let now = unix_now();
        let sha_hex: String = Sha256::digest(&data)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();

        // 词条须存在且未删除。
        {
            let conn = self.locked().await;
            let mut rows = conn
                .query(
                    "SELECT id FROM entries WHERE id = ?1 AND deleted_at IS NULL",
                    turso::params![entry_id_str.clone()],
                )
                .await?;
            if rows.next().await?.is_none() {
                return Err(Error::NotFound(entry_id_str));
            }
        }

        // key 按附件 id 一对一(不做内容寻址:免引用计数,purge/detach
        // 直接删 key;跨词条去重交给对象层 GC,取舍见模块文档)。
        let attachment_id = uuid::Uuid::new_v4();
        let key = format!("attachments/{entry_id_str}/{attachment_id}.{ext}");
        blob.put(&key, data.clone()).await?;

        let meta = AttachmentMeta {
            id: attachment_id.to_string(),
            entry_id: entry_id_str,
            filename,
            mime: mime.to_string(),
            size: data.len() as i64,
            sha256: sha_hex,
            created_at: now,
        };
        let insert = async {
            let conn = self.locked().await;
            conn.execute(
                "INSERT INTO attachments (id, entry_id, filename, mime, size, sha256, storage_key, created_at) \
                 SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8 FROM entries WHERE id = ?2 AND deleted_at IS NULL",
                turso::params![
                    meta.id.clone(),
                    meta.entry_id.clone(),
                    meta.filename.clone(),
                    meta.mime.clone(),
                    meta.size,
                    meta.sha256.clone(),
                    key.clone(),
                    meta.created_at,
                ],
            )
            .await
        };
        match insert.await {
            Ok(1) => Ok(meta),
            result => {
                // 行失败或词条已被并发移入回收站，丢弃未登记的 blob。
                let _ = blob.delete(&key).await;
                Err(result
                    .err()
                    .map(Error::from)
                    .unwrap_or(Error::NotFound(meta.entry_id)))
            }
        }
    }
}

#[async_trait]
impl WikiAttachmentStorage for TursoWikiStorage {
    async fn attach_image(
        &self,
        entry_id: uuid::Uuid,
        filename: String,
        data: Vec<u8>,
    ) -> Result<AttachmentMeta> {
        crate::attachments::validate_image(&filename, &data)?;
        let Some((mime, ext)) = image_type_from_filename(&filename) else {
            return Err(Error::Unknown(format!(
                "不支持的图像格式:{filename}(白名单:png/jpg/jpeg/gif/webp/svg/bmp/avif)"
            )));
        };
        self.store_attachment(entry_id, filename, data, &mime, &ext)
            .await
    }

    async fn attach_demo(
        &self,
        entry_id: uuid::Uuid,
        filename: String,
        source: String,
    ) -> Result<AttachmentMeta> {
        crate::attachments::validate_demo(&filename, &source)?;
        self.store_attachment(
            entry_id,
            filename,
            source.into_bytes(),
            crate::attachments::DEMO_MIME,
            "tsx",
        )
        .await
    }

    async fn attach_excalidraw(
        &self,
        entry_id: uuid::Uuid,
        filename: String,
        source: String,
    ) -> Result<AttachmentMeta> {
        crate::attachments::validate_excalidraw(&filename, &source)?;
        self.store_attachment(
            entry_id,
            filename,
            source.into_bytes(),
            crate::attachments::EXCALIDRAW_MIME,
            "excalidraw",
        )
        .await
    }

    async fn list_attachments(&self, entry_id: uuid::Uuid) -> Result<Vec<AttachmentMeta>> {
        let conn = self.locked().await;
        let mut rows = conn
            .query(
                "SELECT id, entry_id, filename, mime, size, sha256, created_at \
                 FROM attachments WHERE entry_id = ?1 ORDER BY created_at, id",
                turso::params![entry_id.to_string()],
            )
            .await?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().await? {
            out.push(attachment_from_row(&row)?);
        }
        Ok(out)
    }

    async fn get_attachment(
        &self,
        entry_id: uuid::Uuid,
        attachment_id: uuid::Uuid,
    ) -> Result<(AttachmentMeta, Vec<u8>)> {
        let (meta, key) = {
            let conn = self.locked().await;
            let mut rows = conn
                .query(
                    "SELECT id, entry_id, filename, mime, size, sha256, created_at, storage_key \
                     FROM attachments WHERE id = ?1 AND entry_id = ?2",
                    turso::params![attachment_id.to_string(), entry_id.to_string()],
                )
                .await?;
            match rows.next().await? {
                Some(row) => {
                    let key = text_col(&row, 7)?;
                    (attachment_from_row(&row)?, key)
                }
                None => return Err(Error::NotFound(attachment_id.to_string())),
            }
        };
        let blob = self
            .blob
            .as_ref()
            .ok_or_else(|| Error::Unknown("未配置附件存储(with_blob_store)".to_string()))?;
        let data = blob.get(&key).await?;
        Ok((meta, data))
    }

    async fn detach_attachment(
        &self,
        entry_id: uuid::Uuid,
        attachment_id: uuid::Uuid,
    ) -> Result<()> {
        let conn = self.locked().await;
        let mut key: Option<String> = None;
        run_in_txn(&conn, |conn| {
            let key = &mut key;
            Box::pin(async move {
                let mut rows = conn
                    .query(
                        "SELECT storage_key FROM attachments WHERE id = ?1 AND entry_id = ?2",
                        turso::params![attachment_id.to_string(), entry_id.to_string()],
                    )
                    .await?;
                if let Some(row) = rows.next().await? {
                    let storage_key = text_col(&row, 0)?;
                    drop(rows);
                    ensure_attachment_unused(
                        conn,
                        &entry_id.to_string(),
                        &attachment_id.to_string(),
                        None,
                    )
                    .await?;
                    *key = Some(storage_key);
                    conn.execute(
                        "DELETE FROM attachments WHERE id = ?1 AND entry_id = ?2",
                        turso::params![attachment_id.to_string(), entry_id.to_string()],
                    )
                    .await?;
                }
                Ok(())
            })
        })
        .await?;
        drop(conn);
        if let Some(key) = key {
            if let Some(blob) = &self.blob {
                if let Err(error) = blob.delete(&key).await {
                    tracing::warn!(key = %key, %error, "detach: failed to delete attachment blob");
                }
            }
        }
        // 行不存在 → 幂等 no-op(契约)。
        Ok(())
    }
}

/// 扩展名 → (MIME, 规范化小写扩展名);仅图像白名单。
fn image_type_from_filename(name: &str) -> Option<(String, String)> {
    let dot = name.rfind('.')?;
    let ext = name[dot + 1..].to_ascii_lowercase();
    let mime = match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "avif" => "image/avif",
        _ => return None,
    };
    Some((mime.to_string(), ext))
}

fn attachment_from_row(row: &turso::Row) -> Result<AttachmentMeta> {
    Ok(AttachmentMeta {
        id: text_col(row, 0)?,
        entry_id: text_col(row, 1)?,
        filename: text_col(row, 2)?,
        mime: text_col(row, 3)?,
        size: int_col(row, 4)?,
        sha256: text_col(row, 5)?,
        created_at: int_col(row, 6)?,
    })
}

// ─────────────────────── 词条行读写(自由函数,单/批量共用) ───────────────────────

/// 写入前规范化与校验:trim 首尾空白;全空白标题拒绝。
/// 不折叠大小写——`BRCA1` 与 `brca1` 对专业缩写是不同词条,保持区分。
fn normalize_entry(entry: KnowledgeEntryData) -> Result<KnowledgeEntryData> {
    let title = entry.title.trim().to_string();
    if title.is_empty() {
        return Err(Error::EmptyTitle);
    }
    Ok(KnowledgeEntryData { title, ..entry })
}

/// 事务内预检标题占用(trim 后精确匹配,含回收站中未净删的词条):
/// 命中返回占用者 id;`exclude_id` 跳过自身(重命名为现名不算占用)。
/// 预检只求友好错误,并发窗口仍由 `UNIQUE(title)` 约束兜底。
async fn title_owner(
    conn: &Connection,
    title: &str,
    exclude_id: Option<&str>,
) -> Result<Option<String>> {
    let mut rows = match exclude_id {
        Some(id) => {
            conn.query(
                "SELECT id FROM entries WHERE title = ?1 AND id != ?2",
                turso::params![title.to_string(), id.to_string()],
            )
            .await?
        }
        None => {
            conn.query(
                "SELECT id FROM entries WHERE title = ?1",
                turso::params![title.to_string()],
            )
            .await?
        }
    };
    match rows.next().await? {
        Some(row) => Ok(Some(text_col(&row, 0)?)),
        None => Ok(None),
    }
}

async fn insert_entry(conn: &Connection, entry: &KnowledgeEntryData) -> Result<()> {
    if let Some(existing_id) = title_owner(conn, &entry.title, None).await? {
        return Err(Error::DuplicateTitle {
            title: entry.title.clone(),
            existing_id,
        });
    }
    conn.execute(
        "INSERT INTO entries (id, title, alias, content, ctime, mtime) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        turso::params![
            entry.id.clone(),
            entry.title.clone(),
            serde_json::to_string(&entry.alias)?,
            entry.content.clone(),
            entry.ctime,
            entry.mtime,
        ],
    )
    .await?;
    Ok(())
}

async fn update_entry_row(conn: &Connection, entry: &KnowledgeEntryData) -> Result<()> {
    if let Some(existing_id) = title_owner(conn, &entry.title, Some(&entry.id)).await? {
        return Err(Error::DuplicateTitle {
            title: entry.title.clone(),
            existing_id,
        });
    }
    let affected = conn
        .execute(
            "UPDATE entries SET title = ?2, alias = ?3, content = ?4, ctime = ?5, mtime = ?6 \
             WHERE id = ?1 AND deleted_at IS NULL",
            turso::params![
                entry.id.clone(),
                entry.title.clone(),
                serde_json::to_string(&entry.alias)?,
                entry.content.clone(),
                entry.ctime,
                entry.mtime,
            ],
        )
        .await?;
    if affected == 0 {
        return Err(Error::NotFound(entry.id.clone()));
    }
    Ok(())
}

/// 词条行写入后的全部衍生数据维护:倒排、别名/标签、出边、版本快照。
/// 须在调用方事务内执行。
async fn write_derived(conn: &Connection, entry: &KnowledgeEntryData) -> Result<()> {
    reindex_entry(conn, entry).await?;
    rebuild_out_links(conn, entry).await?;
    snapshot_version(conn, entry).await?;
    Ok(())
}

/// 重建 `entry` 的检索倒排与别名/标签索引:文档 = title + alias +
/// content 拼接后分词。幂等:先清该条目旧行再写。
async fn reindex_entry(conn: &Connection, entry: &KnowledgeEntryData) -> Result<()> {
    for table in ["search_postings", "search_docs", "aliases", "tags"] {
        conn.execute(
            &format!("DELETE FROM {table} WHERE entry_id = ?1"),
            turso::params![entry.id.clone()],
        )
        .await?;
    }

    let mut doc = String::with_capacity(entry.title.len() + entry.content.len() + 16);
    doc.push_str(&entry.title);
    for alias in &entry.alias {
        doc.push('\n');
        doc.push_str(alias);
    }
    doc.push('\n');
    doc.push_str(&entry.content);
    let tokens = tokenize(&doc);

    conn.execute(
        "INSERT INTO search_docs (entry_id, length) VALUES (?1, ?2)",
        turso::params![entry.id.clone(), tokens.len() as i64],
    )
    .await?;

    let mut term_tf: HashMap<&str, i64> = HashMap::new();
    for token in &tokens {
        *term_tf.entry(token.as_str()).or_insert(0) += 1;
    }
    for (term, count) in term_tf {
        conn.execute(
            "INSERT INTO search_postings (term, entry_id, tf) VALUES (?1, ?2, ?3)",
            turso::params![term, entry.id.clone(), count],
        )
        .await?;
    }

    // 别名:trim、去空、去重;INSERT OR IGNORE —— 撞其他词条的别名时
    // 先占者赢,解析口径稳定(先标题后别名,见 resolve_target)。
    let mut aliases: HashSet<&str> = HashSet::new();
    for alias in &entry.alias {
        let alias = alias.trim();
        if !alias.is_empty() {
            aliases.insert(alias);
        }
    }
    for alias in aliases {
        conn.execute(
            "INSERT OR IGNORE INTO aliases (alias, entry_id) VALUES (?1, ?2)",
            turso::params![alias, entry.id.clone()],
        )
        .await?;
    }

    // 标签:同样 trim、去空、去重;大小写不折叠(与标题口径一致)。
    let mut tags: HashSet<&str> = HashSet::new();
    for tag in &entry.tags {
        let tag = tag.trim();
        if !tag.is_empty() {
            tags.insert(tag);
        }
    }
    for tag in tags {
        conn.execute(
            "INSERT OR IGNORE INTO tags (tag, entry_id) VALUES (?1, ?2)",
            turso::params![tag, entry.id.clone()],
        )
        .await?;
    }
    Ok(())
}

/// 从正文解析内链，跳过悬空目标、自指和重复边。
async fn resolve_out_links(conn: &Connection, id: &str, content: &str) -> Result<Vec<String>> {
    let mut targets: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for link in Parser::new().extract_links(content) {
        if link.kind != LinkKind::Wiki {
            continue;
        }
        if !seen.insert(link.target.clone()) {
            continue;
        }
        if let Some(target) = resolve_target(conn, &link.target).await? {
            if target != id && !targets.contains(&target) {
                targets.push(target);
            }
        }
    }
    Ok(targets)
}

async fn rebuild_out_links(conn: &Connection, entry: &KnowledgeEntryData) -> Result<()> {
    let targets = resolve_out_links(conn, &entry.id, &entry.content).await?;
    set_out_links(conn, &entry.id, &targets).await?;

    // 引用边:pandoc `[@citekey]` 提取,按 citekey 去重;citekey 不在
    // entries 表里解析(resolve_target 不适用),悬空键照存 —— 引用的
    // 文献可能尚未导入,导入后反查即可命中。
    let mut citekeys: Vec<String> = Vec::new();
    let mut cited: HashSet<String> = HashSet::new();
    for citation in Parser::new().extract_citations(&entry.content) {
        if cited.insert(citation.key.clone()) && citekeys.len() < 200 {
            citekeys.push(citation.key);
        }
    }
    set_out_citations(conn, &entry.id, &citekeys).await
}

/// 覆盖式写引用边。
async fn set_out_citations(conn: &Connection, from: &str, citekeys: &[String]) -> Result<()> {
    conn.execute(
        "DELETE FROM entry_citations WHERE entry_id = ?1",
        turso::params![from],
    )
    .await?;
    for key in citekeys {
        conn.execute(
            "INSERT OR IGNORE INTO entry_citations (entry_id, citekey) VALUES (?1, ?2)",
            turso::params![from, key.as_str()],
        )
        .await?;
    }
    Ok(())
}

/// 内链目标解析:按标题、UUID、别名依次查找未删除词条。
async fn resolve_target(conn: &Connection, target: &str) -> Result<Option<String>> {
    let uuid = uuid::Uuid::parse_str(target).ok().map(|id| id.to_string());
    let mut rows = conn
        .query(
            "SELECT COALESCE(
                (SELECT id FROM entries WHERE title = ?1 AND deleted_at IS NULL),
                (SELECT id FROM entries WHERE id = ?2 AND deleted_at IS NULL),
                (SELECT a.entry_id FROM aliases a JOIN entries e ON e.id = a.entry_id
                 WHERE a.alias = ?1 AND e.deleted_at IS NULL)
             )",
            turso::params![target.to_string(), uuid],
        )
        .await?;
    if let Some(row) = rows.next().await? {
        if row.get_value(0)? != Value::Null {
            let result = text_col(&row, 0)?;
            drop(rows);
            return Ok(Some(result));
        }
    }
    drop(rows);
    Ok(None)
}

/// 覆盖式写出边:删净旧边再插入;重复目标由调用方去重,这里 IGNORE 兜底。
async fn set_out_links(conn: &Connection, from: &str, targets: &[String]) -> Result<()> {
    conn.execute(
        "DELETE FROM entry_links WHERE from_id = ?1",
        turso::params![from],
    )
    .await?;
    for to in targets {
        conn.execute(
            "INSERT OR IGNORE INTO entry_links (from_id, to_id) VALUES (?1, ?2)",
            turso::params![from, to.as_str()],
        )
        .await?;
    }
    Ok(())
}

/// 追加一条全量版本快照(编号 = 现有最大版本 + 1;created_at 取词条
/// mtime,写入时刻由调用方语义决定)。
/// 词条的 cell,按顺序。
async fn load_entry(conn: &Connection, id: uuid::Uuid) -> Result<KnowledgeEntryData> {
    let mut rows = conn
        .query(
            "SELECT id, title, alias, content, ctime, mtime FROM entries \
                 WHERE id = ?1 AND deleted_at IS NULL",
            turso::params![id.to_string()],
        )
        .await?;
    match rows.next().await? {
        Some(row) => {
            let mut entry = entry_from_row(&row)?;
            entry.tags = fetch_tags(conn, &entry.id).await?;
            Ok(entry)
        }
        None => Err(Error::NotFound(id.to_string())),
    }
}

async fn rewrite_cell_links(
    conn: &Connection,
    entry_id: &str,
    cells: &mut [crate::cells::Cell],
    parser: &crate::markdown::Parser,
    old: &str,
    new: &str,
) -> Result<bool> {
    use crate::cells::{CellKind, PlanCell};

    let mut changed = false;
    for cell in cells {
        let content = parser.rewrite_wiki_link_target(&cell.content, old, new);
        if content == cell.content {
            continue;
        }
        if cell.kind == PlanCell::NAME {
            let before = PlanCell::decode(&cell.content)?;
            let after = PlanCell::decode(&content)?;
            PlanCell::encode(&after)?;
            for (before, after) in before.steps.iter().zip(after.steps.iter()) {
                if before.title == after.title {
                    continue;
                }
                if has_artifacts_table(conn).await? {
                    conn.execute(
                        "UPDATE wiki_artifacts SET step_id = ?1 WHERE entry_id = ?2 AND cell_id = ?3 AND step_id = ?4",
                        turso::params![after.title.as_str(), entry_id, cell.id.as_str(), before.title.as_str()],
                    ).await?;
                }
            }
        }
        cell.content = content;
        changed = true;
    }
    Ok(changed)
}

fn read_cell_record(row: &turso::Row) -> Result<crate::cells::Cell> {
    Ok(crate::cells::Cell {
        id: text_col(row, 0)?,
        title: text_col(row, 1)?,
        kind: text_col(row, 2)?,
        content: text_col(row, 3)?,
        position: 0,
        stored: false,
        layout: Default::default(),
    })
}

async fn load_cell_references(
    conn: &Connection,
    id: &str,
) -> Result<Vec<crate::cells::CellReference>> {
    let mut rows = conn
        .query(
            "SELECT e.id, e.title, p.stored, e.deleted_at IS NOT NULL
         FROM wiki_entry_cells p JOIN entries e ON e.id = p.entry_id
         WHERE p.id = ?1 ORDER BY e.deleted_at IS NOT NULL, e.title, e.id",
            turso::params![id],
        )
        .await?;
    let mut references = Vec::new();
    while let Some(row) = rows.next().await? {
        references.push(crate::cells::CellReference {
            entry_id: text_col(&row, 0)?,
            title: text_col(&row, 1)?,
            stored: int_col(&row, 2)? != 0,
            recycled: int_col(&row, 3)? != 0,
        });
    }
    Ok(references)
}

async fn load_cell_record(conn: &Connection, id: &str) -> Result<crate::cells::Cell> {
    let mut rows = conn
        .query(
            "SELECT id, title, kind, content FROM wiki_cell_records WHERE id = ?1",
            turso::params![id],
        )
        .await?;
    let row = rows
        .next()
        .await?
        .ok_or_else(|| Error::NotFound(id.to_owned()))?;
    read_cell_record(&row)
}

async fn load_cells(conn: &Connection, id: &str) -> Result<Vec<crate::cells::Cell>> {
    let mut rows = conn
        .query(
            "SELECT c.id, p.position, c.kind, c.content, p.stored, p.x, p.y, p.width, p.height, p.color, p.z_index, p.collapsed, c.title
             FROM wiki_entry_cells p JOIN wiki_cell_records c ON c.id = p.id WHERE p.entry_id = ?1
             ORDER BY p.position, p.rowid",
            turso::params![id],
        )
        .await?;
    let mut cells = Vec::new();
    while let Some(row) = rows.next().await? {
        cells.push(crate::cells::Cell {
            id: text_col(&row, 0)?,
            position: int_col(&row, 1)?,
            title: text_col(&row, 12)?,
            kind: text_col(&row, 2)?,
            content: text_col(&row, 3)?,
            stored: int_col(&row, 4)? != 0,
            layout: crate::cells::CellLayout {
                x: opt_real_col(&row, 5)?,
                y: opt_real_col(&row, 6)?,
                width: opt_real_col(&row, 7)?,
                height: opt_real_col(&row, 8)?,
                color: text_col(&row, 9)?,
                z_index: int_col(&row, 10)?,
                collapsed: int_col(&row, 11)? != 0,
            },
        });
    }
    Ok(cells)
}

async fn load_edges(conn: &Connection, id: &str) -> Result<Vec<crate::cells::CanvasEdge>> {
    let mut rows = conn
        .query(
            "SELECT id, from_cell_id, from_side, from_end, to_cell_id, to_side, to_end, label, color, style
             FROM wiki_edges WHERE entry_id = ?1
             ORDER BY rowid",
            turso::params![id],
        )
        .await?;
    let mut edges = Vec::new();
    while let Some(row) = rows.next().await? {
        edges.push(crate::cells::CanvasEdge {
            id: text_col(&row, 0)?,
            from_cell_id: text_col(&row, 1)?,
            from_side: text_col(&row, 2)?,
            from_end: text_col(&row, 3)?,
            to_cell_id: text_col(&row, 4)?,
            to_side: text_col(&row, 5)?,
            to_end: text_col(&row, 6)?,
            label: text_col(&row, 7)?,
            color: text_col(&row, 8)?,
            style: text_col(&row, 9)?,
        });
    }
    Ok(edges)
}

async fn replace_edges(
    conn: &Connection,
    id: &str,
    edges: &[crate::cells::CanvasEdge],
) -> Result<()> {
    conn.execute(
        "DELETE FROM wiki_edges WHERE entry_id = ?1",
        turso::params![id],
    )
    .await?;
    for edge in edges {
        conn.execute(
            "INSERT INTO wiki_edges
                (id, entry_id, from_cell_id, from_side, from_end, to_cell_id, to_side, to_end, label, color, style)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            turso::params![
                edge.id.as_str(),
                id,
                edge.from_cell_id.as_str(),
                edge.from_side.as_str(),
                edge.from_end.as_str(),
                edge.to_cell_id.as_str(),
                edge.to_side.as_str(),
                edge.to_end.as_str(),
                edge.label.as_str(),
                edge.color.as_str(),
                edge.style.as_str(),
            ],
        )
        .await?;
    }
    Ok(())
}

async fn prune_dangling_edges(
    conn: &Connection,
    id: &str,
    visible_cell_ids: &HashSet<&str>,
) -> Result<()> {
    let edges = load_edges(conn, id).await?;
    for edge in &edges {
        if !visible_cell_ids.contains(edge.from_cell_id.as_str())
            || !visible_cell_ids.contains(edge.to_cell_id.as_str())
        {
            conn.execute(
                "DELETE FROM wiki_edges WHERE id = ?1 AND entry_id = ?2",
                turso::params![edge.id.as_str(), id],
            )
            .await?;
        }
    }
    Ok(())
}

fn agent_cell_matches(
    body: &crate::cells::AgentBody,
    agent_id: &str,
    agent_path: Option<&str>,
) -> bool {
    if !agent_id.is_empty() && !body.agent_id.is_empty() {
        return body.agent_id == agent_id;
    }
    if body.agent_id.is_empty()
        && let Some(path) = agent_path
        && !path.is_empty()
    {
        return body.agent_path == path;
    }
    false
}

async fn has_artifacts_table(conn: &Connection) -> Result<bool> {
    let mut rows = conn
        .query(
            "SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'wiki_artifacts'",
            (),
        )
        .await?;
    Ok(rows.next().await?.is_some())
}

/// Check artifact anchors in the same transaction as a revision-checked write.
async fn protect_cell_anchors(
    conn: &Connection,
    entry_id: &str,
    cells: &[crate::cells::Cell],
) -> Result<()> {
    use crate::cells::{CellKind, PlanCell};

    let before = load_cells(conn, entry_id).await?;
    let mut removed = std::collections::HashMap::new();
    for old in &before {
        let new = cells.iter().find(|cell| cell.id == old.id);
        if new.is_none_or(|cell| cell.kind != old.kind) {
            removed.insert(old.id.as_str(), None);
        } else if let Some(new) =
            new.filter(|cell| cell.kind == PlanCell::NAME && cell.content != old.content)
        {
            let old_steps = PlanCell::decode(&old.content)?.steps;
            let new_steps = PlanCell::decode(&new.content)?.steps;
            let removed_steps: HashSet<_> = old_steps
                .into_iter()
                .map(|step| step.title)
                .filter(|title| !new_steps.iter().any(|step| &step.title == title))
                .collect();
            if !removed_steps.is_empty() {
                removed.insert(old.id.as_str(), Some(removed_steps));
            }
        }
    }
    if removed.is_empty() {
        return Ok(());
    }
    if has_artifacts_table(conn).await? {
        let mut rows = conn
            .query(
                "SELECT DISTINCT cell_id, step_id FROM wiki_artifacts WHERE entry_id = ?1 AND cell_id IS NOT NULL",
                turso::params![entry_id],
            )
            .await?;
        while let Some(row) = rows.next().await? {
            let cell_id = text_col(&row, 0)?;
            let step: Option<String> = row.get(1)?;
            let invalid = match removed.get(cell_id.as_str()) {
                Some(None) => true,
                Some(Some(titles)) => step.as_ref().is_some_and(|title| titles.contains(title)),
                None => false,
            };
            if invalid {
                drop(rows);
                return Err(Error::CellAnchorInUse { cell_id, step });
            }
        }
        drop(rows);
    }
    Ok(())
}

/// Cut any standalone `wiki-demo` / `wiki-excalidraw` fence or `wiki-attach://`
/// image out of non-stored Markdown cells on write so agent/legacy Markdown
/// edits always materialize real `demo` / `excalidraw` / `image` cells.
async fn split_embedded_cells_in_txn(
    conn: &Connection,
    entry_id: &str,
    cells: Vec<crate::cells::Cell>,
) -> Result<Vec<crate::cells::Cell>> {
    use crate::cells::CellKind as _;

    let needs_split = cells.iter().any(|cell| {
        !cell.stored
            && cell.kind == crate::cells::MdCell::NAME
            && (cell.content.contains("```wiki-demo")
                || cell.content.contains("```wiki-excalidraw")
                || cell.content.contains("](wiki-attach://"))
    });
    if !needs_split {
        return Ok(cells);
    }
    let attachments = load_attachments(conn, entry_id).await?;
    if attachments.is_empty() {
        return Ok(cells);
    }
    let mut flow_out: Vec<crate::cells::CellInput> = Vec::with_capacity(cells.len());
    let mut extra_stored: Vec<crate::cells::CellInput> = Vec::new();
    let mut existing_stored: Vec<crate::cells::CellInput> = Vec::new();
    for cell in &cells {
        if cell.stored {
            existing_stored.push(crate::cells::CellInput {
                id: Some(cell.id.clone()),
                kind: cell.kind.clone(),
                content: cell.content.clone(),
                stored: true,
                layout: cell.layout.clone(),
            });
            continue;
        }
        if cell.kind == crate::cells::MdCell::NAME
            && (cell.content.contains("```wiki-demo")
                || cell.content.contains("```wiki-excalidraw")
                || cell.content.contains("](wiki-attach://"))
        {
            let mut pieces = crate::cells::from_body(entry_id, &cell.content, &attachments);
            if let Some(piece) = pieces
                .iter_mut()
                .find(|piece| piece.kind == crate::cells::MdCell::NAME && !piece.stored)
            {
                piece.id = Some(cell.id.clone());
                piece.layout = cell.layout.clone();
            }
            for piece in pieces {
                if piece.stored {
                    extra_stored.push(piece);
                } else {
                    flow_out.push(piece);
                }
            }
        } else {
            flow_out.push(crate::cells::CellInput {
                id: Some(cell.id.clone()),
                kind: cell.kind.clone(),
                content: cell.content.clone(),
                stored: false,
                layout: cell.layout.clone(),
            });
        }
    }
    let shown_keys: HashSet<(String, String)> = flow_out
        .iter()
        .filter(|cell| cell.kind != crate::cells::MdCell::NAME)
        .map(|cell| (cell.kind.clone(), cell.content.trim().to_string()))
        .collect();
    let mut kept_stored = HashSet::new();
    let mut all = flow_out;
    for stored in existing_stored.into_iter().chain(extra_stored) {
        let key = (stored.kind.clone(), stored.content.trim().to_string());
        if !shown_keys.contains(&key) && kept_stored.insert(key) {
            all.push(stored);
        }
    }
    crate::cells::materialize(&all)
}

async fn replace_cells(conn: &Connection, id: &str, cells: &[crate::cells::Cell]) -> Result<()> {
    conn.execute(
        "DELETE FROM wiki_entry_cells WHERE entry_id = ?1",
        turso::params![id],
    )
    .await?;
    let mut affected_entries = HashSet::new();
    for cell in cells {
        let changed = conn
            .execute(
                "INSERT INTO wiki_cell_records (id, kind, content) VALUES (?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET kind = excluded.kind, content = excluded.content
             WHERE kind <> excluded.kind OR content <> excluded.content",
                turso::params![cell.id.as_str(), cell.kind.as_str(), cell.content.as_str()],
            )
            .await?;
        if changed != 0 {
            let mut rows = conn
                .query(
                    "SELECT entry_id FROM wiki_entry_cells WHERE id = ?1 AND entry_id <> ?2",
                    turso::params![cell.id.as_str(), id],
                )
                .await?;
            while let Some(row) = rows.next().await? {
                affected_entries.insert(text_col(&row, 0)?);
            }
        }
        conn.execute(
            "INSERT INTO wiki_entry_cells (id, entry_id, position, stored, x, y, width, height, color, z_index, collapsed)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            turso::params![
                cell.id.as_str(),
                id,
                cell.position,
                i64::from(cell.stored),
                cell.layout.x,
                cell.layout.y,
                cell.layout.width,
                cell.layout.height,
                cell.layout.color.as_str(),
                cell.layout.z_index,
                i64::from(cell.layout.collapsed),
            ],
        )
        .await?;
    }
    for entry in affected_entries {
        refresh_cell_projection(conn, &entry).await?;
    }
    Ok(())
}

async fn refresh_cell_projection(conn: &Connection, id: &str) -> Result<()> {
    let uuid = uuid::Uuid::parse_str(id).map_err(|_| Error::NotFound(id.to_owned()))?;
    let mut entry = match load_entry(conn, uuid).await {
        Ok(entry) => entry,
        Err(Error::NotFound(_)) => return Ok(()),
        Err(error) => return Err(error),
    };
    entry.content = crate::cells::project(&load_cells(conn, id).await?);
    entry.mtime = unix_now().max(entry.mtime.saturating_add(1));
    update_entry_row(conn, &entry).await?;
    write_derived(conn, &entry).await
}

/// The attachments an entry owns.
async fn load_attachments(
    conn: &Connection,
    id: &str,
) -> Result<Vec<crate::cells::AttachmentInfo>> {
    let mut rows = conn
        .query(
            "SELECT id, mime, filename FROM attachments WHERE entry_id = ?1 ORDER BY created_at, id",
            turso::params![id],
        )
        .await?;
    let mut attachments = Vec::new();
    while let Some(row) = rows.next().await? {
        attachments.push(crate::cells::AttachmentInfo {
            id: text_col(&row, 0)?,
            mime: text_col(&row, 1)?,
            filename: text_col(&row, 2)?,
        });
    }
    Ok(attachments)
}

async fn entry_title(conn: &Connection, id: &str) -> Result<String> {
    let mut rows = conn
        .query(
            "SELECT title FROM entries WHERE id = ?1",
            turso::params![id],
        )
        .await?;
    match rows.next().await? {
        Some(row) => text_col(&row, 0),
        None => Err(Error::NotFound(id.to_string())),
    }
}

/// 正文从 cell 之外被改写后,把 cell 对齐到新正文。没有 cell 的词条(尚未
/// 进入 cell 模式)不动;正文未变(只改标题、别名、标签)也不动。收纳的
/// cell 不属于正文,原样保留。
async fn reconcile_cells(
    conn: &Connection,
    entry: &KnowledgeEntryData,
    protect_anchors: bool,
) -> Result<()> {
    let mut rows = conn
        .query(
            "SELECT content FROM entries WHERE id = ?1",
            turso::params![entry.id.as_str()],
        )
        .await?;
    let stored = match rows.next().await? {
        Some(row) => text_col(&row, 0)?,
        None => return Ok(()),
    };
    if stored == entry.content {
        return Ok(());
    }
    let cells = load_cells(conn, &entry.id).await?;
    if cells.is_empty() {
        return Ok(());
    }
    let attachments = load_attachments(conn, &entry.id).await?;
    let next = crate::cells::rebuild(&cells, &entry.id, &entry.content, &attachments);
    let cells = crate::cells::materialize(&next)?;
    if protect_anchors {
        protect_cell_anchors(conn, &entry.id, &cells).await?;
    }
    let visible_ids: HashSet<&str> = cells
        .iter()
        .filter(|c| !c.stored)
        .map(|c| c.id.as_str())
        .collect();
    replace_cells(conn, &entry.id, &cells).await?;
    prune_dangling_edges(conn, &entry.id, &visible_ids).await
}

/// Entries per WAL checkpoint while a migration runs.
const MIGRATION_BATCH: usize = 256;

/// An entry's attachments become cells. A demo block, or an image on a line
/// of its own, takes its place in the flow of the entry; anything else the
/// entry owns becomes a stored cell, so no attachment is left without a cell.
///
/// Runs at open for every entry that owns an attachment and has no cells yet,
/// which makes it both a one-time move of what exists today and a catch-up
/// for anything written without cells afterwards. Entries that own no
/// attachment are left for their first save, as before.
///
/// One transaction per entry: a few hundred frames each, where the whole
/// library in one transaction is more than the WAL's frame index holds.
async fn migrate_attachment_cells(conn: &Connection) -> Result<()> {
    let mut rows = conn
        .query(
            "SELECT DISTINCT a.entry_id FROM attachments a
             JOIN entries e ON e.id = a.entry_id
             WHERE e.deleted_at IS NULL
               AND NOT EXISTS (SELECT 1 FROM wiki_entry_cells c WHERE c.entry_id = a.entry_id)
             ORDER BY a.entry_id",
            (),
        )
        .await?;
    let mut owners = Vec::new();
    while let Some(row) = rows.next().await? {
        owners.push(text_col(&row, 0)?);
    }
    drop(rows);
    for (at, id) in owners.iter().enumerate() {
        migrate_attachment_cells_of(conn, id).await?;
        if at % MIGRATION_BATCH == MIGRATION_BATCH - 1 {
            checkpoint_wal(conn).await?;
        }
    }
    split_embedded_attachments(conn).await
}

/// Entries that already had cells when attachments became cells were left
/// alone, so a demo block, or an image on a line of its own, can still sit
/// inside a Markdown cell. Cut those out into cells of their kind.
///
/// Like the migration, one transaction per cell, and idempotent: a Markdown
/// cell that holds no such block is not selected again.
async fn split_embedded_attachments(conn: &Connection) -> Result<()> {
    let mut rows = conn
        .query(
            "SELECT p.entry_id, c.id FROM wiki_cell_records c JOIN wiki_entry_cells p ON p.id = c.id
             JOIN entries e ON e.id = p.entry_id
             WHERE e.deleted_at IS NULL AND c.kind = 'md' AND p.stored = 0
               AND (c.content LIKE '%```wiki-demo%' OR c.content LIKE '%```wiki-excalidraw%'
                 OR c.content LIKE '%](wiki-attach://%')
             ORDER BY p.entry_id, p.position",
            (),
        )
        .await?;
    let mut targets = Vec::new();
    while let Some(row) = rows.next().await? {
        targets.push((text_col(&row, 0)?, text_col(&row, 1)?));
    }
    drop(rows);
    for (at, (entry, cell)) in targets.iter().enumerate() {
        split_embedded_attachments_of(conn, entry, cell).await?;
        if at % MIGRATION_BATCH == MIGRATION_BATCH - 1 {
            checkpoint_wal(conn).await?;
        }
    }
    Ok(())
}

/// [`split_embedded_attachments`] for one Markdown cell: the cell's own text
/// is cut by the same rule the whole-body edits use, and the cell keeps its id
/// for the first piece of text that remains.
async fn split_embedded_attachments_of<'a>(
    conn: &'a Connection,
    entry_id: &'a str,
    cell_id: &'a str,
) -> Result<()> {
    run_in_txn(conn, |conn| {
        Box::pin(async move {
            use crate::cells::CellKind as _;

            let cells = load_cells(conn, entry_id).await?;
            let Some(markdown) = cells.iter().find(|cell| cell.id == cell_id) else {
                return Ok(());
            };
            // The cell's own text is cut on its own: the entry's other cells
            // are not part of this text and are kept exactly as they are.
            let attachments = load_attachments(conn, entry_id).await?;
            let mut pieces = crate::cells::from_body(entry_id, &markdown.content, &attachments);
            if let Some(piece) = pieces
                .iter_mut()
                .find(|cell| cell.kind == crate::cells::MdCell::NAME && !cell.stored)
            {
                piece.id = Some(markdown.id.clone());
            }
            // A stored piece is only added when no cell owns that attachment yet.
            let owned = |piece: &crate::cells::CellInput| {
                cells.iter().any(|cell| {
                    cell.kind == piece.kind && cell.content.trim() == piece.content.trim()
                })
            };
            let (cut, stored): (Vec<_>, Vec<_>) =
                pieces.into_iter().partition(|piece| !piece.stored);
            let at = cells
                .iter()
                .position(|cell| cell.id == cell_id)
                .unwrap_or(0);
            let as_input = |cell: &crate::cells::Cell| crate::cells::CellInput {
                id: Some(cell.id.clone()),
                kind: cell.kind.clone(),
                content: cell.content.clone(),
                stored: cell.stored,
                layout: cell.layout.clone(),
            };
            let mut next: Vec<crate::cells::CellInput> = cells[..at].iter().map(as_input).collect();
            next.extend(cut);
            next.extend(cells[at + 1..].iter().map(as_input));
            next.extend(stored.into_iter().filter(|piece| !owned(piece)));
            let next = crate::cells::materialize(&next)?;
            // Nothing to write when the cut changes nothing: the references
            // in the cell are all inline, which is where they belong.
            let same = next.len() == cells.len()
                && next.iter().zip(&cells).all(|(new, old)| {
                    new.kind == old.kind
                        && new.stored == old.stored
                        && new.content.trim() == old.content.trim()
                });
            if same {
                return Ok(());
            }
            let mut rows = conn
                .query(
                    "SELECT id, title, alias, content, ctime, mtime FROM entries WHERE id = ?1",
                    turso::params![entry_id],
                )
                .await?;
            let mut entry = match rows.next().await? {
                Some(row) => entry_from_row(&row)?,
                None => return Ok(()),
            };
            drop(rows);
            entry.content = crate::cells::project(&next);
            replace_cells(conn, entry_id, &next).await?;
            update_entry_row(conn, &entry).await?;
            write_derived(conn, &entry).await?;
            Ok(())
        })
    })
    .await
}

/// [`migrate_attachment_cells`] for one entry. An entry that has cells by the
/// time its turn comes is left alone, so a run that is interrupted resumes
/// where it stopped.
async fn migrate_attachment_cells_of<'a>(conn: &'a Connection, id: &'a str) -> Result<()> {
    run_in_txn(conn, |conn| {
        Box::pin(async move {
            let mut rows = conn
                .query(
                    "SELECT 1 FROM wiki_entry_cells WHERE entry_id = ?1 LIMIT 1",
                    turso::params![id],
                )
                .await?;
            let has_cells = rows.next().await?.is_some();
            drop(rows);
            if has_cells {
                return Ok(());
            }
            let mut rows = conn
                .query(
                    "SELECT id, title, alias, content, ctime, mtime FROM entries WHERE id = ?1",
                    turso::params![id],
                )
                .await?;
            let mut entry = match rows.next().await? {
                Some(row) => entry_from_row(&row)?,
                None => return Ok(()),
            };
            drop(rows);
            let attachments = load_attachments(conn, id).await?;
            let next = crate::cells::from_body(id, &entry.content, &attachments);
            let cells = crate::cells::materialize(&next)?;
            entry.content = crate::cells::project(&cells);
            replace_cells(conn, id, &cells).await?;
            update_entry_row(conn, &entry).await?;
            write_derived(conn, &entry).await?;
            Ok(())
        })
    })
    .await
}

/// Backfill the `entry_links` rows that `wiki://` URIs did not use to
/// produce. Each entry is a transaction of its own and its links are inserted
/// with `OR IGNORE`, so a run that is interrupted resumes where it stopped;
/// the migration is recorded once every entry is done.
async fn migrate_wiki_uri_links(conn: &Connection) -> Result<()> {
    let recorded = {
        let mut rows = conn
            .query(
                "SELECT 1 FROM wiki_schema_migrations WHERE name = 'wiki-uri-links'",
                (),
            )
            .await?;
        let recorded = rows.next().await?.is_some();
        drop(rows);
        recorded
    };
    if recorded {
        return Ok(());
    }
    let mut rows = conn
        .query(
            "SELECT id FROM entries WHERE lower(content) LIKE '%wiki://%'",
            (),
        )
        .await?;
    let mut ids = Vec::new();
    while let Some(row) = rows.next().await? {
        ids.push(text_col(&row, 0)?);
    }
    drop(rows);
    for (at, id) in ids.iter().enumerate() {
        migrate_wiki_uri_links_of(conn, id).await?;
        if at % MIGRATION_BATCH == MIGRATION_BATCH - 1 {
            checkpoint_wal(conn).await?;
        }
    }
    conn.execute(
        "INSERT OR IGNORE INTO wiki_schema_migrations (name) VALUES ('wiki-uri-links')",
        (),
    )
    .await?;
    Ok(())
}

async fn migrate_wiki_uri_links_of<'a>(conn: &'a Connection, id: &'a str) -> Result<()> {
    run_in_txn(conn, |conn| {
        Box::pin(async move {
            let mut rows = conn
                .query(
                    "SELECT content FROM entries WHERE id = ?1",
                    turso::params![id],
                )
                .await?;
            let content = match rows.next().await? {
                Some(row) => text_col(&row, 0)?,
                None => return Ok(()),
            };
            drop(rows);
            for target in resolve_out_links(conn, id, &content).await? {
                conn.execute(
                    "INSERT OR IGNORE INTO entry_links (from_id, to_id) VALUES (?1, ?2)",
                    turso::params![id, target],
                )
                .await?;
            }
            Ok(())
        })
    })
    .await
}

async fn latest_revision(conn: &Connection, id: &str) -> Result<i64> {
    let mut rows = conn
        .query(
            "SELECT COALESCE(MAX(version), 0) FROM entry_versions WHERE entry_id = ?1",
            turso::params![id],
        )
        .await?;
    Ok(match rows.next().await? {
        Some(row) => int_col(&row, 0)?,
        None => 0,
    })
}

#[derive(serde::Serialize, serde::Deserialize)]
struct EntrySnapshot {
    #[serde(flatten)]
    entry: KnowledgeEntryData,
    #[serde(default)]
    cells: Option<Vec<crate::cells::Cell>>,
    #[serde(default)]
    edges: Option<Vec<crate::cells::CanvasEdge>>,
}

async fn load_version(conn: &Connection, id: uuid::Uuid, version: i64) -> Result<EntrySnapshot> {
    let mut rows = conn
        .query(
            "SELECT snapshot FROM entry_versions WHERE entry_id = ?1 AND version = ?2",
            turso::params![id.to_string(), version],
        )
        .await?;
    match rows.next().await? {
        Some(row) => Ok(serde_json::from_str(&text_col(&row, 0)?)?),
        None => Err(Error::NotFound(format!("{id} v{version}"))),
    }
}

async fn snapshot_version(conn: &Connection, entry: &KnowledgeEntryData) -> Result<()> {
    let next = latest_revision(conn, &entry.id).await? + 1;
    let snapshot = EntrySnapshot {
        entry: entry.clone(),
        cells: Some(load_cells(conn, &entry.id).await?),
        edges: Some(load_edges(conn, &entry.id).await?),
    };
    conn.execute(
        "INSERT INTO entry_versions (entry_id, version, snapshot, created_at) \
         VALUES (?1, ?2, ?3, ?4)",
        turso::params![
            entry.id.clone(),
            next,
            serde_json::to_string(&snapshot)?,
            entry.mtime,
        ],
    )
    .await?;
    Ok(())
}

/// 单词条标签(字典序)。
async fn fetch_tags(conn: &Connection, id: &str) -> Result<Vec<String>> {
    let mut rows = conn
        .query(
            "SELECT tag FROM tags WHERE entry_id = ?1 ORDER BY tag",
            turso::params![id.to_string()],
        )
        .await?;
    let mut out = Vec::new();
    while let Some(row) = rows.next().await? {
        out.push(text_col(&row, 0)?);
    }
    Ok(out)
}

/// 批量标签:id -> 标签列表(字典序)。
async fn fetch_tags_batch<'a>(
    conn: &Connection,
    ids: impl Iterator<Item = &'a String>,
) -> Result<HashMap<String, Vec<String>>> {
    let ids: Vec<String> = ids.cloned().collect();
    let mut map: HashMap<String, Vec<String>> = HashMap::new();
    for chunk in ids.chunks(IN_CHUNK) {
        let placeholders = (1..=chunk.len())
            .map(|position| format!("?{position}"))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!("SELECT entry_id, tag FROM tags WHERE entry_id IN ({placeholders})");
        let mut rows = conn
            .query(&sql, turso::params_from_iter(chunk.iter().map(text_value)))
            .await?;
        while let Some(row) = rows.next().await? {
            map.entry(text_col(&row, 0)?)
                .or_default()
                .push(text_col(&row, 1)?);
        }
    }
    for tags in map.values_mut() {
        tags.sort();
    }
    Ok(map)
}

/// 邻接表批量查询:`WHERE {key} IN (...)`,把 `{value}` 按 key 分桶;
/// 邻居须是未删除词条。桶内按 value 排序保证确定性;`key`/`value`
/// 是编译期列名,非用户输入。
async fn fetch_adjacency(
    conn: &Mutex<Connection>,
    ids: &[String],
    key: &str,
    value: &str,
) -> Result<Vec<Vec<String>>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let conn = conn.lock().await;
    let mut buckets: HashMap<String, Vec<String>> = HashMap::new();
    for chunk in ids.chunks(IN_CHUNK) {
        let placeholders = (1..=chunk.len())
            .map(|position| format!("?{position}"))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT l.{key}, l.{value} FROM entry_links l \
             JOIN entries e ON e.id = l.{value} \
             WHERE l.{key} IN ({placeholders}) AND e.deleted_at IS NULL \
             ORDER BY l.{value}"
        );
        let mut rows = conn
            .query(&sql, turso::params_from_iter(chunk.iter().map(text_value)))
            .await?;
        while let Some(row) = rows.next().await? {
            let owner = text_col(&row, 0)?;
            let neighbor = text_col(&row, 1)?;
            buckets.entry(owner).or_default().push(neighbor);
        }
    }
    // get+clone 而非 remove:入参重复 id 时每个位置都要拿到同一桶。
    Ok(ids
        .iter()
        .map(|id| buckets.get(id).cloned().unwrap_or_default())
        .collect())
}

/// LIKE 模式转义:`\`、`%`、`_` 前加反斜杠(SQL 里配 `ESCAPE '\'`)。
fn like_escape(term: &str) -> String {
    let mut out = String::with_capacity(term.len());
    for ch in term.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

// ─────────────────────── 行解析(手写;turso 无 FromRow) ───────────────────────

fn text_col(row: &turso::Row, idx: usize) -> Result<String> {
    match row.get_value(idx)? {
        Value::Text(s) => Ok(s),
        other => Err(Error::CorruptRow(format!(
            "expected TEXT at column {idx}, got {other:?}"
        ))),
    }
}

fn int_col(row: &turso::Row, idx: usize) -> Result<i64> {
    match row.get_value(idx)? {
        Value::Integer(v) => Ok(v),
        other => Err(Error::CorruptRow(format!(
            "expected INTEGER at column {idx}, got {other:?}"
        ))),
    }
}

fn real_col(row: &turso::Row, idx: usize) -> Result<f64> {
    match row.get_value(idx)? {
        Value::Real(v) => Ok(v),
        other => Err(Error::CorruptRow(format!(
            "expected REAL at column {idx}, got {other:?}"
        ))),
    }
}

fn opt_real_col(row: &turso::Row, idx: usize) -> Result<Option<f64>> {
    match row.get_value(idx)? {
        Value::Null => Ok(None),
        Value::Real(v) => Ok(Some(v)),
        Value::Integer(v) => Ok(Some(v as f64)),
        other => Err(Error::CorruptRow(format!(
            "expected REAL or NULL at column {idx}, got {other:?}"
        ))),
    }
}

fn entry_from_row(row: &turso::Row) -> Result<KnowledgeEntryData> {
    Ok(KnowledgeEntryData {
        alias: serde_json::from_str(&text_col(row, 2)?)?,
        id: text_col(row, 0)?,
        title: text_col(row, 1)?,
        tags: Vec::new(), // 标签在独立表,由调用方 fetch_tags(_batch) 填充
        content: text_col(row, 3)?,
        ctime: int_col(row, 4)?,
        mtime: int_col(row, 5)?,
    })
}

// ─────────────────────── 事务(kms 同款显式 BEGIN/COMMIT) ───────────────────────

/// 事务体:借用连接的 boxed future。`async_trait` 展开会让闭包上下文
/// 高阶化,普通 `FnOnce(&Connection) -> Fut` 过不了生命周期检查,
/// 钉死具体 `'a` 后闭包推断恢复正常。
type TxnBody<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

/// 单事务执行 `body`:成功 COMMIT;失败尽力 ROLLBACK 后回传原错误。
async fn run_in_txn<'a, T>(
    conn: &'a Connection,
    body: impl FnOnce(&'a Connection) -> TxnBody<'a, T>,
) -> Result<T> {
    conn.execute("BEGIN", ()).await?;
    match body(conn).await {
        Ok(value) => {
            conn.execute("COMMIT", ()).await?;
            Ok(value)
        }
        Err(error) => {
            let _ = conn.execute("ROLLBACK", ()).await;
            Err(error)
        }
    }
}

// ─────────────── params_from_iter 的命名转换(闭包在 async_trait 下
// 会触发 HRTB 报错,命名函数对生命周期多态) ───────────────

fn uuid_value(id: &uuid::Uuid) -> Value {
    Value::Text(id.to_string())
}

fn text_value(text: &String) -> Value {
    Value::Text(text.clone())
}

// ───────────────────── torn-WAL 恢复(与 kms 相同的私有副本) ─────────────────────
//
// wiki 刻意不依赖 kms/agentik-core,~50 行帮助函数按 workspace 惯例复制。

/// 线上观察到的真实错误形状:
/// "…I/O error: short read on WAL frame at offset 1751032: expected 4096
/// bytes, got 0"。磁盘满/权限拒绝不得命中。
fn is_torn_wal_error(msg: &str) -> bool {
    msg.contains("short read on WAL frame")
}

/// 把 `db_path` 旁实际存在的 `-wal`/`-shm`/`-twal`/`-tshm` 边车改名成
/// `<边车>.corrupt-<unix-ts>`,让重试从最后一次 checkpoint 的主文件开始,
/// 而不是永远打不开。
fn quarantine_wal_sidecars(db_path: &Path) {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    for suffix in ["-wal", "-shm", "-twal", "-tshm"] {
        let sidecar = append_suffix(db_path, suffix);
        if !sidecar.is_file() {
            continue;
        }
        let target = append_suffix(&sidecar, &format!(".corrupt-{ts}"));
        match std::fs::rename(&sidecar, &target) {
            Ok(()) => tracing::warn!(
                from = %sidecar.display(),
                to = %target.display(),
                "quarantined torn WAL sidecar"
            ),
            Err(e) => tracing::warn!(
                from = %sidecar.display(),
                to = %target.display(),
                error = %e,
                "failed to quarantine torn WAL sidecar (continuing)"
            ),
        }
    }
}

/// 把 `suffix` 字面追加到 `p` 后,不动已有扩展名。(`Path::with_extension`
/// 会*替换*扩展名,把 `wiki.db` 变成 `wiki-wal`,不是想要的。)
fn append_suffix(p: &Path, suffix: &str) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

/// Check live documents, recycle-bin documents and all retained snapshots in the deletion transaction.
async fn ensure_attachment_unused(
    conn: &Connection,
    owner: &str,
    attachment: &str,
    excluding: Option<&str>,
) -> Result<()> {
    let mut rows = conn
        .query("SELECT id, title, content FROM entries", ())
        .await?;
    while let Some(row) = rows.next().await? {
        let source = text_col(&row, 0)?;
        if excluding == Some(source.as_str()) {
            continue;
        }
        if crate::attachments::references(&text_col(&row, 2)?, &source, owner, attachment) {
            return Err(Error::AttachmentInUse(format!(
                "词条「{}」({source})",
                text_col(&row, 1)?
            )));
        }
    }
    // A cell that owns the attachment keeps it in use, stored or shown.
    let mut rows = conn
        .query("SELECT id, content FROM wiki_cell_records", ())
        .await?;
    let mut owned_cells = Vec::new();
    while let Some(row) = rows.next().await? {
        if crate::attachments::references(&text_col(&row, 1)?, owner, owner, attachment) {
            if excluding.is_some() {
                let cell_id = text_col(&row, 0)?;
                let mut placements = conn
                    .query(
                        "SELECT 1 FROM wiki_entry_cells WHERE id = ?1 AND entry_id <> ?2",
                        turso::params![cell_id.as_str(), owner],
                    )
                    .await?;
                if placements.next().await?.is_none() {
                    owned_cells.push(cell_id);
                    continue;
                }
            }
            return Err(Error::AttachmentInUse(format!(
                "词条「{}」({owner}) 的 cell",
                entry_title(conn, owner).await?
            )));
        }
    }
    drop(rows);
    for id in owned_cells {
        conn.execute(
            "DELETE FROM wiki_cell_records WHERE id = ?1",
            turso::params![id],
        )
        .await?;
    }
    let mut rows = conn
        .query("SELECT entry_id, version, snapshot FROM entry_versions", ())
        .await?;
    while let Some(row) = rows.next().await? {
        let source = text_col(&row, 0)?;
        if excluding == Some(source.as_str()) {
            continue;
        }
        let snapshot: KnowledgeEntryData = serde_json::from_str(&text_col(&row, 2)?)?;
        if crate::attachments::references(&snapshot.content, &source, owner, attachment) {
            return Err(Error::AttachmentInUse(format!(
                "词条「{}」({source}) 历史版本 {}",
                snapshot.title,
                row.get::<i64>(1)?
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// std-only 版的 `tempfile::tempdir()`:在 `std::env::temp_dir()` 下建
    /// 唯一子目录。
    fn fresh_tmpdir(label: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "wiki-storage-test-{label}-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn is_torn_wal_error_matches_known_phrase() {
        let msg = "open database: I/O error: short read on WAL frame at offset 1751032: expected 4096 bytes, got 0";
        assert!(is_torn_wal_error(msg));
    }

    #[test]
    fn is_torn_wal_error_rejects_unrelated_io() {
        for msg in [
            "open database: I/O error: disk full",
            "open database: permission denied",
            "open database: database is locked",
        ] {
            assert!(!is_torn_wal_error(msg), "false positive on: {msg}");
        }
    }

    #[test]
    fn quarantine_renames_present_sidecars_only() {
        let tmp = fresh_tmpdir("quarantine_renames_present_sidecars_only");
        let db = tmp.join("wiki.db");
        std::fs::write(&db, b"main-db-bytes").unwrap();
        std::fs::write(append_suffix(&db, "-tshm"), b"shm").unwrap();
        std::fs::write(append_suffix(&db, "-wal"), b"wal").unwrap();

        quarantine_wal_sidecars(&db);

        assert!(db.exists());
        assert_eq!(std::fs::read(&db).unwrap(), b"main-db-bytes");
        assert!(!append_suffix(&db, "-tshm").exists());
        assert!(!append_suffix(&db, "-wal").exists());
        let mut found_tshm = false;
        let mut found_wal = false;
        for entry in std::fs::read_dir(&tmp).unwrap() {
            let name = entry.unwrap().file_name();
            let s = name.to_string_lossy();
            if s.starts_with("wiki.db-tshm.corrupt-") {
                found_tshm = true;
            }
            if s.starts_with("wiki.db-wal.corrupt-") {
                found_wal = true;
            }
        }
        assert!(found_tshm, "expected -tshm.corrupt-* quarantine file");
        assert!(found_wal, "expected -wal.corrupt-* quarantine file");
        std::fs::remove_dir_all(&tmp).ok();
    }

    #[test]
    fn quarantine_is_noop_when_no_sidecars() {
        let tmp = fresh_tmpdir("quarantine_is_noop_when_no_sidecars");
        let db = tmp.join("wiki.db");
        std::fs::write(&db, b"only-main").unwrap();

        quarantine_wal_sidecars(&db);
        assert!(db.exists());
        assert_eq!(std::fs::read(&db).unwrap(), b"only-main");
        std::fs::remove_dir_all(&tmp).ok();
    }

    #[test]
    fn like_escape_covers_wildcards() {
        assert_eq!(like_escape("50%_off\\x"), r"50\%\_off\\x");
    }
}
