//! 词条正文由 cell 组成:cell 是事实来源,`content` 是投影。

use wiki::cells::{CellInput, project, rebuild};
use wiki::storage::turso_wiki_storage::TursoWikiStorage;
use wiki::storage::types::{
    KnowledgeEntryData, WikiAttachmentStorage, WikiEntryStorage, WikiIndexStorage,
    WikiSearchStorage,
};

fn entry(id: uuid::Uuid, title: &str, content: &str) -> KnowledgeEntryData {
    KnowledgeEntryData {
        id: id.to_string(),
        title: title.into(),
        alias: vec![],
        tags: vec![],
        content: content.into(),
        ctime: 1_000,
        mtime: 1_000,
    }
}

fn cell(kind: &str, content: &str) -> CellInput {
    CellInput {
        id: None,
        kind: kind.into(),
        content: content.into(),
        stored: false,
    }
}

#[tokio::test]
async fn empty_cells_keep_their_ids_and_can_be_filled_later() {
    let storage = TursoWikiStorage::open_in_memory().await.unwrap();
    let id = uuid::Uuid::new_v4();
    storage.create_entry(entry(id, "Note", "")).await.unwrap();

    let markdown = serde_json::json!("");
    let plan = serde_json::json!({"steps": [], "notes": ""});
    let inputs = [("md", markdown), ("plan", plan)].map(|(kind, body)| {
        let content = wiki::cells::encode_json(kind, &body).unwrap().unwrap();
        cell(kind, &content)
    });
    let current = storage.get_entry(id).await.unwrap();
    storage.set_cells(current, &inputs).await.unwrap();

    let saved = storage.list_cells(id).await.unwrap();
    assert_eq!(saved.len(), 2);
    assert_ne!(saved[0].id, saved[1].id);
    assert_eq!(saved[0].kind, "md");
    assert_eq!(saved[1].kind, "plan");
    let current = storage.get_entry(id).await.unwrap();
    assert!(current.content.is_empty());

    let mut inputs = inputs;
    for (input, saved) in inputs.iter_mut().zip(&saved) {
        input.id = Some(saved.id.clone());
    }
    inputs[0].content = "正文".into();
    storage.set_cells(current, &inputs).await.unwrap();

    let updated = storage.list_cells(id).await.unwrap();
    assert_eq!(updated[0].id, saved[0].id);
    assert_eq!(updated[1], saved[1]);
    assert_eq!(storage.get_entry(id).await.unwrap().content, "正文");
}

#[tokio::test]
async fn saving_cells_projects_them_into_the_entry_body() {
    let storage = TursoWikiStorage::open_in_memory().await.unwrap();
    let id = uuid::Uuid::new_v4();
    // An entry created the old way has a body and no cells.
    let target = uuid::Uuid::new_v4();
    storage
        .create_entry(entry(id, "Note", "旧正文"))
        .await
        .unwrap();
    storage
        .create_entry(entry(target, "Target", ""))
        .await
        .unwrap();
    assert!(storage.list_cells(id).await.unwrap().is_empty());

    let mut current = storage.get_entry(id).await.unwrap();
    current.mtime += 1;
    storage
        .set_cells(
            current,
            &[cell("md", "开头"), cell("plan", "- [ ] 复核 [[Target]]\n")],
        )
        .await
        .unwrap();
    let saved = storage.get_entry(id).await.unwrap();
    // The projection trims each cell.
    assert_eq!(saved.content, "开头\n\n- [ ] 复核 [[Target]]");
    let cells = storage.list_cells(id).await.unwrap();
    assert_eq!(cells.len(), 2);
    assert_eq!(cells[1].kind, "plan");
    assert_eq!(cells[1].position, 1);
    // Search and links read the projection, as for any other entry.
    assert_eq!(
        storage
            .get_out_links_batch(&[id.to_string()])
            .await
            .unwrap()[0],
        vec![target.to_string()]
    );
    assert_eq!(
        storage.search("开头", 5).await.unwrap()[0].entry_id,
        id.to_string()
    );
}

#[tokio::test]
async fn a_whole_body_edit_keeps_plan_cells_and_metadata_edits_keep_everything() {
    let storage = TursoWikiStorage::open_in_memory().await.unwrap();
    let id = uuid::Uuid::new_v4();
    storage.create_entry(entry(id, "Note", "")).await.unwrap();
    storage
        .set_cells(
            storage.get_entry(id).await.unwrap(),
            &[
                cell("md", "开头"),
                cell("plan", "- [ ] 复核 [[Note]]\n"),
                cell("md", "结尾"),
            ],
        )
        .await
        .unwrap();
    let plan_id = storage.list_cells(id).await.unwrap()[1].id.clone();

    // Renaming only touches metadata: cells stay exactly as they are.
    let mut renamed = storage.get_entry(id).await.unwrap();
    renamed.title = "Renamed".into();
    storage.update_entry(renamed).await.unwrap();
    assert_eq!(storage.list_cells(id).await.unwrap().len(), 3);

    // A whole-body save (the old editor, an agent tool, a version restore)
    // keeps the plan cell and re-splits the Markdown around it.
    let mut edited = storage.get_entry(id).await.unwrap();
    edited.content = "新的开头\n\n- [ ] 复核 [[Note]]\n".to_string();
    storage.update_entry(edited).await.unwrap();
    let cells = storage.list_cells(id).await.unwrap();
    let shape: Vec<(&str, bool)> = cells
        .iter()
        .map(|cell| (cell.kind.as_str(), cell.id == plan_id))
        .collect();
    assert_eq!(shape, vec![("md", false), ("plan", true)]);

    // A rejected save leaves the cells and the body untouched.
    let before = storage.list_cells(id).await.unwrap();
    let mut bad = storage.get_entry(id).await.unwrap();
    bad.mtime += 1;
    assert!(
        storage
            .set_cells(bad, &[cell("spreadsheet", "{}")])
            .await
            .is_err()
    );
    assert_eq!(storage.list_cells(id).await.unwrap(), before);

    // Purging removes the cells with the entry.
    storage.delete_entry(id).await.unwrap();
    storage.purge_entry(id).await.unwrap();
    assert!(storage.list_cells(id).await.unwrap().is_empty());
}

