//! TursoWikiStorage 集成测试:内存库验证语义,文件库验证多进程 WAL
//! 双开(与生产同款打开路径)。

use wiki::storage::error::Error;
use wiki::storage::turso_wiki_storage::TursoWikiStorage;
use wiki::storage::types::{KnowledgeEntryData, ListFilter, WikiEntryStorage, WikiIndexStorage};

fn entry(id: uuid::Uuid, title: &str) -> KnowledgeEntryData {
    KnowledgeEntryData {
        id: id.to_string(),
        title: title.to_string(),
        alias: vec![format!("alias-of-{title}")],
        tags: vec![],
        content: format!("# {title}\n\nbody"),
        ctime: 1_000,
        mtime: 1_000,
    }
}

#[tokio::test]
async fn entry_crud_roundtrip() {
    let storage = TursoWikiStorage::open_in_memory().await.unwrap();
    let id = uuid::Uuid::new_v4();
    let mut e = entry(id, "Home");
    storage.create_entry(e.clone()).await.unwrap();

    let got = storage.get_entry(id).await.unwrap();
    assert_eq!(got.id, e.id);
    assert_eq!(got.title, "Home");
    assert_eq!(got.alias, vec!["alias-of-Home".to_string()]);
    assert_eq!(got.ctime, 1_000);

    e.content = "rewritten".to_string();
    e.mtime = 2_000;
    storage.update_entry(e).await.unwrap();
    let got = storage.get_entry(id).await.unwrap();
    assert_eq!(got.content, "rewritten");
    assert_eq!(got.mtime, 2_000);

    storage.delete_entry(id).await.unwrap();
    assert!(matches!(
        storage.get_entry(id).await,
        Err(Error::NotFound(_))
    ));
}

#[tokio::test]
async fn update_missing_entry_is_not_found() {
    let storage = TursoWikiStorage::open_in_memory().await.unwrap();
    let id = uuid::Uuid::new_v4();
    assert!(matches!(
        storage.update_entry(entry(id, "Ghost")).await,
        Err(Error::NotFound(_))
    ));
}

#[tokio::test]
async fn duplicate_title_is_rejected_with_occupant() {
    let storage = TursoWikiStorage::open_in_memory().await.unwrap();
    let first = uuid::Uuid::new_v4();
    storage.create_entry(entry(first, "Same")).await.unwrap();

    // 创建撞名:类型化错误携带占用者 id。
    let err = storage
        .create_entry(entry(uuid::Uuid::new_v4(), "Same"))
        .await
        .unwrap_err();
    match err {
        Error::DuplicateTitle { title, existing_id } => {
            assert_eq!(title, "Same");
            assert_eq!(existing_id, first.to_string());
        }
        other => panic!("expected DuplicateTitle, got {other:?}"),
    }

    // 重命名撞名:同样携带占用者 id;重命名为自身现名允许。
    let second = uuid::Uuid::new_v4();
    storage.create_entry(entry(second, "Other")).await.unwrap();
    let err = storage
        .update_entry(entry(first, "Other"))
        .await
        .unwrap_err();
    assert!(matches!(err, Error::DuplicateTitle { .. }));
    storage.update_entry(entry(first, "Same")).await.unwrap();
}

#[tokio::test]
async fn title_is_trimmed_and_whitespace_only_rejected() {
    let storage = TursoWikiStorage::open_in_memory().await.unwrap();
    let id = uuid::Uuid::new_v4();

    // 首尾空白写入时被 trim,读回是干净标题。
    storage.create_entry(entry(id, "  Home  ")).await.unwrap();
    assert_eq!(storage.get_entry(id).await.unwrap().title, "Home");

    // trim 后才判重:空白变体不会再绕出双胞胎。
    assert!(matches!(
        storage
            .create_entry(entry(uuid::Uuid::new_v4(), " Home "))
            .await,
        Err(Error::DuplicateTitle { .. })
    ));

    // 全空白标题直接拒绝;批量里混入同样整批拒绝。
    assert!(matches!(
        storage
            .create_entry(entry(uuid::Uuid::new_v4(), "   "))
            .await,
        Err(Error::EmptyTitle)
    ));
    let good = entry(uuid::Uuid::new_v4(), "Fresh");
    let bad = entry(uuid::Uuid::new_v4(), "\t\n");
    assert!(matches!(
        storage.update_entry_batch(&[good, bad]).await,
        Err(Error::EmptyTitle)
    ));
}

