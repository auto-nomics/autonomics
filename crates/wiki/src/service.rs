//! Wiki 服务:tokio worker 模式(与 model_actor 的 worker/handle
//! 同款)。
//!
//! [`start`] 起一个 worker 任务串行消费 [`WikiCommand`];调用方持
//! [`WikiHandle`](可 Clone)发送命令并等待 oneshot 回执。最后一个句柄
//! drop 后控制通道关闭,worker 处理完当前命令即退出。存储访问由此全部
//! 经单一循环串行化 —— `dyn WikiStorage` 与具体后端走同一条路径。

use std::collections::HashMap;
use std::sync::Arc;

use tokio::sync::{broadcast, mpsc, oneshot};

use crate::cells::{
    CanvasEdge, CanvasEdgeInput, CanvasPatch, Cell, CellBodyEdit, CellInput, CellReference,
};
use crate::error::{Error, Result};
use crate::storage::types::{
    AttachmentMeta, EntryVersionSummary, KnowledgeEntryData, ListEntrySummary, ListFilter,
    RecycleItem, SearchFilter, SearchHit, WikiStorage,
};
use crate::types::{RewrittenLinkSource, UpdateMetaOutcome};

/// External ACP session reader plugged into the wiki worker at startup.
///
/// Kept as a narrow trait so `wiki` does not depend on `acp`; the gateway
/// wires `AcpManager` into [`WikiHandle::set_acp_source`] once initialized.
pub type AcpSnapshotFuture<'a> =
    std::pin::Pin<Box<dyn std::future::Future<Output = Option<crate::cells::AcpBody>> + Send + 'a>>;

pub trait AcpCellSource: Send + Sync {
    fn snapshot<'a>(&'a self, session_id: &'a str) -> AcpSnapshotFuture<'a>;
}

/// 供 Agent 编辑的词条、cell、画布边和修订号。
pub struct CellDocument {
    pub entry: KnowledgeEntryData,
    pub cells: Vec<Cell>,
    pub edges: Vec<CanvasEdge>,
    pub revision: i64,
}

/// worker 从控制通道消费的命令。每条命令携带 oneshot 回执。
pub enum WikiCommand {
    CreateEntry {
        entry: KnowledgeEntryData,
        cells: Vec<CellInput>,
        reply: oneshot::Sender<Result<()>>,
    },
    DeleteEntry {
        id: uuid::Uuid,
        reply: oneshot::Sender<Result<()>>,
    },
    RestoreEntry {
        id: uuid::Uuid,
        reply: oneshot::Sender<Result<()>>,
    },
    PurgeEntry {
        id: uuid::Uuid,
        reply: oneshot::Sender<Result<()>>,
    },
    ListDeleted {
        reply: oneshot::Sender<Result<Vec<RecycleItem>>>,
    },
    GetEntry {
        id: uuid::Uuid,
        reply: oneshot::Sender<Result<KnowledgeEntryData>>,
    },
    FindByTitle {
        title: String,
        reply: oneshot::Sender<Result<Option<KnowledgeEntryData>>>,
    },
    GetEntryBatch {
        ids: Vec<uuid::Uuid>,
        reply: oneshot::Sender<Result<Vec<KnowledgeEntryData>>>,
    },
    ListEntries {
        filter: ListFilter,
        reply: oneshot::Sender<Result<Vec<ListEntrySummary>>>,
    },
    UpdateEntry {
        entry: KnowledgeEntryData,
        reply: oneshot::Sender<Result<()>>,
    },
    UpdateEntryBatch {
        entries: Vec<KnowledgeEntryData>,
        reply: oneshot::Sender<Result<()>>,
    },
    RewriteEntryLinks {
        ids: Vec<uuid::Uuid>,
        old: String,
        new: String,
        reply: oneshot::Sender<Result<Vec<RewrittenLinkSource>>>,
    },
    SearchCells {
        query: String,
        limit: usize,
        offset: usize,
        reply: oneshot::Sender<Result<Vec<Cell>>>,
    },
    GetCell {
        id: String,
        reply: oneshot::Sender<Result<Cell>>,
    },
    CellReferences {
        id: String,
        reply: oneshot::Sender<Result<Vec<CellReference>>>,
    },
    EditCellBody {
        id: String,
        edit: CellBodyEdit,
        reply: oneshot::Sender<Result<Cell>>,
    },
    RenameCell {
        id: String,
        title: String,
        reply: oneshot::Sender<Result<Cell>>,
    },
    ReferenceCell {
        entry: uuid::Uuid,
        id: String,
        reply: oneshot::Sender<Result<()>>,
    },
    ListCells {
        id: uuid::Uuid,
        reply: oneshot::Sender<Result<Vec<crate::cells::Cell>>>,
    },
    ListEdges {
        id: uuid::Uuid,
        reply: oneshot::Sender<Result<Vec<CanvasEdge>>>,
    },
    GetCellDocument {
        id: uuid::Uuid,
        reply: oneshot::Sender<Result<CellDocument>>,
    },
    /// 整篇替换词条的 cell（及可选的画布边），拒绝过期的 mtime 或修订号。
    SetCells {
        id: uuid::Uuid,
        cells: Vec<crate::cells::CellInput>,
        edges: Option<Vec<CanvasEdgeInput>>,
        expected_mtime: Option<i64>,
        expected_revision: Option<i64>,
        reply: oneshot::Sender<Result<KnowledgeEntryData>>,
    },
    /// 轻量增量更新画布布局与连线批注，不重写正文投影与版本快照。
    PatchCanvas {
        id: uuid::Uuid,
        expected_mtime: Option<i64>,
        patch: CanvasPatch,
        reply: oneshot::Sender<Result<(i64, Vec<CanvasEdge>)>>,
    },
    ListVersions {
        id: uuid::Uuid,
        reply: oneshot::Sender<Result<Vec<EntryVersionSummary>>>,
    },
    GetVersion {
        id: uuid::Uuid,
        version: i64,
        reply: oneshot::Sender<Result<KnowledgeEntryData>>,
    },
    RestoreVersion {
        id: uuid::Uuid,
        version: i64,
        reply: oneshot::Sender<Result<()>>,
    },
    GetInLinksBatch {
        ids: Vec<String>,
        reply: oneshot::Sender<Result<Vec<Vec<String>>>>,
    },
    GetOutLinksBatch {
        ids: Vec<String>,
        reply: oneshot::Sender<Result<Vec<Vec<String>>>>,
    },
    GetCitations {
        id: String,
        reply: oneshot::Sender<Result<Vec<String>>>,
    },
    GetCitingEntries {
        citekey: String,
        reply: oneshot::Sender<Result<Vec<String>>>,
    },
    GetMentions {
        id: String,
        reply: oneshot::Sender<Result<Vec<String>>>,
    },
    /// BM25 全文检索(中英文混合分词),按相关性降序。
    Search {
        query: String,
        limit: usize,
        reply: oneshot::Sender<Result<Vec<SearchHit>>>,
    },
    /// BM25 检索 + 过滤器(标签 AND / mtime 时间窗)。
    SearchFiltered {
        query: String,
        limit: usize,
        filter: SearchFilter,
        reply: oneshot::Sender<Result<Vec<SearchHit>>>,
    },
    AttachImage {
        entry_id: uuid::Uuid,
        filename: String,
        data: Vec<u8>,
        reply: oneshot::Sender<Result<AttachmentMeta>>,
    },
    AttachDemo {
        entry_id: uuid::Uuid,
        filename: String,
        source: String,
        previous_id: Option<uuid::Uuid>,
        reply: oneshot::Sender<Result<AttachmentMeta>>,
    },
    AttachExcalidraw {
        entry_id: uuid::Uuid,
        filename: String,
        source: String,
        previous_id: Option<uuid::Uuid>,
        reply: oneshot::Sender<Result<AttachmentMeta>>,
    },
    ListAttachments {
        entry_id: uuid::Uuid,
        reply: oneshot::Sender<Result<Vec<AttachmentMeta>>>,
    },
    GetAttachment {
        entry_id: uuid::Uuid,
        attachment_id: uuid::Uuid,
        reply: oneshot::Sender<Result<(AttachmentMeta, Vec<u8>)>>,
    },
    DetachAttachment {
        entry_id: uuid::Uuid,
        attachment_id: uuid::Uuid,
        reply: oneshot::Sender<Result<()>>,
    },
    /// Refresh handle path and synced plain-text transcript for every `agent`
    /// cell referencing `agent_id` across live entries.
    SyncAgentCells {
        agent_id: uuid::Uuid,
        agent_path: Option<String>,
        reply: oneshot::Sender<Result<Vec<String>>>,
    },
    /// Install (or replace) the external ACP session reader on the worker.
    SetAcpSource { source: Arc<dyn AcpCellSource> },
    /// Refresh title, harness and plain-text transcript for every `acp` cell
    /// referencing `session_id` across live entries.
    SyncAcpCells {
        session_id: String,
        reply: oneshot::Sender<Result<Vec<String>>>,
    },
}

