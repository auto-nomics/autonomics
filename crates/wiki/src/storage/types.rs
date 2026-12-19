use super::error::{Error, Result};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

/// 持久化形状的 wiki 词条。
///
/// 与服务层视图 [`crate::types::KnowledgeEntry`] 的分工:id 是 uuid 的
/// 字符串形式、时间戳是整数;链接(`in_links`/`out_links`)不在词条上,
/// 由 [`WikiIndexStorage`] 的邻接表派生;`tags` 落在独立标签表,读回时
/// 按字典序返回。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct KnowledgeEntryData {
    pub id: String,
    pub title: String,
    pub alias: Vec<String>,
    pub tags: Vec<String>,
    pub content: String,
    pub ctime: i64,
    pub mtime: i64,
}

/// 回收站条目:软删除的词条与删除时刻(unix 秒)。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct RecycleItem {
    pub entry: KnowledgeEntryData,
    pub deleted_at: i64,
}

/// 版本快照的元信息(不含正文)。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct EntryVersionSummary {
    pub version: i64,
    pub created_at: i64,
}

/// 检索过滤器:全部条件取交集。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SearchFilter {
    /// 命中需**全部**含有的标签(AND;trim 后精确匹配,不折叠大小写)。
    pub tags: Vec<String>,
    /// `mtime` 下界(unix 秒,含)。
    pub mtime_since: Option<i64>,
    /// `mtime` 上界(unix 秒,含)。
    pub mtime_until: Option<i64>,
}

/// 一次检索命中:词条 id 与 BM25 得分。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct SearchHit {
    pub entry_id: String,
    pub score: f64,
}

/// 浏览清单里的词条摘要:除正文外的全部字段(标签按字典序)。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ListEntrySummary {
    pub id: String,
    pub title: String,
    pub alias: Vec<String>,
    pub tags: Vec<String>,
    pub ctime: i64,
    pub mtime: i64,
}

/// 无查询浏览的过滤器:全部条件取交集,按 `mtime` 降序 + id 升序输出,
/// `offset`/`limit` 分页;`limit == 0` 返回空。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ListFilter {
    /// 命中需**全部**含有的标签(AND;trim 后精确匹配,不折叠大小写)。
    pub tags: Vec<String>,
    /// `mtime` 下界(unix 秒,含)。
    pub mtime_since: Option<i64>,
    /// `mtime` 上界(unix 秒,含)。
    pub mtime_until: Option<i64>,
    pub limit: usize,
    pub offset: usize,
}

#[async_trait]
pub trait WikiEntryStorage: Send + Sync {
    /// 新建条目。title 先 trim 再落库;trim 后为空返回
    /// [`Error::EmptyTitle`],与现存条目重复(trim 后精确匹配,**含回收
    /// 站中未净删的条目**)返回 [`Error::DuplicateTitle`]。同时建立检索
    /// 倒排、别名/标签索引、出边(从 content 提取 wiki 链接)与 v1 版本
    /// 快照,全部同事务。不会有部分写入。
    async fn create_entry(&self, entry: KnowledgeEntryData) -> Result<()>;
    /// 软删除进回收站:设 `deleted_at`,词条从读取/检索/邻接中隐去;
    /// 标题仍被占用,直到 [`WikiEntryStorage::purge_entry`] 或
    /// [`WikiEntryStorage::restore_entry`]。id 不存在时是幂等 no-op。
    async fn delete_entry(&self, id: uuid::Uuid) -> Result<()>;
    /// 从回收站恢复:`deleted_at` 置空,索引与链接原样可用(未净删时
    /// 从不清除)。id 不存在返回 [`Error::NotFound`];已在回收站外是
    /// 幂等 no-op。
    async fn restore_entry(&self, id: uuid::Uuid) -> Result<()>;
    /// 净删:从回收站彻底移除词条及其全部索引行(倒排/别名/标签/版本/
    /// 双向链接),标题随即释放。id 不存在时是幂等 no-op。
    async fn purge_entry(&self, id: uuid::Uuid) -> Result<()>;
    /// 回收站清单,按删除时间升序。
    async fn list_deleted(&self) -> Result<Vec<RecycleItem>>;
    /// 按 id 取单条(回收站中的词条视为不存在);不存在时返回
    /// [`Error::NotFound`]。
    async fn get_entry(&self, id: uuid::Uuid) -> Result<KnowledgeEntryData>;
    /// 按标题精确查找(未删除词条);不存在返回 `None`。工具层的
    /// title 引用解析走这里。
    async fn find_by_title(&self, title: &str) -> Result<Option<KnowledgeEntryData>>;
    /// 批量取条目:只返回存在且未删除的,按入参顺序输出,重复 id 只
    /// 出现一次。
    async fn get_entry_batch(&self, ids: Vec<uuid::Uuid>) -> Result<Vec<KnowledgeEntryData>>;
    /// 无查询浏览:按 [`ListFilter`] 列出未删除词条摘要(mtime 降序 +
    /// id 升序,offset/limit 分页)。
    async fn list_entries(&self, filter: &ListFilter) -> Result<Vec<ListEntrySummary>>;
    /// 覆盖式更新单条(含 `ctime`,调用方负责保全);title 同样先 trim
    /// 校验。id 不存在(或已软删)时返回 [`Error::NotFound`];重命名为
    /// 其他条目占用的标题返回 [`Error::DuplicateTitle`],重命名为自身
    /// 现名允许。每次更新重建倒排/别名/标签/出边并追加版本快照。
    async fn update_entry(&self, entry: KnowledgeEntryData) -> Result<()>;
    /// 批量覆盖式更新:单事务包裹,任一条失败(含规范化失败)则全部
    /// 回滚/拒绝。
    async fn update_entry_batch(&self, entries: &[KnowledgeEntryData]) -> Result<()>;
    /// Apply a title change to references in the supplied entries.
    async fn rewrite_entry_links(
        &self,
        ids: Vec<uuid::Uuid>,
        old: &str,
        new: &str,
    ) -> Result<Vec<crate::types::RewrittenLinkSource>> {
        let parser = crate::markdown::Parser::new();
        let mut changed = Vec::new();
        for mut entry in self.get_entry_batch(ids).await? {
            let content = parser.rewrite_wiki_link_target(&entry.content, old, new);
            if content != entry.content {
                entry.content = content;
                entry.mtime = chrono::Utc::now()
                    .timestamp()
                    .max(entry.mtime.saturating_add(1));
                changed.push(entry);
            }
        }
        self.update_entry_batch(&changed).await?;
        Ok(changed
            .into_iter()
            .map(|entry| crate::types::RewrittenLinkSource {
                id: entry.id,
                title: entry.title,
            })
            .collect())
    }