#[tokio::test]
async fn batch_get_preserves_input_order_and_dedups() {
    let storage = TursoWikiStorage::open_in_memory().await.unwrap();
    let a = uuid::Uuid::new_v4();
    let b = uuid::Uuid::new_v4();
    let c = uuid::Uuid::new_v4();
    for (id, title) in [(a, "A"), (b, "B"), (c, "C")] {
        storage.create_entry(entry(id, title)).await.unwrap();
    }

    // 顺序跟随入参;重复 id 只出现一次。
    let got = storage.get_entry_batch(vec![c, a, c]).await.unwrap();
    let titles: Vec<&str> = got.iter().map(|e| e.title.as_str()).collect();
    assert_eq!(titles, vec!["C", "A"]);

    // 未命中的 id 被跳过,不影响其余结果。
    let got = storage
        .get_entry_batch(vec![b, uuid::Uuid::new_v4()])
        .await
        .unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].title, "B");

    // 空入参返回空。
    assert!(storage.get_entry_batch(vec![]).await.unwrap().is_empty());
}

#[tokio::test]
async fn batch_update_rolls_back_on_failure() {
    let storage = TursoWikiStorage::open_in_memory().await.unwrap();
    let a = uuid::Uuid::new_v4();
    let b = uuid::Uuid::new_v4();
    let mut ea = entry(a, "A");
    storage.create_entry(ea.clone()).await.unwrap();
    storage.create_entry(entry(b, "B")).await.unwrap();

    // 第一条合法更新,第二条 title 撞占用 → 整批回滚。
    ea.title = "A2".to_string();
    ea.mtime = 5_000;
    let eb = entry(b, "A2");
    assert!(matches!(
        storage.update_entry_batch(&[ea.clone(), eb]).await,
        Err(Error::DuplicateTitle { .. })
    ));

    let got = storage.get_entry(a).await.unwrap();
    assert_eq!(got.title, "A");
    assert_eq!(got.mtime, 1_000);

    // 空批是 no-op。
    storage.update_entry_batch(&[]).await.unwrap();
}

#[tokio::test]
async fn out_links_replace_and_in_links_mirror() {
    let storage = TursoWikiStorage::open_in_memory().await.unwrap();
    let a = uuid::Uuid::new_v4();
    let b = uuid::Uuid::new_v4();
    let c = uuid::Uuid::new_v4();
    for (id, title) in [(a, "A"), (b, "B"), (c, "C")] {
        storage.create_entry(entry(id, title)).await.unwrap();
    }

    // 重复目标去重。
    storage
        .replace_out_links(
            &a.to_string(),
            &[b.to_string(), c.to_string(), b.to_string()],
        )
        .await
        .unwrap();
    storage
        .replace_out_links(&b.to_string(), &[c.to_string()])
        .await
        .unwrap();

    // 桶内按值排序,期望值同样排序后比较。
    let mut expected_a = vec![b.to_string(), c.to_string()];
    expected_a.sort();
    let out = storage
        .get_out_links_batch(&[a.to_string(), b.to_string(), a.to_string()])
        .await
        .unwrap();
    assert_eq!(
        out,
        vec![expected_a.clone(), vec![c.to_string()], expected_a]
    );

    let mut expected_c_in = vec![a.to_string(), b.to_string()];
    expected_c_in.sort();
    let inn = storage
        .get_in_links_batch(&[c.to_string(), a.to_string()])
        .await
        .unwrap();
    assert_eq!(inn, vec![expected_c_in, vec![]]);

    // 覆盖式重写:旧边消失。
    storage
        .replace_out_links(&a.to_string(), &[b.to_string()])
        .await
        .unwrap();
    let out = storage.get_out_links_batch(&[a.to_string()]).await.unwrap();
    assert_eq!(out, vec![vec![b.to_string()]]);

    // 空入参返回空。
    assert!(storage.get_out_links_batch(&[]).await.unwrap().is_empty());
    assert!(storage.get_in_links_batch(&[]).await.unwrap().is_empty());
}