/// 一次**已提交**的 wiki 写入。worker 在存储事务成功之后、回执之前
/// 发布到变更广播;失败命令不发布。只带词条 id 不带正文 —— 订阅方
/// (网关 SSE → GUI)据此让缓存失效并重拉,事件体与正文大小无关。
/// 改名会连带改写引用方正文,经 `Updated` 的 id 列表一次性带出。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WikiChange {
    Created { ids: Vec<String> },
    Updated { ids: Vec<String> },
    Deleted { ids: Vec<String> },
    Restored { ids: Vec<String> },
    Purged { ids: Vec<String> },
    AttachmentChanged { id: String },
}

/// 启动 wiki worker 并返回其控制句柄。须在 tokio runtime 上下文调用
/// (内部 `tokio::spawn`)。容量 128:命令突发
/// 时进缓冲,不把调用方顶出局。
pub fn start<T: WikiStorage + ?Sized + 'static>(store: Arc<T>) -> WikiHandle {
    start_inner(store, None)
}

/// Start the wiki worker with access to `agent.db` so `agent` cells can hydrate
/// and sync their user/assistant plain-text transcript for wiki search.
pub fn start_with_agent_storage<T: WikiStorage + ?Sized + 'static>(
    store: Arc<T>,
    agent_storage: Arc<dyn agentik_core::storage::AgentStorage>,
) -> WikiHandle {
    start_inner(store, Some(agent_storage))
}

fn start_inner<T: WikiStorage + ?Sized + 'static>(
    store: Arc<T>,
    agent_storage: Option<Arc<dyn agentik_core::storage::AgentStorage>>,
) -> WikiHandle {
    let (tx, rx) = mpsc::channel::<WikiCommand>(128);
    // 无订阅者时 send 只是返回 Err,零成本。
    let (changes, _) = broadcast::channel::<WikiChange>(64);
    let worker = WikiWorker::new(store, rx, changes.clone(), agent_storage);
    tokio::spawn(worker.run());
    WikiHandle {
        tx,
        changes,
        artifact_store: None,
    }
}

/// The name of a command, for the log: when the worker stops answering, the
/// last "begin" without a "done" says which command it is inside.
impl WikiCommand {
    pub fn kind(&self) -> &'static str {
        match self {
            WikiCommand::CreateEntry { .. } => "CreateEntry",
            WikiCommand::DeleteEntry { .. } => "DeleteEntry",
            WikiCommand::RestoreEntry { .. } => "RestoreEntry",
            WikiCommand::PurgeEntry { .. } => "PurgeEntry",
            WikiCommand::ListDeleted { .. } => "ListDeleted",
            WikiCommand::GetEntry { .. } => "GetEntry",
            WikiCommand::FindByTitle { .. } => "FindByTitle",
            WikiCommand::GetEntryBatch { .. } => "GetEntryBatch",
            WikiCommand::ListEntries { .. } => "ListEntries",
            WikiCommand::UpdateEntry { .. } => "UpdateEntry",
            WikiCommand::UpdateEntryBatch { .. } => "UpdateEntryBatch",
            WikiCommand::RewriteEntryLinks { .. } => "RewriteEntryLinks",
            WikiCommand::SearchCells { .. } => "SearchCells",
            WikiCommand::GetCell { .. } => "GetCell",
            WikiCommand::CellReferences { .. } => "CellReferences",
            WikiCommand::EditCellBody { .. } => "EditCellBody",
            WikiCommand::RenameCell { .. } => "RenameCell",
            WikiCommand::ReferenceCell { .. } => "ReferenceCell",
            WikiCommand::ListCells { .. } => "ListCells",
            WikiCommand::ListEdges { .. } => "ListEdges",
            WikiCommand::GetCellDocument { .. } => "GetCellDocument",
            WikiCommand::SetCells { .. } => "SetCells",
            WikiCommand::PatchCanvas { .. } => "PatchCanvas",
            WikiCommand::ListVersions { .. } => "ListVersions",
            WikiCommand::GetVersion { .. } => "GetVersion",
            WikiCommand::RestoreVersion { .. } => "RestoreVersion",
            WikiCommand::GetInLinksBatch { .. } => "GetInLinksBatch",
            WikiCommand::GetOutLinksBatch { .. } => "GetOutLinksBatch",
            WikiCommand::GetCitations { .. } => "GetCitations",
            WikiCommand::GetCitingEntries { .. } => "GetCitingEntries",
            WikiCommand::GetMentions { .. } => "GetMentions",
            WikiCommand::Search { .. } => "Search",
            WikiCommand::SearchFiltered { .. } => "SearchFiltered",
            WikiCommand::AttachImage { .. } => "AttachImage",
            WikiCommand::AttachDemo { .. } => "AttachDemo",
            WikiCommand::AttachExcalidraw { .. } => "AttachExcalidraw",
            WikiCommand::ListAttachments { .. } => "ListAttachments",
            WikiCommand::GetAttachment { .. } => "GetAttachment",
            WikiCommand::DetachAttachment { .. } => "DetachAttachment",
            WikiCommand::SyncAgentCells { .. } => "SyncAgentCells",
            WikiCommand::SetAcpSource { .. } => "SetAcpSource",
            WikiCommand::SyncAcpCells { .. } => "SyncAcpCells",
        }
    }
}

/// wiki worker:持有存储与命令接收端,逐条串行处理。
pub struct WikiWorker<T: WikiStorage + ?Sized> {
    store: Arc<T>,
    rx: mpsc::Receiver<WikiCommand>,
    changes: broadcast::Sender<WikiChange>,
    agent_storage: Option<Arc<dyn agentik_core::storage::AgentStorage>>,
    acp_source: Option<Arc<dyn AcpCellSource>>,
}

