//! 词条正文由 cell 组成:cell 是事实来源,`content` 是投影。

use wiki::cells::{CellInput, project, reconcile};
use wiki::storage::turso_wiki_storage::TursoWikiStorage;
use wiki::storage::types::{
    KnowledgeEntryData, WikiEntryStorage, WikiIndexStorage, WikiSearchStorage,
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
    storage.create_entry(entry(target, "Target", "")).await.unwrap();
    assert!(storage.list_cells(id).await.unwrap().is_empty());

    let mut current = storage.get_entry(id).await.unwrap();
    current.mtime += 1;
    storage
        .set_cells(
            current,
            &[
                cell("md", "开头"),
                cell("plan", "- [ ] 复核 [[Target]]\n"),
            ],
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
        storage.get_out_links_batch(&[id.to_string()]).await.unwrap()[0],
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
fn the_projection_and_the_reconcile_rule_agree_offline() {
    let cells = vec![wiki::cells::Cell {
        id: "m".into(),
        position: 0,
        kind: "md".into(),
        content: "正文".into(),
    }];
    assert_eq!(project(&cells), "正文");
    assert_eq!(reconcile(&cells, "正文")[0].id.as_deref(), Some("m"));
}