#[tokio::test]
async fn delete_entry_prunes_links_both_directions() {
    let storage = TursoWikiStorage::open_in_memory().await.unwrap();
    let a = uuid::Uuid::new_v4();
    let b = uuid::Uuid::new_v4();
    for (id, title) in [(a, "A"), (b, "B")] {
        storage.create_entry(entry(id, title)).await.unwrap();
    }
    storage
        .replace_out_links(&a.to_string(), &[b.to_string()])
        .await
        .unwrap();

    storage.delete_entry(b).await.unwrap();

    // a 的出边随 b 的删除被清掉;删除不存在的 id 是幂等 no-op。
    let out = storage.get_out_links_batch(&[a.to_string()]).await.unwrap();
    assert_eq!(out, vec![Vec::<String>::new()]);
    storage.delete_entry(b).await.unwrap();
}

#[tokio::test]
async fn file_storage_supports_concurrent_handles() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("wiki.db").to_string_lossy().to_string();

    // 两个实例同时持有同一文件(daemon + TUI 的单进程内缩影),schema
    // 幂等初始化跑两遍。
    let writer = TursoWikiStorage::open(&path).await.unwrap();
    let reader = TursoWikiStorage::open(&path).await.unwrap();

    let id = uuid::Uuid::new_v4();
    writer.create_entry(entry(id, "Shared")).await.unwrap();

    let got = reader.get_entry(id).await.unwrap();
    assert_eq!(got.title, "Shared");
    assert_eq!(got.alias, vec!["alias-of-Shared".to_string()]);
}

fn wal_size(db: &std::path::Path) -> u64 {
    std::fs::metadata(db.with_extension("db-wal"))
        .map(|meta| meta.len())
        .unwrap_or(0)
}

/// The engine's WAL index only holds so many frames, so a WAL left behind by
/// an earlier run is folded back into the database when the file is opened.
#[tokio::test]
async fn opening_folds_the_wal_back_into_the_database() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("wiki.db");
    let path = db.to_string_lossy().to_string();

    let storage = TursoWikiStorage::open(&path).await.unwrap();
    storage
        .create_entry(entry(uuid::Uuid::new_v4(), "Only in the WAL"))
        .await
        .unwrap();
    drop(storage);
    let size = wal_size(&db);
    assert!(
        size > 32,
        "the entry's frames are still in the WAL ({size} bytes)"
    );

    TursoWikiStorage::open(&path).await.unwrap();
    // A fresh WAL is empty, or holds nothing but its header.
    assert!(
        wal_size(&db) <= 32,
        "the WAL was folded back and started over"
    );
}