impl<T: WikiStorage + ?Sized> WikiWorker<T> {
    async fn save_demo(
        &self,
        entry_id: uuid::Uuid,
        filename: String,
        source: String,
        previous_id: Option<uuid::Uuid>,
    ) -> Result<AttachmentMeta> {
        if let Some(previous_id) = previous_id {
            let previous = previous_id.to_string();
            let attachments = self.store.list_attachments(entry_id).await?;
            if !attachments
                .iter()
                .any(|meta| meta.id == previous && meta.mime == crate::attachments::DEMO_MIME)
            {
                return Err(crate::storage::error::Error::NotFound(previous).into());
            }
        }
        Ok(self.store.attach_demo(entry_id, filename, source).await?)
    }

    async fn save_excalidraw(
        &self,
        entry_id: uuid::Uuid,
        filename: String,
        source: String,
        previous_id: Option<uuid::Uuid>,
    ) -> Result<AttachmentMeta> {
        if let Some(previous_id) = previous_id {
            let previous = previous_id.to_string();
            let attachments = self.store.list_attachments(entry_id).await?;
            if !attachments
                .iter()
                .any(|meta| meta.id == previous && meta.mime == crate::attachments::EXCALIDRAW_MIME)
            {
                return Err(crate::storage::error::Error::NotFound(previous).into());
            }
        }
        Ok(self
            .store
            .attach_excalidraw(entry_id, filename, source)
            .await?)
    }

    pub fn new(
        store: Arc<T>,
        rx: mpsc::Receiver<WikiCommand>,
        changes: broadcast::Sender<WikiChange>,
        agent_storage: Option<Arc<dyn agentik_core::storage::AgentStorage>>,
    ) -> Self {
        Self {
            store,
            rx,
            changes,
            agent_storage,
            acp_source: None,
        }
    }

    /// Resolve a referenced agent's current path and user/assistant plain-text
    /// transcript from `agent.db`. Returns `None` when the agent does not exist.
    async fn fetch_agent_snapshot(
        storage: &dyn agentik_core::storage::AgentStorage,
        agent_id: Option<uuid::Uuid>,
        agent_path: Option<&str>,
    ) -> Option<(uuid::Uuid, String, String)> {
        let record = if let Some(id) = agent_id {
            match storage.get_agent(id).await {
                Ok(Some(rec)) => Some(rec),
                Ok(None) => None,
                Err(error) => {
                    tracing::warn!(%id, %error, "wiki agent cell: failed to read agent record");
                    None
                }
            }
        } else if let Some(path) = agent_path.filter(|p| !p.trim().is_empty()) {
            match storage.get_agent_by_name(path.trim()).await {
                Ok(rec) => rec,
                Err(error) => {
                    tracing::warn!(path, %error, "wiki agent cell: failed to look up agent by path");
                    None
                }
            }
        } else {
            None
        }?;

        let bound_id = storage.agent_context_id(record.id).await.ok().flatten();
        let sessions = storage
            .list_session_records(record.id)
            .await
            .unwrap_or_default();
        let context_id = agentik_core::storage::select_agent_context_record(bound_id, sessions)
            .ok()
            .flatten()
            .map(|session| session.session_id)
            .or(bound_id);

        let transcript = if let Some(session_id) = context_id {
            match storage.get_transcript_messages(session_id).await {
                Ok(messages) => crate::cells::extract_agent_transcript(&messages),
                Err(error) => {
                    tracing::warn!(
                        agent_id = %record.id,
                        %session_id,
                        %error,
                        "wiki agent cell: failed to read transcript messages"
                    );
                    String::new()
                }
            }
        } else {
            String::new()
        };

        Some((record.id, record.name, transcript))
    }

    /// Populate handle metadata and synced plain-text transcript on any `agent`
    /// cells before saving them to `wiki.db`.
    async fn hydrate_agent_cells(&self, entry_id: Option<uuid::Uuid>, cells: &mut [CellInput]) {
        use crate::cells::{AgentCell, CellKind};

        let Some(storage) = self.agent_storage.as_deref() else {
            return;
        };
        if !cells.iter().any(|cell| cell.kind == AgentCell::NAME) {
            return;
        }
        let existing_cells = match entry_id {
            Some(id) => self.store.list_cells(id).await.unwrap_or_default(),
            None => Vec::new(),
        };

        for cell in cells.iter_mut().filter(|c| c.kind == AgentCell::NAME) {
            let Ok(mut body) = AgentCell::decode(&cell.content) else {
                continue;
            };
            if body.is_empty() {
                continue;
            }
            let parsed_id = uuid::Uuid::parse_str(body.agent_id.trim()).ok();
            let path = (!body.agent_path.trim().is_empty()).then_some(body.agent_path.as_str());
            if let Some((id, current_path, transcript)) =
                Self::fetch_agent_snapshot(storage, parsed_id, path).await
            {
                body.agent_id = id.to_string();
                body.agent_path = current_path;
                body.transcript = transcript;
                if let Ok(encoded) = AgentCell::encode(&body) {
                    cell.content = encoded;
                }
            } else if body.transcript.is_empty()
                && let Some(cell_id) = cell.id.as_deref()
                && let Some(prev) = existing_cells
                    .iter()
                    .find(|old| old.id == cell_id && old.kind == AgentCell::NAME)
                && let Ok(prev_body) = AgentCell::decode(&prev.content)
                && prev_body.agent_id == body.agent_id
                && !prev_body.transcript.is_empty()
            {
                body.transcript = prev_body.transcript;
                if let Ok(encoded) = AgentCell::encode(&body) {
                    cell.content = encoded;
                }
            }
        }
    }

    /// Populate metadata and synced plain-text transcript on any `acp` cells
    /// before saving them to `wiki.db`.
    async fn hydrate_acp_cells(&self, entry_id: Option<uuid::Uuid>, cells: &mut [CellInput]) {
        use crate::cells::{AcpCell, CellKind};

        let Some(source) = self.acp_source.as_deref() else {
            return;
        };
        if !cells.iter().any(|cell| cell.kind == AcpCell::NAME) {
            return;
        }
        let existing_cells = match entry_id {
            Some(id) => self.store.list_cells(id).await.unwrap_or_default(),
            None => Vec::new(),
        };

        for cell in cells.iter_mut().filter(|c| c.kind == AcpCell::NAME) {
            let Ok(mut body) = AcpCell::decode(&cell.content) else {
                continue;
            };
            if body.is_empty() {
                continue;
            }
            if let Some(snapshot) = source.snapshot(&body.session_id).await {
                if let Ok(encoded) = AcpCell::encode(&snapshot) {
                    cell.content = encoded;
                }
            } else if body.transcript.is_empty()
                && let Some(cell_id) = cell.id.as_deref()
                && let Some(prev) = existing_cells
                    .iter()
                    .find(|old| old.id == cell_id && old.kind == AcpCell::NAME)
                && let Ok(prev_body) = AcpCell::decode(&prev.content)
                && prev_body.session_id == body.session_id
                && !prev_body.transcript.is_empty()
            {
                body.transcript = prev_body.transcript;
                if let Ok(encoded) = AcpCell::encode(&body) {
                    cell.content = encoded;
                }
            }
        }
    }