    async fn create_entry_with_cells(
        &self,
        entry: KnowledgeEntryData,
        cells: &[crate::cells::CellInput],
    ) -> Result<()> {
        if cells.is_empty() {
            return self.create_entry(entry).await;
        }
        Err(Error::Unknown("this storage has no cells".into()))
    }

    async fn latest_revision(&self, id: uuid::Uuid) -> Result<i64> {
        Ok(self
            .list_versions(id)
            .await?
            .first()
            .map_or(0, |v| v.version))
    }

    async fn set_cells_checked(
        &self,
        entry: KnowledgeEntryData,
        cells: &[crate::cells::CellInput],
        expected_revision: Option<i64>,
    ) -> Result<()> {
        if expected_revision.is_some() {
            return Err(Error::Unknown(
                "this storage has no revision-checked cell writes".into(),
            ));
        }
        self.set_cells(entry, cells).await
    }

    async fn set_cells_and_edges_checked(
        &self,
        entry: KnowledgeEntryData,
        cells: &[crate::cells::CellInput],
        edges: Option<&[crate::cells::CanvasEdgeInput]>,
        expected_revision: Option<i64>,
    ) -> Result<()> {
        if edges.is_none() {
            return self
                .set_cells_checked(entry, cells, expected_revision)
                .await;
        }
        Err(Error::Unknown("this storage has no canvas edges".into()))
    }

    async fn list_edges(&self, id: uuid::Uuid) -> Result<Vec<crate::cells::CanvasEdge>> {
        let _ = id;
        Ok(Vec::new())
    }

    /// 轻量画布增量写入:仅更新 cell 布局列、颜色、折叠态及边,推进 mtime,
    /// 不重算正文投影、BM25 或追加版本快照。
    async fn patch_canvas(
        &self,
        id: uuid::Uuid,
        expected_mtime: Option<i64>,
        new_mtime: i64,
        patch: &crate::cells::CanvasPatch,
    ) -> Result<Vec<crate::cells::CanvasEdge>> {
        let _ = (id, expected_mtime, new_mtime, patch);
        Err(Error::Unknown("this storage has no canvas patch".into()))
    }

    /// 词条的 cell,按顺序。尚无 cell 的词条返回空,其正文仍是整篇
    /// `content`;不支持 cell 的存储返回 [`Error::Unknown`]。
    async fn search_cells(
        &self,
        _query: &str,
        _limit: usize,
        _offset: usize,
    ) -> Result<Vec<crate::cells::Cell>> {
        Ok(Vec::new())
    }