/// A database from before `wiki://` URIs produced links: each entry is
/// backfilled on its own, and the migration is recorded once.
#[tokio::test]
async fn wiki_uri_links_are_backfilled_for_an_older_database() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("wiki.db").to_string_lossy().to_string();

    let storage = TursoWikiStorage::open(&path).await.unwrap();
    let target = uuid::Uuid::new_v4();
    let source = uuid::Uuid::new_v4();
    let untouched = uuid::Uuid::new_v4();
    storage.create_entry(entry(target, "Target")).await.unwrap();
    let mut data = entry(source, "Source");
    data.content = "A [link](wiki://Target) and [another](wiki://Target)".to_string();
    storage.create_entry(data).await.unwrap();
    storage
        .create_entry(entry(untouched, "Untouched"))
        .await
        .unwrap();
    let links = || async {
        storage
            .get_out_links_batch(&[source.to_string(), untouched.to_string()])
            .await
            .unwrap()
    };
    assert_eq!(links().await, vec![vec![target.to_string()], vec![]]);
    drop(storage);

    // What such a database looks like: the link was never written, and the
    // migration is not on record.
    let raw = turso::Builder::new_local(&path)
        .experimental_multiprocess_wal(true)
        .build()
        .await
        .unwrap()
        .connect()
        .unwrap();
    raw.execute("DELETE FROM entry_links", ()).await.unwrap();
    raw.execute(
        "DELETE FROM wiki_schema_migrations WHERE name = 'wiki-uri-links'",
        (),
    )
    .await
    .unwrap();
    drop(raw);

    let storage = TursoWikiStorage::open(&path).await.unwrap();
    assert_eq!(
        storage
            .get_out_links_batch(&[source.to_string(), untouched.to_string()])
            .await
            .unwrap(),
        vec![vec![target.to_string()], vec![]],
        "the URI link is back, once, and only where the entry has one"
    );
    let recorded = turso::Builder::new_local(&path)
        .experimental_multiprocess_wal(true)
        .build()
        .await
        .unwrap()
        .connect()
        .unwrap()
        .query(
            "SELECT count(*) FROM wiki_schema_migrations WHERE name = 'wiki-uri-links'",
            (),
        )
        .await
        .unwrap()
        .next()
        .await
        .unwrap()
        .unwrap()
        .get::<i64>(0)
        .unwrap();
    assert_eq!(recorded, 1);
}