    async fn edit_standalone_cell(&self, id: &str, edit: CellBodyEdit) -> Result<Cell> {
        use crate::storage::error::Error::InvalidCellBody;

        let content = crate::cells::encode_json(&edit.kind, &edit.body)
            .ok_or_else(|| InvalidCellBody(edit.kind.clone()))?
            .map_err(|error| InvalidCellBody(error.to_string()))?;
        let mut cells = [CellInput {
            id: Some(id.to_owned()),
            kind: edit.kind.clone(),
            content,
            stored: false,
            layout: Default::default(),
        }];
        let owner = if matches!(edit.kind.as_str(), "agent" | "acp") {
            self.store
                .cell_references(id)
                .await?
                .into_iter()
                .find(|reference| !reference.recycled)
                .and_then(|reference| uuid::Uuid::parse_str(&reference.entry_id).ok())
        } else {
            None
        };
        self.hydrate_agent_cells(owner, &mut cells).await;
        self.hydrate_acp_cells(owner, &mut cells).await;
        self.hydrate_excalidraw_cells(None, &mut cells).await;
        let [cell] = cells;
        Ok(self
            .store
            .edit_cell_body(id, edit.kind, edit.expected_body, cell.content)
            .await?)
    }

    /// 发布已提交的变更。订阅者掉队(`send` 报错)只影响该订阅方,
    /// 不回压写入方。
    fn notify(&self, change: WikiChange) {
        let _ = self.changes.send(change);
    }

    /// 控制循环:一次一条命令,存储访问严格串行。最后一个句柄 drop、
    /// Populate the searchable `text` summary line on `excalidraw` cells from
    /// their stored `.excalidraw` JSON attachment so BM25 indexes drawing labels
    /// regardless of whether the cell was written via the GUI, REST, or tools.
    async fn hydrate_excalidraw_cells(
        &self,
        entry_id: Option<uuid::Uuid>,
        cells: &mut [CellInput],
    ) {
        use crate::cells::{CellKind, ExcalidrawCell};

        for cell in cells.iter_mut().filter(|c| c.kind == ExcalidrawCell::NAME) {
            let Ok(body) = ExcalidrawCell::decode(&cell.content) else {
                continue;
            };
            if body.attachment_id.trim().is_empty() {
                continue;
            }
            let Ok(attachment_id) = uuid::Uuid::parse_str(&body.attachment_id) else {
                continue;
            };
            let Some(owner_id) = uuid::Uuid::parse_str(&body.entry_id).ok().or(entry_id) else {
                continue;
            };
            let Ok((meta, bytes)) = self.store.get_attachment(owner_id, attachment_id).await else {
                continue;
            };
            if meta.mime != crate::attachments::EXCALIDRAW_MIME {
                continue;
            }
            let Ok(source) = String::from_utf8(bytes) else {
                continue;
            };
            let text = crate::attachments::extract_excalidraw_text(&source);
            cell.content = crate::attachments::excalidraw_markdown_ref(
                &body.entry_id,
                &body.attachment_id,
                &body.filename,
                &text,
            );
        }
    }