    async fn get_cell(&self, id: &str) -> Result<crate::cells::Cell> {
        Err(Error::NotFound(id.to_owned()))
    }

    async fn cell_references(&self, _id: &str) -> Result<Vec<crate::cells::CellReference>> {
        Ok(Vec::new())
    }

    async fn edit_cell_body(
        &self,
        id: &str,
        _kind: String,
        _expected_body: serde_json::Value,
        _content: String,
    ) -> Result<crate::cells::Cell> {
        Err(Error::NotFound(id.to_owned()))
    }

    async fn rename_cell(&self, id: &str, _title: &str) -> Result<crate::cells::Cell> {
        Err(Error::NotFound(id.to_owned()))
    }

    async fn reference_cell(&self, _entry: uuid::Uuid, id: &str) -> Result<()> {
        Err(Error::NotFound(id.to_owned()))
    }

    async fn list_cells(&self, id: uuid::Uuid) -> Result<Vec<crate::cells::Cell>> {
        let _ = id;
        Err(Error::Unknown("this storage has no cells".into()))
    }
    /// 整篇替换词条的 cell,并在同一事务里把 `content` 写成 cell 的投影、
    /// 重建索引、追加版本快照。没有 `id` 的 cell 分到新 id。
    async fn set_cells(
        &self,
        entry: KnowledgeEntryData,
        cells: &[crate::cells::CellInput],
    ) -> Result<()> {
        let _ = (entry, cells);
        Err(Error::Unknown("this storage has no cells".into()))
    }
    /// Returns true if any live entry has an `agent` cell referencing the
    /// given `agent_id` (or an unbound-id cell matching `agent_path`).
    async fn has_agent_cells(&self, agent_id: &str, agent_path: Option<&str>) -> Result<bool> {
        let _ = (agent_id, agent_path);
        Ok(false)
    }
    /// Sync the handle path and plain-text transcript of every `agent` cell
    /// referencing `agent_id` across live entries, re-projecting
    /// `entries.content` and re-indexing search/links without bumping `mtime`
    /// or appending version snapshots. Returns updated entry IDs.
    async fn sync_agent_cells(
        &self,
        agent_id: &str,
        agent_path: Option<&str>,
        transcript: &str,
    ) -> Result<Vec<String>> {
        let _ = (agent_id, agent_path, transcript);
        Ok(Vec::new())
    }
    /// Returns true if any live entry has an `acp` cell referencing the
    /// given ACP `session_id`.
    async fn has_acp_cells(&self, session_id: &str) -> Result<bool> {
        let _ = session_id;
        Ok(false)
    }
    /// Refresh the title, harness and plain-text transcript of every `acp`
    /// cell referencing `session_id`, with the same projection/search rules
    /// as [`WikiEntryStorage::sync_agent_cells`].
    async fn sync_acp_cells(
        &self,
        session_id: &str,
        body: &crate::cells::AcpBody,
    ) -> Result<Vec<String>> {
        let _ = (session_id, body);
        Ok(Vec::new())
    }
    /// 版本历史(新→旧),只有元信息;正文用
    /// [`WikiEntryStorage::get_version`] 取。
    async fn list_versions(&self, id: uuid::Uuid) -> Result<Vec<EntryVersionSummary>>;
    /// 取某版快照的词条数据。
    async fn get_version(&self, id: uuid::Uuid, version: i64) -> Result<KnowledgeEntryData>;

    async fn restore_version(&self, id: uuid::Uuid, version: i64) -> Result<()> {
        let mut entry = self.get_version(id, version).await?;
        let current = self.get_entry(id).await?;
        entry.mtime = chrono::Utc::now()
            .timestamp()
            .max(current.mtime.saturating_add(1));
        self.update_entry(entry).await
    }
}

/// 链接索引(有向邻接表)的读取。
///
/// 所有 batch 方法遵循同一契约:返回值与 `ids` 等长且下标对齐 ——
/// `result[i]` 是 `ids[i]` 这个词条的邻居列表;入参重复则结果重复,
/// 无边的 id 得到空桶,`ids` 为空时返回空。**回收站中的词条不作为
/// 邻居出现。**
#[async_trait]
pub trait WikiIndexStorage: Send + Sync {
    /// 指向 `ids` 中各词条的来源词条 id(谁链接到我)。
    async fn get_in_links_batch(&self, ids: &[String]) -> Result<Vec<Vec<String>>>;
    /// `ids` 中各词条指向的目标词条 id(我链接到谁)。
    async fn get_out_links_batch(&self, ids: &[String]) -> Result<Vec<Vec<String>>>;
    /// 提及:正文里以纯文本出现过该词条标题或任一别名(且尚未以
    /// wiki 链接指向它)的其他未删除词条 id,按 id 升序。这是补链
    /// (auto-link)的候选来源。
    async fn get_mentions(&self, id: &str) -> Result<Vec<String>>;
    /// 词条正文引用的文献键(pandoc `[@citekey]`,去重后按 citekey
    /// 字典序;回收站词条报 NotFound)。
    async fn get_citations(&self, id: &str) -> Result<Vec<String>>;
    /// 反查:引用了该文献键的未删除词条 id,按 id 升序。悬空键
    /// (文献尚未导入)照样可查 —— 这是"导入后谁在引用它"的钩子。
    async fn get_citing_entries(&self, citekey: &str) -> Result<Vec<String>>;
}