#[tokio::test]
async fn list_entries_browses_without_query() {
    let storage = TursoWikiStorage::open_in_memory().await.unwrap();
    let a = uuid::Uuid::new_v4();
    let b = uuid::Uuid::new_v4();
    let c = uuid::Uuid::new_v4();
    let mut ea = entry(a, "旧");
    ea.mtime = 1_000;
    let mut eb = entry(b, "新");
    eb.mtime = 3_000;
    let mut ec = entry(c, "中标");
    ec.tags = vec!["gwas".to_string(), "methods".to_string()];
    ec.mtime = 2_000;
    for e in [&ea, &eb, &ec] {
        storage.create_entry(e.clone()).await.unwrap();
    }

    // 默认:mtime 降序,全部元数据、无正文。
    let all = storage
        .list_entries(&ListFilter {
            limit: 10,
            ..Default::default()
        })
        .await
        .unwrap();
    let titles: Vec<&str> = all.iter().map(|s| s.title.as_str()).collect();
    assert_eq!(titles, vec!["新", "中标", "旧"]);
    assert!(all.iter().all(|s| !s.id.is_empty()));
    assert_eq!(all[1].tags, vec!["gwas".to_string(), "methods".to_string()]);

    // 标签 AND:单标签命中;双标签命中;不相关标签为空。
    let by_tag = async |tags: &[&str]| {
        storage
            .list_entries(&ListFilter {
                tags: tags.iter().map(|t| t.to_string()).collect(),
                limit: 10,
                ..Default::default()
            })
            .await
            .unwrap()
            .iter()
            .map(|s| s.title.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(by_tag(&["gwas"]).await, vec!["中标".to_string()]);
    assert_eq!(by_tag(&["gwas", "methods"]).await, vec!["中标".to_string()]);
    assert_eq!(by_tag(&["gwas", "missing"]).await, Vec::<String>::new());

    // mtime 窗口。
    let window = storage
        .list_entries(&ListFilter {
            mtime_since: Some(1_500),
            limit: 10,
            ..Default::default()
        })
        .await
        .unwrap();
    let titles: Vec<&str> = window.iter().map(|s| s.title.as_str()).collect();
    assert_eq!(titles, vec!["新", "中标"]);

    // 分页:offset 跳过、limit 截断;limit=0 空。
    let page = storage
        .list_entries(&ListFilter {
            limit: 1,
            offset: 1,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(page[0].title, "中标");
    assert!(
        storage
            .list_entries(&ListFilter {
                limit: 0,
                ..Default::default()
            })
            .await
            .unwrap()
            .is_empty()
    );

    // 回收站词条不出现。
    storage.delete_entry(b).await.unwrap();
    let all = storage
        .list_entries(&ListFilter {
            limit: 10,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(all.len(), 2);

    // 标签 trim 容错。
    assert_eq!(by_tag(&["  gwas  "]).await, vec!["中标".to_string()]);
}

// ─────────────────────── 图像附件(blob 后端) ───────────────────────

mod attachments {
    use super::*;
    use wiki::storage::blob::MemoryBlobStore;
    use wiki::storage::types::WikiAttachmentStorage;

    async fn storage_with_blobs() -> (TursoWikiStorage, std::sync::Arc<MemoryBlobStore>) {
        let blobs = MemoryBlobStore::new();
        let storage = TursoWikiStorage::open_in_memory()
            .await
            .unwrap()
            .with_blob_store(blobs.clone());
        (storage, blobs)
    }

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nfake-bytes";

    #[tokio::test]
    async fn attach_list_get_roundtrip() {
        let (storage, _blobs) = storage_with_blobs().await;
        let id = uuid::Uuid::new_v4();
        storage.create_entry(entry(id, "有图词条")).await.unwrap();

        let meta = storage
            .attach_image(id, "plot.png".to_string(), PNG.to_vec())
            .await
            .unwrap();
        assert_eq!(meta.mime, "image/png");
        assert_eq!(meta.size, PNG.len() as i64);
        assert_eq!(meta.sha256.len(), 64);

        let list = storage.list_attachments(id).await.unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].filename, "plot.png");

        let (got, bytes) = storage
            .get_attachment(id, meta.id.parse().unwrap())
            .await
            .unwrap();
        assert_eq!(got.id, meta.id);
        assert_eq!(bytes, PNG);
    }

    #[tokio::test]
    async fn attach_rejects_non_images_and_missing_entries() {
        let (storage, _blobs) = storage_with_blobs().await;
        let id = uuid::Uuid::new_v4();
        storage.create_entry(entry(id, "词条")).await.unwrap();

        // 非图像扩展名。
        assert!(
            storage
                .attach_image(id, "notes.txt".to_string(), b"x".to_vec())
                .await
                .is_err()
        );
        // 词条不存在 / 已软删。
        assert!(
            storage
                .attach_image(uuid::Uuid::new_v4(), "a.png".to_string(), PNG.to_vec())
                .await
                .is_err()
        );
        storage.delete_entry(id).await.unwrap();
        assert!(
            storage
                .attach_image(id, "a.png".to_string(), PNG.to_vec())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn detach_is_idempotent_and_drops_blob() {
        let (storage, blobs) = storage_with_blobs().await;
        let id = uuid::Uuid::new_v4();
        storage.create_entry(entry(id, "词条")).await.unwrap();
        let meta = storage
            .attach_image(id, "a.png".to_string(), PNG.to_vec())
            .await
            .unwrap();
        let attachment_id = meta.id.parse().unwrap();
        assert_eq!(blobs.keys().await.len(), 1);

        storage.detach_attachment(id, attachment_id).await.unwrap();
        // blob 已清;附件不可取。
        assert!(blobs.keys().await.is_empty());
        assert!(storage.get_attachment(id, attachment_id).await.is_err());
        // 幂等。
        storage.detach_attachment(id, attachment_id).await.unwrap();
    }

    #[tokio::test]
    async fn purge_scrubs_attachments_and_blobs() {
        let (storage, blobs) = storage_with_blobs().await;
        let id = uuid::Uuid::new_v4();
        storage.create_entry(entry(id, "将删词条")).await.unwrap();
        storage
            .attach_image(id, "one.png".to_string(), PNG.to_vec())
            .await
            .unwrap();
        storage
            .attach_image(id, "two.png".to_string(), PNG.to_vec())
            .await
            .unwrap();
        assert_eq!(blobs.keys().await.len(), 2);

        storage.delete_entry(id).await.unwrap();
        // 软删不动附件(恢复即回来)。
        assert_eq!(storage.list_attachments(id).await.unwrap().len(), 2);

        storage.purge_entry(id).await.unwrap();
        assert!(storage.list_attachments(id).await.unwrap().is_empty());
        assert!(blobs.keys().await.is_empty());
    }

    #[tokio::test]
    async fn attach_without_blob_backend_is_rejected() {
        let storage = TursoWikiStorage::open_in_memory().await.unwrap();
        let id = uuid::Uuid::new_v4();
        storage.create_entry(entry(id, "词条")).await.unwrap();
        assert!(
            storage
                .attach_image(id, "a.png".to_string(), PNG.to_vec())
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn image_references_protect_current_history_and_cross_entry_purge() {
    use wiki::storage::{blob::MemoryBlobStore, types::WikiAttachmentStorage};
    let blobs = MemoryBlobStore::new();
    let storage = TursoWikiStorage::open_in_memory()
        .await
        .unwrap()
        .with_blob_store(blobs.clone());
    let owner = uuid::Uuid::new_v4();
    let source = uuid::Uuid::new_v4();
    storage
        .create_entry(entry(owner, "图片来源"))
        .await
        .unwrap();
    let meta = storage
        .attach_image(owner, "plot.png".into(), b"\x89PNG\r\n\x1a\nfake".to_vec())
        .await
        .unwrap();
    let image = meta.id.parse().unwrap();
    let mut document = entry(source, "引用图片");
    document.content = wiki::attachments::markdown_ref(&owner.to_string(), &meta.id, "plot.png");
    storage.create_entry(document.clone()).await.unwrap();
    assert!(matches!(
        storage.detach_attachment(owner, image).await,
        Err(Error::AttachmentInUse(_))
    ));
    document.content = "已移除图片".into();
    storage.update_entry(document).await.unwrap();
    // The old snapshot still owns a reference, including when its document is in the recycle bin.
    storage.delete_entry(source).await.unwrap();
    let error = storage
        .detach_attachment(owner, image)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("历史版本"), "{error}");
    storage.delete_entry(owner).await.unwrap();
    assert!(matches!(
        storage.purge_entry(owner).await,
        Err(Error::AttachmentInUse(_))
    ));
    assert!(storage.get_attachment(owner, image).await.is_ok());
    assert_eq!(blobs.keys().await.len(), 1);
    storage.purge_entry(source).await.unwrap();
    storage.purge_entry(owner).await.unwrap();
    assert!(blobs.keys().await.is_empty());
}

#[tokio::test]
async fn own_history_blocks_detach_but_allows_purging_whole_entry() {
    use wiki::storage::{blob::MemoryBlobStore, types::WikiAttachmentStorage};
    let storage = TursoWikiStorage::open_in_memory()
        .await
        .unwrap()
        .with_blob_store(MemoryBlobStore::new());
    let owner = uuid::Uuid::new_v4();
    let mut document = entry(owner, "历史图片");
    storage.create_entry(document.clone()).await.unwrap();
    let meta = storage
        .attach_image(owner, "plot.png".into(), b"\x89PNG\r\n\x1a\nfake".to_vec())
        .await
        .unwrap();
    document.content = format!("![legacy](wiki-attach://{}/plot.png)", meta.id);
    storage.update_entry(document.clone()).await.unwrap();
    document.content.clear();
    storage.update_entry(document).await.unwrap();
    assert!(matches!(
        storage
            .detach_attachment(owner, meta.id.parse().unwrap())
            .await,
        Err(Error::AttachmentInUse(_))
    ));
    let restored = storage.get_version(owner, 2).await.unwrap();
    storage.update_entry(restored).await.unwrap();
    assert!(
        storage
            .get_attachment(owner, meta.id.parse().unwrap())
            .await
            .is_ok()
    );
    storage.delete_entry(owner).await.unwrap();
    storage.purge_entry(owner).await.unwrap();
}