    /// 通道关闭后退出。回执 send 失败只说明接收端已 drop
    /// (fire-and-forget),无需上报。
    async fn run(mut self) {
        while let Some(command) = self.rx.recv().await {
            let started = std::time::Instant::now();
            let kind = command.kind();
            tracing::debug!(command = kind, "wiki worker: begin");
            let before = std::mem::discriminant(&command);
            let _ = before;
            match command {
                WikiCommand::CreateEntry {
                    entry,
                    mut cells,
                    reply,
                } => {
                    self.hydrate_agent_cells(None, &mut cells).await;
                    self.hydrate_excalidraw_cells(None, &mut cells).await;
                    self.hydrate_acp_cells(None, &mut cells).await;
                    let result = self
                        .store
                        .create_entry_with_cells(entry.clone(), &cells)
                        .await
                        .map_err(Error::from);
                    if result.is_ok() {
                        self.notify(WikiChange::Created {
                            ids: vec![entry.id],
                        });
                    }
                    let _ = reply.send(result);
                }
                WikiCommand::DeleteEntry { id, reply } => {
                    let result = self.store.delete_entry(id).await.map_err(Error::from);
                    if result.is_ok() {
                        self.notify(WikiChange::Deleted {
                            ids: vec![id.to_string()],
                        });
                    }
                    let _ = reply.send(result);
                }
                WikiCommand::RestoreEntry { id, reply } => {
                    let result = self.store.restore_entry(id).await.map_err(Error::from);
                    if result.is_ok() {
                        self.notify(WikiChange::Restored {
                            ids: vec![id.to_string()],
                        });
                    }
                    let _ = reply.send(result);
                }
                WikiCommand::PurgeEntry { id, reply } => {
                    let result = self.store.purge_entry(id).await.map_err(Error::from);
                    if result.is_ok() {
                        self.notify(WikiChange::Purged {
                            ids: vec![id.to_string()],
                        });
                    }
                    let _ = reply.send(result);
                }
                WikiCommand::ListDeleted { reply } => {
                    let _ = reply.send(self.store.list_deleted().await.map_err(Error::from));
                }
                WikiCommand::GetEntry { id, reply } => {
                    let _ = reply.send(self.store.get_entry(id).await.map_err(Error::from));
                }
                WikiCommand::FindByTitle { title, reply } => {
                    let _ = reply.send(self.store.find_by_title(&title).await.map_err(Error::from));
                }
                WikiCommand::GetEntryBatch { ids, reply } => {
                    let _ = reply.send(self.store.get_entry_batch(ids).await.map_err(Error::from));
                }
                WikiCommand::ListEntries { filter, reply } => {
                    let _ = reply.send(self.store.list_entries(&filter).await.map_err(Error::from));
                }
                WikiCommand::UpdateEntry { entry, reply } => {
                    let result = self
                        .store
                        .update_entry(entry.clone())
                        .await
                        .map_err(Error::from);
                    if result.is_ok() {
                        self.notify(WikiChange::Updated {
                            ids: vec![entry.id],
                        });
                    }
                    let _ = reply.send(result);
                }
                WikiCommand::UpdateEntryBatch { entries, reply } => {
                    let result = self
                        .store
                        .update_entry_batch(&entries)
                        .await
                        .map_err(Error::from);
                    if result.is_ok() {
                        self.notify(WikiChange::Updated {
                            ids: entries.iter().map(|entry| entry.id.clone()).collect(),
                        });
                    }
                    let _ = reply.send(result);
                }
                WikiCommand::RewriteEntryLinks {
                    ids,
                    old,
                    new,
                    reply,
                } => {
                    let result = self
                        .store
                        .rewrite_entry_links(ids, &old, &new)
                        .await
                        .map_err(Error::from);
                    if let Ok(sources) = &result
                        && !sources.is_empty()
                    {
                        self.notify(WikiChange::Updated {
                            ids: sources.iter().map(|entry| entry.id.clone()).collect(),
                        });
                    }
                    let _ = reply.send(result);
                }
                WikiCommand::SearchCells {
                    query,
                    limit,
                    offset,
                    reply,
                } => {
                    let result = self
                        .store
                        .search_cells(&query, limit, offset)
                        .await
                        .map_err(Error::from);
                    let _ = reply.send(result);
                }
                WikiCommand::GetCell { id, reply } => {
                    let result = self.store.get_cell(&id).await.map_err(Error::from);
                    let _ = reply.send(result);
                }
                WikiCommand::CellReferences { id, reply } => {
                    let _ = reply.send(self.store.cell_references(&id).await.map_err(Error::from));
                }
                WikiCommand::EditCellBody { id, edit, reply } => {
                    let result = self.edit_standalone_cell(&id, edit).await;
                    if result.is_ok() {
                        let ids = self
                            .store
                            .cell_references(&id)
                            .await
                            .unwrap_or_default()
                            .into_iter()
                            .filter(|reference| !reference.recycled)
                            .map(|reference| reference.entry_id)
                            .collect();
                        self.notify(WikiChange::Updated { ids });
                    }
                    let _ = reply.send(result);
                }
                WikiCommand::RenameCell { id, title, reply } => {
                    let result = self
                        .store
                        .rename_cell(&id, &title)
                        .await
                        .map_err(Error::from);
                    if result.is_ok() {
                        self.notify(WikiChange::Updated { ids: Vec::new() });
                    }
                    let _ = reply.send(result);
                }
                WikiCommand::ReferenceCell { entry, id, reply } => {
                    let result = self
                        .store
                        .reference_cell(entry, &id)
                        .await
                        .map_err(Error::from);
                    if result.is_ok() {
                        self.notify(WikiChange::Updated {
                            ids: vec![entry.to_string()],
                        });
                    }
                    let _ = reply.send(result);
                }
                WikiCommand::ListCells { id, reply } => {
                    let _ = reply.send(self.store.list_cells(id).await.map_err(Error::from));
                }
                WikiCommand::ListEdges { id, reply } => {
                    let _ = reply.send(self.store.list_edges(id).await.map_err(Error::from));
                }
                WikiCommand::GetCellDocument { id, reply } => {
                    let result = async {
                        let entry = self.store.get_entry(id).await?;
                        let cells = self.store.list_cells(id).await?;
                        let edges = self.store.list_edges(id).await?;
                        let revision = self.store.latest_revision(id).await?;
                        Ok(CellDocument {
                            entry,
                            cells,
                            edges,
                            revision,
                        })
                    }
                    .await;
                    let _ = reply.send(result);
                }
                WikiCommand::SetCells {
                    id,
                    mut cells,
                    edges,
                    expected_mtime,
                    expected_revision,
                    reply,
                } => {
                    let result = async {
                        let mut entry = self.store.get_entry(id).await?;
                        if expected_mtime.is_some_and(|mtime| entry.mtime != mtime) {
                            return Err(crate::storage::error::Error::Stale);
                        }
                        if cells.is_empty() {
                            return Err(crate::storage::error::Error::Unknown(
                                "an entry needs at least one cell".into(),
                            ));
                        }
                        self.hydrate_agent_cells(Some(id), &mut cells).await;
                        self.hydrate_excalidraw_cells(Some(id), &mut cells).await;
                        self.hydrate_acp_cells(Some(id), &mut cells).await;
                        entry.mtime = chrono::Utc::now()
                            .timestamp()
                            .max(entry.mtime.saturating_add(1));
                        self.store
                            .set_cells_and_edges_checked(
                                entry.clone(),
                                &cells,
                                edges.as_deref(),
                                expected_revision,
                            )
                            .await?;
                        Ok(entry)
                    }
                    .await
                    .map_err(Error::from);
                    if result.is_ok() {
                        self.notify(WikiChange::Updated {
                            ids: vec![id.to_string()],
                        });
                    }
                    let _ = reply.send(result);
                }
                WikiCommand::PatchCanvas {
                    id,
                    expected_mtime,
                    patch,
                    reply,
                } => {
                    let result = async {
                        let entry = self.store.get_entry(id).await?;
                        if expected_mtime.is_some_and(|mtime| entry.mtime != mtime) {
                            return Err(crate::storage::error::Error::Stale);
                        }
                        let new_mtime = chrono::Utc::now()
                            .timestamp()
                            .max(entry.mtime.saturating_add(1));
                        let edges = self
                            .store
                            .patch_canvas(id, expected_mtime, new_mtime, &patch)
                            .await?;
                        Ok((new_mtime, edges))
                    }
                    .await
                    .map_err(Error::from);
                    if result.is_ok() {
                        self.notify(WikiChange::Updated {
                            ids: vec![id.to_string()],
                        });
                    }
                    let _ = reply.send(result);
                }
                WikiCommand::ListVersions { id, reply } => {
                    let _ = reply.send(self.store.list_versions(id).await.map_err(Error::from));
                }
                WikiCommand::GetVersion { id, version, reply } => {
                    let _ = reply.send(
                        self.store
                            .get_version(id, version)
                            .await
                            .map_err(Error::from),
                    );
                }
                WikiCommand::RestoreVersion { id, version, reply } => {
                    let result = self
                        .store
                        .restore_version(id, version)
                        .await
                        .map_err(Error::from);
                    if result.is_ok() {
                        self.notify(WikiChange::Updated {
                            ids: vec![id.to_string()],
                        });
                    }
                    let _ = reply.send(result);
                }
                WikiCommand::GetInLinksBatch { ids, reply } => {
                    let _ = reply.send(
                        self.store
                            .get_in_links_batch(&ids)
                            .await
                            .map_err(Error::from),
                    );
                }
                WikiCommand::GetOutLinksBatch { ids, reply } => {
                    let _ = reply.send(
                        self.store
                            .get_out_links_batch(&ids)
                            .await
                            .map_err(Error::from),
                    );
                }
                WikiCommand::GetCitations { id, reply } => {
                    let _ = reply.send(self.store.get_citations(&id).await.map_err(Error::from));
                }
                WikiCommand::GetCitingEntries { citekey, reply } => {
                    let _ = reply.send(
                        self.store
                            .get_citing_entries(&citekey)
                            .await
                            .map_err(Error::from),
                    );
                }
                WikiCommand::GetMentions { id, reply } => {
                    let _ = reply.send(self.store.get_mentions(&id).await.map_err(Error::from));
                }
                WikiCommand::Search {
                    query,
                    limit,
                    reply,
                } => {
                    let _ = reply.send(self.store.search(&query, limit).await.map_err(Error::from));
                }
                WikiCommand::SearchFiltered {
                    query,
                    limit,
                    filter,
                    reply,
                } => {
                    let _ = reply.send(
                        self.store
                            .search_with_filter(&query, limit, &filter)
                            .await
                            .map_err(Error::from),
                    );
                }
                WikiCommand::AttachImage {
                    entry_id,
                    filename,
                    data,
                    reply,
                } => {
                    let result = self
                        .store
                        .attach_image(entry_id, filename, data)
                        .await
                        .map_err(Error::from);
                    if result.is_ok() {
                        self.notify(WikiChange::AttachmentChanged {
                            id: entry_id.to_string(),
                        });
                    }
                    let _ = reply.send(result);
                }
                WikiCommand::AttachDemo {
                    entry_id,
                    filename,
                    source,
                    previous_id,
                    reply,
                } => {
                    let result = self
                        .save_demo(entry_id, filename, source, previous_id)
                        .await;
                    if result.is_ok() {
                        self.notify(WikiChange::AttachmentChanged {
                            id: entry_id.to_string(),
                        });
                    }
                    let _ = reply.send(result);
                }
                WikiCommand::AttachExcalidraw {
                    entry_id,
                    filename,
                    source,
                    previous_id,
                    reply,
                } => {
                    let result = self
                        .save_excalidraw(entry_id, filename, source, previous_id)
                        .await;
                    if result.is_ok() {
                        self.notify(WikiChange::AttachmentChanged {
                            id: entry_id.to_string(),
                        });
                    }
                    let _ = reply.send(result);
                }
                WikiCommand::ListAttachments { entry_id, reply } => {
                    let _ = reply.send(
                        self.store
                            .list_attachments(entry_id)
                            .await
                            .map_err(Error::from),
                    );
                }
                WikiCommand::GetAttachment {
                    entry_id,
                    attachment_id,
                    reply,
                } => {
                    let _ = reply.send(
                        self.store
                            .get_attachment(entry_id, attachment_id)
                            .await
                            .map_err(Error::from),
                    );
                }
                WikiCommand::DetachAttachment {
                    entry_id,
                    attachment_id,
                    reply,
                } => {
                    let result = self
                        .store
                        .detach_attachment(entry_id, attachment_id)
                        .await
                        .map_err(Error::from);
                    if result.is_ok() {
                        self.notify(WikiChange::AttachmentChanged {
                            id: entry_id.to_string(),
                        });
                    }
                    let _ = reply.send(result);
                }
                WikiCommand::SyncAgentCells {
                    agent_id,
                    agent_path,
                    reply,
                } => {
                    let result = async {
                        let id_str = agent_id.to_string();
                        if !self
                            .store
                            .has_agent_cells(&id_str, agent_path.as_deref())
                            .await?
                        {
                            return Ok(Vec::new());
                        }
                        let Some(storage) = self.agent_storage.as_deref() else {
                            return Ok(Vec::new());
                        };
                        let Some((id, current_path, transcript)) = Self::fetch_agent_snapshot(
                            storage,
                            Some(agent_id),
                            agent_path.as_deref(),
                        )
                        .await
                        else {
                            return Ok(Vec::new());
                        };
                        let effective_path = agent_path.unwrap_or(current_path);
                        self.store
                            .sync_agent_cells(&id.to_string(), Some(&effective_path), &transcript)
                            .await
                            .map_err(Error::from)
                    }
                    .await;
                    let _ = reply.send(result);
                }
                WikiCommand::SetAcpSource { source } => {
                    self.acp_source = Some(source);
                }
                WikiCommand::SyncAcpCells { session_id, reply } => {
                    let result = async {
                        if !self.store.has_acp_cells(&session_id).await? {
                            return Ok(Vec::new());
                        }
                        let Some(source) = self.acp_source.as_deref() else {
                            return Ok(Vec::new());
                        };
                        let Some(snapshot) = source.snapshot(&session_id).await else {
                            return Ok(Vec::new());
                        };
                        self.store
                            .sync_acp_cells(&session_id, &snapshot)
                            .await
                            .map_err(Error::from)
                    }
                    .await;
                    let _ = reply.send(result);
                }
            }
            let took = started.elapsed();
            if took > std::time::Duration::from_secs(2) {
                tracing::warn!(
                    command = kind,
                    took_ms = took.as_millis() as u64,
                    "wiki worker: slow command"
                );
            }
            tracing::debug!(
                command = kind,
                took_ms = took.as_millis() as u64,
                "wiki worker: done"
            );
        }
        tracing::debug!("wiki worker exiting: control channel closed");
    }
}