/// 全文检索能力:BM25,中英文混合分词(见 [`crate::search`])。
#[async_trait]
pub trait WikiSearchStorage: Send + Sync {
    /// 等价于 [`WikiSearchStorage::search_with_filter`] 加空过滤器。
    async fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>> {
        self.search_with_filter(query, limit, &SearchFilter::default())
            .await
    }
    /// 按 BM25 相关性降序返回至多 `limit` 个命中(回收站词条不参与,
    /// 统计口径同样只算未删除词条);空查询或 `limit == 0` 返回空。
    /// 同分以 entry_id 升序保证确定性。
    async fn search_with_filter(
        &self,
        query: &str,
        limit: usize,
        filter: &SearchFilter,
    ) -> Result<Vec<SearchHit>>;
}

/// 附件元数据(blob 本体在 [`crate::storage::blob::BlobStore`] 后端)。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AttachmentMeta {
    pub id: String,
    pub entry_id: String,
    /// 原始文件名(展示用;存储 key 与其无关)。
    pub filename: String,
    pub mime: String,
    pub size: i64,
    /// 内容 sha256(hex),上传完整性校验用。
    pub sha256: String,
    pub created_at: i64,
}

/// 附件能力:元数据落 sqlite,blob 走 [`crate::storage::blob::BlobStore`]。
///
/// 软删除不动附件(恢复即回来);`purge_entry` 无跨词条引用时连元数据与 blob 一起清。
#[async_trait]
pub trait WikiAttachmentStorage: Send + Sync {
    /// 为词条附加一张图像(`filename` 的扩展名决定 MIME,仅图像白名单;
    /// 词条须存在且未删除)。返回写入后的元数据。
    async fn attach_image(
        &self,
        entry_id: uuid::Uuid,
        filename: String,
        data: Vec<u8>,
    ) -> Result<AttachmentMeta>;
    /// Persist a new, immutable React/TSX demo attachment.
    async fn attach_demo(
        &self,
        entry_id: uuid::Uuid,
        filename: String,
        source: String,
    ) -> Result<AttachmentMeta>;
    /// Persist a new, immutable Excalidraw scene (`.excalidraw` JSON).
    async fn attach_excalidraw(
        &self,
        entry_id: uuid::Uuid,
        filename: String,
        source: String,
    ) -> Result<AttachmentMeta>;
    /// 词条的全部附件(按创建时间升序)。
    async fn list_attachments(&self, entry_id: uuid::Uuid) -> Result<Vec<AttachmentMeta>>;
    /// 取附件元数据与内容;附件不存在返回 [`Error::NotFound`]。
    async fn get_attachment(
        &self,
        entry_id: uuid::Uuid,
        attachment_id: uuid::Uuid,
    ) -> Result<(AttachmentMeta, Vec<u8>)>;
    /// 摘除附件(删元数据行 + 尽力删 blob);当前正文或保留版本仍引用时拒绝。
    /// 不存在是幂等 no-op。
    async fn detach_attachment(
        &self,
        entry_id: uuid::Uuid,
        attachment_id: uuid::Uuid,
    ) -> Result<()>;
}

/// 存储后端的组合 trait:同时提供词条存储、索引、检索与附件能力。
///
/// Rust 的 trait object 只允许「一个普通 trait + 任意多个 auto trait」,
/// 因此 `dyn WikiEntryStorage + WikiIndexStorage` 会被 E0225 拒绝。
/// 这里用 supertrait 把各能力合成单一 trait,`dyn WikiStorage` 就合法了。
pub trait WikiStorage:
    WikiEntryStorage + WikiIndexStorage + WikiSearchStorage + WikiAttachmentStorage
{
}

/// blanket impl:任何同时实现了全部基础 trait 的类型自动满足
/// `WikiStorage`,实现方无需再手写一遍 `impl WikiStorage for ...`。
impl<T: WikiEntryStorage + WikiIndexStorage + WikiSearchStorage + WikiAttachmentStorage> WikiStorage
    for T
{
}
