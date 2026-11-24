use crate::storage::types::KnowledgeEntryData;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize)]
pub struct KnowledgeEntry {
    pub id: uuid::Uuid,
    pub title: String,
    pub alias: Vec<String>,
    pub content: String,
    pub ctime: DateTime<Utc>,
    pub mtime: DateTime<Utc>,
    pub in_links: Vec<uuid::Uuid>,
    pub out_links: Vec<uuid::Uuid>,
}

/// 改名时正文被改写(`[[旧标题]]` → `[[新标题]]`)的引用方词条。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RewrittenLinkSource {
    pub id: String,
    /// 改写时的词条标题(引用方自己的标题,不是改名词条的新旧标题)。
    pub title: String,
}

/// 一次元数据更新(含改名)的结果。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct UpdateMetaOutcome {
    /// 写入后的词条(存储层规范化后的值:标题已 trim,别名/标签去重)。
    pub entry: KnowledgeEntryData,
    /// 因改名而正文被改写的引用方;未改名或无人引用时为空。
    pub rewrote_links_in: Vec<RewrittenLinkSource>,
}

impl UpdateMetaOutcome {
    pub fn renamed_count(&self) -> usize {
        self.rewrote_links_in.len()
    }
}