#[test]
fn stored_cells_stay_out_of_the_body_and_survive_whole_body_edits() {
    let cells = vec![wiki::cells::Cell {
        id: "m".into(),
        position: 0,
        kind: "md".into(),
        content: "正文".into(),
        stored: false,
    }];
    assert_eq!(project(&cells), "正文");
    assert_eq!(
        rebuild(&cells, &ENTRY.to_string(), "正文", &[])[0]
            .id
            .as_deref(),
        Some("m")
    );
}

const ENTRY: uuid::Uuid = uuid::Uuid::from_u128(0x1111_1111_1111_4111_8111_111111111111);

fn image_ref(attachment: &uuid::Uuid, name: &str) -> String {
    wiki::attachments::markdown_ref(&ENTRY.to_string(), &attachment.to_string(), name)
}

/// Open the same file again: schema work, including the one-time move of
/// attachments into cells, runs at open.
async fn reopen(path: &std::path::Path) -> TursoWikiStorage {
    TursoWikiStorage::open(path.to_str().unwrap())
        .await
        .unwrap()
        // The bytes live in the blob store; which store it is does not matter here.
        .with_blob_store(wiki::storage::blob::MemoryBlobStore::new())
}

#[tokio::test]
async fn attachments_become_cells_once_and_only_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wiki.db");
    let storage = reopen(&path).await;
    storage
        .create_entry(KnowledgeEntryData {
            id: ENTRY.to_string(),
            title: "图与演示".into(),
            alias: vec![],
            tags: vec![],
            content: String::new(),
            ctime: 1_000,
            mtime: 1_000,
        })
        .await
        .unwrap();
    // The signature is what the storage validates; the bytes themselves are opaque here.
    let png: Vec<u8> = b"\x89PNG\r\n\x1a\n0123456789abcdef".to_vec();
    let plot = storage
        .attach_image(ENTRY, "plot.png".into(), png.clone())
        .await
        .unwrap();
    let loose = storage
        .attach_image(ENTRY, "loose.png".into(), png)
        .await
        .unwrap();
    let slider = storage
        .attach_demo(ENTRY, "Slider.tsx".into(), DEMO_SOURCE.to_string())
        .await
        .unwrap();
    let plot_id = uuid::Uuid::parse_str(&plot.id).unwrap();
    let demo_ref =
        wiki::attachments::demo_markdown_ref(&ENTRY.to_string(), &slider.id, "Slider.tsx");
    let mut current = storage.get_entry(ENTRY).await.unwrap();
    current.content = format!(
        "# 图与演示\n\n句子里有一张图 {} 还要继续。\n\n{}\n\n{}\n\n结尾",
        image_ref(&plot_id, "plot.png"),
        image_ref(&plot_id, "plot.png"),
        demo_ref
    );
    storage.update_entry(current).await.unwrap();
    drop(storage);

    let storage = reopen(&path).await;
    let cells = storage.list_cells(ENTRY).await.unwrap();
    let shape: Vec<(&str, bool)> = cells
        .iter()
        .map(|cell| (cell.kind.as_str(), cell.stored))
        .collect();
    assert_eq!(
        shape,
        vec![
            ("md", false),
            ("image", false),
            ("demo", false),
            ("md", false),
            // The inline image's own cell, then `loose.png`, which the body never names.
            ("image", true),
            ("image", true),
        ],
        "the standalone image and the demo take their place in the flow"
    );
    assert_eq!(cells[1].content, image_ref(&plot_id, "plot.png"));
    assert_eq!(cells[3].content, "结尾");
    let body = storage.get_entry(ENTRY).await.unwrap().content;
    assert!(
        body.starts_with("# 图与演示\n\n句子里有一张图 ![plot.png]"),
        "{body}"
    );
    assert_eq!(body, project(&cells));
    assert!(body.ends_with("结尾"), "{body}");

    // Opening again changes nothing.
    let ids: Vec<String> = cells.iter().map(|cell| cell.id.clone()).collect();
    drop(storage);
    let storage = reopen(&path).await;
    let again = storage.list_cells(ENTRY).await.unwrap();
    assert_eq!(
        again.iter().map(|cell| cell.id.clone()).collect::<Vec<_>>(),
        ids
    );
    assert_ne!(again[5].id, loose.id, "a cell is not its attachment row");
    assert!(
        again[5].content.contains(&loose.id),
        "but the stored cell names the attachment it owns"
    );
}

const DEMO_SOURCE: &str = "export default function Slider() { return null; }\n";