/// wiki worker 的控制句柄。Clone 共享同一 worker;最后一个句柄 drop
/// 后通道关闭,worker 在处理完当前命令后退出。
#[derive(Clone)]
pub struct WikiHandle {
    artifact_store: Option<crate::artifacts::ArtifactStore>,
    tx: mpsc::Sender<WikiCommand>,
    changes: broadcast::Sender<WikiChange>,
}

impl WikiHandle {
    pub fn with_artifact_store(mut self, store: crate::artifacts::ArtifactStore) -> Self {
        self.artifact_store = Some(store);
        self
    }

    pub fn artifact_store(&self) -> Option<&crate::artifacts::ArtifactStore> {
        self.artifact_store.as_ref()
    }

    /// 订阅已提交的写入([`WikiChange`])。晚订阅者看不到订阅前的
    /// 变更 —— 调用方应先订阅再读取初态。
    pub fn subscribe_changes(&self) -> broadcast::Receiver<WikiChange> {
        self.changes.subscribe()
    }

    /// 发送命令并等待回执。发送失败(通道已关)与回执丢失(worker 未能
    /// 回复)都归为 [`Error::WorkerGone`]。
    async fn call<T>(
        &self,
        make: impl FnOnce(oneshot::Sender<Result<T>>) -> WikiCommand,
    ) -> Result<T> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(make(reply))
            .await
            .map_err(|e| Error::WorkerGone(e.to_string()))?;
        rx.await.map_err(|e| Error::WorkerGone(e.to_string()))?
    }

    pub async fn create_entry(&self, entry: KnowledgeEntryData) -> Result<()> {
        self.create_entry_with_cells(entry, Vec::new()).await
    }

    pub async fn create_entry_with_cells(
        &self,
        entry: KnowledgeEntryData,
        cells: Vec<CellInput>,
    ) -> Result<()> {
        self.call(|reply| WikiCommand::CreateEntry {
            entry,
            cells,
            reply,
        })
        .await
    }

    /// 软删除进回收站;`restore_entry` 恢复,`purge_entry` 净删。
    pub async fn delete_entry(&self, id: uuid::Uuid) -> Result<()> {
        self.call(|reply| WikiCommand::DeleteEntry { id, reply })
            .await
    }

    pub async fn restore_entry(&self, id: uuid::Uuid) -> Result<()> {
        self.call(|reply| WikiCommand::RestoreEntry { id, reply })
            .await
    }

    pub async fn purge_entry(&self, id: uuid::Uuid) -> Result<()> {
        self.call(|reply| WikiCommand::PurgeEntry { id, reply })
            .await
    }

    /// 回收站清单(按删除时间升序)。
    pub async fn list_deleted(&self) -> Result<Vec<RecycleItem>> {
        self.call(|reply| WikiCommand::ListDeleted { reply }).await
    }

    pub async fn get_entry(&self, id: uuid::Uuid) -> Result<KnowledgeEntryData> {
        self.call(|reply| WikiCommand::GetEntry { id, reply }).await
    }

    /// 按标题精确查找;不存在返回 `None`。
    pub async fn find_by_title(&self, title: &str) -> Result<Option<KnowledgeEntryData>> {
        let title = title.to_string();
        self.call(|reply| WikiCommand::FindByTitle { title, reply })
            .await
    }

    pub async fn get_entry_batch(&self, ids: Vec<uuid::Uuid>) -> Result<Vec<KnowledgeEntryData>> {
        self.call(|reply| WikiCommand::GetEntryBatch { ids, reply })
            .await
    }

    /// 把一批词条 id 解析成 `(id, title)`(单次批量查询);查不到的
    /// (已净删)title 回退为 id 本身 —— 供 REST/工具层按名称显示链接。
    pub async fn id_title_pairs(&self, ids: Vec<String>) -> Vec<(String, String)> {
        let uuids: Vec<uuid::Uuid> = ids
            .iter()
            .filter_map(|s| uuid::Uuid::parse_str(s).ok())
            .collect();
        let titles: std::collections::HashMap<String, String> = self
            .get_entry_batch(uuids)
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|e| (e.id.clone(), e.title))
            .collect();
        ids.into_iter()
            .map(|id| {
                let title = titles.get(&id).cloned().unwrap_or_else(|| id.clone());
                (id, title)
            })
            .collect()
    }

    /// 无查询浏览:按过滤器列出词条摘要(mtime 降序,offset/limit 分页)。
    pub async fn list_entries(&self, filter: &ListFilter) -> Result<Vec<ListEntrySummary>> {
        let filter = filter.clone();
        self.call(|reply| WikiCommand::ListEntries { filter, reply })
            .await
    }

    pub async fn update_entry(&self, entry: KnowledgeEntryData) -> Result<()> {
        self.call(|reply| WikiCommand::UpdateEntry { entry, reply })
            .await
    }

    /// 元数据更新入口(工具面与 REST 面共用):改名时同步改写所有
    /// `[[旧标题]]` 内链,保证反向链接不断链。返回写入后的词条与
    /// 被改写的引用方([`UpdateMetaOutcome`]);未改名或无人引用时列表为空。
    ///
    /// 顺序刻意为先改名后改写:引用方的 `[[新标题]]` 只有在改名落库
    /// 之后才能经标题解析命中本词条(出边由存储层在每次更新时重建)。
    /// 逐词条失败直接向上抛 —— 已完成的写入可见,失败信息可定位。
    pub async fn update_entry_meta(
        &self,
        entry: KnowledgeEntryData,
        old_title: &str,
    ) -> Result<UpdateMetaOutcome> {
        let id = uuid::Uuid::parse_str(&entry.id).map_err(|_| {
            Error::Storage(crate::storage::error::Error::NotFound(entry.id.clone()))
        })?;
        self.update_entry(entry).await?;
        // 回读库中词条:标题已 trim、别名/标签已去重排序,与 GET 同形
        // 同值。引用方也必须改写成这个规范化后的标题 —— 回显入参会把
        // 未 trim 的标题写进别人的 `[[…]]`。
        let entry = self.get_entry(id).await?;
        let rewritten = if entry.title == old_title {
            Vec::new()
        } else {
            self.rewrite_in_links(&entry, old_title).await?
        };
        Ok(UpdateMetaOutcome {
            entry,
            rewrote_links_in: rewritten,
        })
    }

    /// 改名后把引用方正文里的 `[[old_title]]` 改写成新标题,返回被改写
    /// 的引用方。须在改名落库之后调用:引用方的 `[[新标题]]` 只有这时
    /// 才能经标题解析命中本词条(出边由存储层在每次更新时重建)。
    async fn rewrite_in_links(
        &self,
        entry: &KnowledgeEntryData,
        old_title: &str,
    ) -> Result<Vec<RewrittenLinkSource>> {
        let in_links = self
            .get_in_links_batch(std::slice::from_ref(&entry.id))
            .await?
            .into_iter()
            .next()
            .unwrap_or_default();
        let ids: Vec<uuid::Uuid> = in_links
            .iter()
            .filter_map(|s| uuid::Uuid::parse_str(s).ok())
            .collect();
        self.call(|reply| WikiCommand::RewriteEntryLinks {
            ids,
            old: old_title.to_string(),
            new: entry.title.clone(),
            reply,
        })
        .await
    }

    pub async fn update_entry_batch(&self, entries: Vec<KnowledgeEntryData>) -> Result<()> {
        self.call(|reply| WikiCommand::UpdateEntryBatch { entries, reply })
            .await
    }

    /// 词条的 cell,按顺序。尚无 cell 的词条返回空。
    pub async fn search_cells(
        &self,
        query: String,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<Cell>> {
        self.call(|reply| WikiCommand::SearchCells {
            query,
            limit,
            offset,
            reply,
        })
        .await
    }

    pub async fn get_cell(&self, id: String) -> Result<Cell> {
        self.call(|reply| WikiCommand::GetCell { id, reply }).await
    }

    pub async fn cell_references(&self, id: String) -> Result<Vec<CellReference>> {
        self.call(|reply| WikiCommand::CellReferences { id, reply })
            .await
    }

    pub async fn edit_cell_body(&self, id: String, edit: CellBodyEdit) -> Result<Cell> {
        self.call(|reply| WikiCommand::EditCellBody { id, edit, reply })
            .await
    }

    pub async fn rename_cell(&self, id: String, title: String) -> Result<Cell> {
        self.call(|reply| WikiCommand::RenameCell { id, title, reply })
            .await
    }

    pub async fn reference_cell(&self, entry: uuid::Uuid, id: String) -> Result<()> {
        self.call(|reply| WikiCommand::ReferenceCell { entry, id, reply })
            .await
    }

    pub async fn list_cells(&self, id: uuid::Uuid) -> Result<Vec<crate::cells::Cell>> {
        self.call(|reply| WikiCommand::ListCells { id, reply })
            .await
    }

    /// 词条画布上的连线与关系批注。
    pub async fn list_edges(&self, id: uuid::Uuid) -> Result<Vec<CanvasEdge>> {
        self.call(|reply| WikiCommand::ListEdges { id, reply })
            .await
    }

    /// 整篇替换词条的 cell。`content` 变成 cell 的投影,`mtime` 由 worker
    /// 更新,索引与版本快照一并重建。`expected_mtime` 过期返回
    /// [`crate::storage::error::Error::Stale`]。返回写入后的词条。
    pub async fn set_cells(
        &self,
        id: uuid::Uuid,
        cells: Vec<crate::cells::CellInput>,
        expected_mtime: i64,
    ) -> Result<KnowledgeEntryData> {
        self.set_cells_and_edges(id, cells, None, expected_mtime)
            .await
    }

    pub async fn set_cells_and_edges(
        &self,
        id: uuid::Uuid,
        cells: Vec<crate::cells::CellInput>,
        edges: Option<Vec<CanvasEdgeInput>>,
        expected_mtime: i64,
    ) -> Result<KnowledgeEntryData> {
        self.call(|reply| WikiCommand::SetCells {
            id,
            cells,
            edges,
            expected_mtime: Some(expected_mtime),
            expected_revision: None,
            reply,
        })
        .await
    }

    pub async fn patch_canvas(
        &self,
        id: uuid::Uuid,
        expected_mtime: Option<i64>,
        patch: CanvasPatch,
    ) -> Result<(i64, Vec<CanvasEdge>)> {
        self.call(|reply| WikiCommand::PatchCanvas {
            id,
            expected_mtime,
            patch,
            reply,
        })
        .await
    }

    pub async fn get_cell_document(&self, id: uuid::Uuid) -> Result<CellDocument> {
        self.call(|reply| WikiCommand::GetCellDocument { id, reply })
            .await
    }

    pub async fn set_cells_at_revision(
        &self,
        id: uuid::Uuid,
        cells: Vec<CellInput>,
        revision: i64,
    ) -> Result<KnowledgeEntryData> {
        self.call(|reply| WikiCommand::SetCells {
            id,
            cells,
            edges: None,
            expected_mtime: None,
            expected_revision: Some(revision),
            reply,
        })
        .await
    }

    /// Sync the handle path and user/assistant plain-text transcript of every
    /// `agent` cell referencing `agent_id` across live entries.
    pub async fn sync_agent_cells(
        &self,
        agent_id: uuid::Uuid,
        agent_path: Option<String>,
    ) -> Result<Vec<String>> {
        self.call(|reply| WikiCommand::SyncAgentCells {
            agent_id,
            agent_path,
            reply,
        })
        .await
    }

    /// Attach the external ACP session reader so `acp` cells hydrate on write
    /// and sync when ACP turns or titles change.
    pub async fn set_acp_source(&self, source: Arc<dyn AcpCellSource>) -> Result<()> {
        self.tx
            .send(WikiCommand::SetAcpSource { source })
            .await
            .map_err(|_| Error::WorkerGone("wiki worker channel closed".into()))
    }

    /// Sync the title, harness and plain-text transcript of every `acp` cell
    /// referencing `session_id` across live entries.
    pub async fn sync_acp_cells(&self, session_id: String) -> Result<Vec<String>> {
        self.call(|reply| WikiCommand::SyncAcpCells { session_id, reply })
            .await
    }

    pub async fn list_versions(&self, id: uuid::Uuid) -> Result<Vec<EntryVersionSummary>> {
        self.call(|reply| WikiCommand::ListVersions { id, reply })
            .await
    }

    pub async fn get_version(&self, id: uuid::Uuid, version: i64) -> Result<KnowledgeEntryData> {
        self.call(|reply| WikiCommand::GetVersion { id, version, reply })
            .await
    }

    /// 回滚到历史版本，并追加新版本。
    pub async fn restore_version(&self, id: uuid::Uuid, version: i64) -> Result<()> {
        self.call(|reply| WikiCommand::RestoreVersion { id, version, reply })
            .await
    }

    pub async fn get_in_links_batch(&self, ids: &[String]) -> Result<Vec<Vec<String>>> {
        let ids = ids.to_vec();
        self.call(|reply| WikiCommand::GetInLinksBatch { ids, reply })
            .await
    }

    pub async fn get_out_links_batch(&self, ids: &[String]) -> Result<Vec<Vec<String>>> {
        let ids = ids.to_vec();
        self.call(|reply| WikiCommand::GetOutLinksBatch { ids, reply })
            .await
    }

    /// 词条正文引用的文献键(pandoc `[@citekey]`)。
    pub async fn get_citations(&self, id: &str) -> Result<Vec<String>> {
        let id = id.to_string();
        self.call(|reply| WikiCommand::GetCitations { id, reply })
            .await
    }

    /// 反查:引用了该文献键的词条 id(文献导入前的悬空键也可查)。
    pub async fn get_citing_entries(&self, citekey: &str) -> Result<Vec<String>> {
        let citekey = citekey.to_string();
        self.call(|reply| WikiCommand::GetCitingEntries { citekey, reply })
            .await
    }

    /// 提及:正文纯文本含该词条标题/别名、且尚未链接的候选(补链来源)。
    pub async fn get_mentions(&self, id: &str) -> Result<Vec<String>> {
        let id = id.to_string();
        self.call(|reply| WikiCommand::GetMentions { id, reply })
            .await
    }

    /// BM25 全文检索;空查询或 `limit == 0` 返回空。
    pub async fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>> {
        let query = query.to_string();
        self.call(|reply| WikiCommand::Search {
            query,
            limit,
            reply,
        })
        .await
    }

    /// BM25 检索 + 过滤器(标签 AND / mtime 时间窗)。
    pub async fn search_filtered(
        &self,
        query: &str,
        limit: usize,
        filter: &SearchFilter,
    ) -> Result<Vec<SearchHit>> {
        let query = query.to_string();
        let filter = filter.clone();
        self.call(|reply| WikiCommand::SearchFiltered {
            query,
            limit,
            filter,
            reply,
        })
        .await
    }

    /// 检索并回填正文:返回 (词条, 得分) 按相关性降序。检索与取正文是
    /// 两条相邻命令,worker 串行保证本进程一致;两步之间词条若被其他
    /// 进程净删,该命中被跳过。
    pub async fn search_entries(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<(KnowledgeEntryData, f64)>> {
        let hits = self.search(query, limit).await?;
        let ids: Vec<uuid::Uuid> = hits
            .iter()
            .filter_map(|hit| uuid::Uuid::parse_str(&hit.entry_id).ok())
            .collect();
        let entries = self.get_entry_batch(ids).await?;
        let by_id: HashMap<String, KnowledgeEntryData> = entries
            .into_iter()
            .map(|entry| (entry.id.clone(), entry))
            .collect();
        Ok(hits
            .into_iter()
            .filter_map(|hit| by_id.get(&hit.entry_id).map(|e| (e.clone(), hit.score)))
            .collect())
    }

    /// 附加已校验格式、大小与文件名的图像。
    pub async fn attach_image(
        &self,
        entry_id: uuid::Uuid,
        filename: String,
        data: Vec<u8>,
    ) -> Result<AttachmentMeta> {
        crate::attachments::validate_image(&filename, &data)?;
        self.call(|reply| WikiCommand::AttachImage {
            entry_id,
            filename,
            data,
            reply,
        })
        .await
    }

    pub async fn attach_demo(
        &self,
        entry_id: uuid::Uuid,
        filename: String,
        source: String,
        previous_id: Option<uuid::Uuid>,
    ) -> Result<AttachmentMeta> {
        crate::attachments::validate_demo(&filename, &source)?;
        self.call(|reply| WikiCommand::AttachDemo {
            entry_id,
            filename,
            source,
            previous_id,
            reply,
        })
        .await
    }

    pub async fn attach_excalidraw(
        &self,
        entry_id: uuid::Uuid,
        filename: String,
        source: String,
        previous_id: Option<uuid::Uuid>,
    ) -> Result<AttachmentMeta> {
        crate::attachments::validate_excalidraw(&filename, &source)?;
        self.call(|reply| WikiCommand::AttachExcalidraw {
            entry_id,
            filename,
            source,
            previous_id,
            reply,
        })
        .await
    }

    pub async fn get_excalidraw(
        &self,
        entry_id: uuid::Uuid,
        attachment_id: uuid::Uuid,
    ) -> Result<(AttachmentMeta, String)> {
        let (meta, data) = self.get_attachment(entry_id, attachment_id).await?;
        if meta.mime != crate::attachments::EXCALIDRAW_MIME {
            return Err(crate::storage::error::Error::NotFound(attachment_id.to_string()).into());
        }
        let source = String::from_utf8(data).map_err(|error| {
            crate::storage::error::Error::CorruptRow(format!("invalid excalidraw scene: {error}"))
        })?;
        Ok((meta, source))
    }

    pub async fn get_demo(
        &self,
        entry_id: uuid::Uuid,
        attachment_id: uuid::Uuid,
    ) -> Result<(AttachmentMeta, String)> {
        let (meta, data) = self.get_attachment(entry_id, attachment_id).await?;
        if meta.mime != crate::attachments::DEMO_MIME {
            return Err(crate::storage::error::Error::NotFound(attachment_id.to_string()).into());
        }
        let source = String::from_utf8(data).map_err(|error| {
            crate::storage::error::Error::CorruptRow(format!("invalid demo source: {error}"))
        })?;
        Ok((meta, source))
    }

    /// 词条的附件清单(创建时间升序)。
    pub async fn list_attachments(&self, entry_id: uuid::Uuid) -> Result<Vec<AttachmentMeta>> {
        self.call(|reply| WikiCommand::ListAttachments { entry_id, reply })
            .await
    }

    /// 取附件元数据与内容。
    pub async fn get_attachment(
        &self,
        entry_id: uuid::Uuid,
        attachment_id: uuid::Uuid,
    ) -> Result<(AttachmentMeta, Vec<u8>)> {
        self.call(|reply| WikiCommand::GetAttachment {
            entry_id,
            attachment_id,
            reply,
        })
        .await
    }

    /// 摘除附件(幂等)。
    pub async fn detach_attachment(
        &self,
        entry_id: uuid::Uuid,
        attachment_id: uuid::Uuid,
    ) -> Result<()> {
        self.call(|reply| WikiCommand::DetachAttachment {
            entry_id,
            attachment_id,
            reply,
        })
        .await
    }
}
