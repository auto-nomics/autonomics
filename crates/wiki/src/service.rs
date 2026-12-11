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

use crate::error::{Error, Result};
use crate::storage::types::{
    AttachmentMeta, EntryVersionSummary, KnowledgeEntryData, ListEntrySummary, ListFilter,
    RecycleItem, SearchFilter, SearchHit, WikiStorage,
};
use crate::types::{RewrittenLinkSource, UpdateMetaOutcome};

/// worker 从控制通道消费的命令。每条命令携带 oneshot 回执;调用方
/// drop 回执即变为 fire-and-forget。
pub enum WikiCommand {
    CreateEntry {
        entry: KnowledgeEntryData,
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
    ListVersions {
        id: uuid::Uuid,
        reply: oneshot::Sender<Result<Vec<EntryVersionSummary>>>,
    },
    GetVersion {
        id: uuid::Uuid,
        version: i64,
        reply: oneshot::Sender<Result<KnowledgeEntryData>>,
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
    let (tx, rx) = mpsc::channel::<WikiCommand>(128);
    // 无订阅者时 send 只是返回 Err,零成本。
    let (changes, _) = broadcast::channel::<WikiChange>(64);
    let worker = WikiWorker::new(store, rx, changes.clone());
    tokio::spawn(worker.run());
    WikiHandle {
        tx,
        changes,
        task_board: None,
    }
}

/// wiki worker:持有存储与命令接收端,逐条串行处理。
pub struct WikiWorker<T: WikiStorage + ?Sized> {
    store: Arc<T>,
    rx: mpsc::Receiver<WikiCommand>,
    changes: broadcast::Sender<WikiChange>,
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

    pub fn new(
        store: Arc<T>,
        rx: mpsc::Receiver<WikiCommand>,
        changes: broadcast::Sender<WikiChange>,
    ) -> Self {
        Self { store, rx, changes }
    }

    /// 发布已提交的变更。订阅者掉队(`send` 报错)只影响该订阅方,
    /// 不回压写入方。
    fn notify(&self, change: WikiChange) {
        let _ = self.changes.send(change);
    }

    /// 控制循环:一次一条命令,存储访问严格串行。最后一个句柄 drop、
    /// 通道关闭后退出。回执 send 失败只说明接收端已 drop
    /// (fire-and-forget),无需上报。
    async fn run(mut self) {
        while let Some(command) = self.rx.recv().await {
            match command {
                WikiCommand::CreateEntry { entry, reply } => {
                    let result = self
                        .store
                        .create_entry(entry.clone())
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
            }
        }
        tracing::debug!("wiki worker exiting: control channel closed");
    }
}

/// wiki worker 的控制句柄。Clone 共享同一 worker;最后一个句柄 drop
/// 后通道关闭,worker 在处理完当前命令后退出。
#[derive(Clone)]
pub struct WikiHandle {
    task_board: Option<crate::task_board::TaskBoard>,
    tx: mpsc::Sender<WikiCommand>,
    changes: broadcast::Sender<WikiChange>,
}

impl WikiHandle {
    pub fn with_task_board(mut self, board: crate::task_board::TaskBoard) -> Self {
        self.task_board = Some(board);
        self
    }

    pub fn task_board(&self) -> Option<&crate::task_board::TaskBoard> {
        self.task_board.as_ref()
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
        self.call(|reply| WikiCommand::CreateEntry { entry, reply })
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
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let parser = crate::markdown::Parser::new();
        let mut rewritten = Vec::new();
        let mut updates = Vec::new();
        for mut src in self.get_entry_batch(ids).await? {
            let content = parser.rewrite_wiki_link_target(&src.content, old_title, &entry.title);
            if content == src.content {
                continue;
            }
            src.content = content;
            src.mtime = now;
            rewritten.push(RewrittenLinkSource {
                id: src.id.clone(),
                title: src.title.clone(),
            });
            updates.push(src);
        }
        if !updates.is_empty() {
            self.update_entry_batch(updates).await?;
        }
        Ok(rewritten)
    }

    pub async fn update_entry_batch(&self, entries: Vec<KnowledgeEntryData>) -> Result<()> {
        self.call(|reply| WikiCommand::UpdateEntryBatch { entries, reply })
            .await
    }

    /// 版本历史(新→旧,仅元信息)。
    pub async fn list_versions(&self, id: uuid::Uuid) -> Result<Vec<EntryVersionSummary>> {
        self.call(|reply| WikiCommand::ListVersions { id, reply })
            .await
    }

    pub async fn get_version(&self, id: uuid::Uuid, version: i64) -> Result<KnowledgeEntryData> {
        self.call(|reply| WikiCommand::GetVersion { id, version, reply })
            .await
    }

    /// 回滚到历史版本:取快照、mtime 提到现在、走普通更新 —— 追加新
    /// 版本,历史不丢。
    pub async fn restore_version(&self, id: uuid::Uuid, version: i64) -> Result<()> {
        let mut snapshot = self.get_version(id, version).await?;
        snapshot.mtime = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(snapshot.mtime);
        self.update_entry(snapshot).await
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
