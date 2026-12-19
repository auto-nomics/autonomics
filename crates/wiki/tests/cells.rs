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
        layout: Default::default(),
    }
}

#[tokio::test]
async fn empty_cells_keep_their_ids_and_can_be_filled_later() {
    let storage = TursoWikiStorage::open_in_memory().await.unwrap();
    let id = uuid::Uuid::new_v4();
    storage.create_entry(entry(id, "Note", "")).await.unwrap();

    let empty = [
        ("md", serde_json::json!("")),
        ("plan", serde_json::json!({"steps": [], "notes": ""})),
        (
            "image",
            serde_json::json!({"entry_id": "", "attachment_id": "", "filename": ""}),
        ),
        (
            "demo",
            serde_json::json!({"entry_id": "", "attachment_id": "", "filename": ""}),
        ),
        ("quiz", serde_json::Value::Null),
        (
            "agent",
            serde_json::json!({"agent_id": "", "agent_path": ""}),
        ),
        (
            "acp",
            serde_json::json!({"session_id": "", "title": "", "harness_id": "", "harness_name": ""}),
        ),
    ];
    let inputs: Vec<CellInput> = empty
        .iter()
        .map(|(kind, body)| {
            let content = wiki::cells::encode_json(kind, body).unwrap().unwrap();
            cell(kind, &content)
        })
        .collect();
    let current = storage.get_entry(id).await.unwrap();
    storage.set_cells(current, &inputs).await.unwrap();

    let saved = storage.list_cells(id).await.unwrap();
    assert_eq!(saved.len(), 7);
    assert_eq!(
        saved.iter().map(|c| c.kind.as_str()).collect::<Vec<_>>(),
        vec!["md", "plan", "image", "demo", "quiz", "agent", "acp"]
    );
    let unique_ids: std::collections::HashSet<&str> = saved.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(unique_ids.len(), 7);
    for cell in &saved {
        assert_eq!(
            wiki::cells::CellBody::parse(&cell.kind, &cell.content)
                .unwrap()
                .kind(),
            cell.kind
        );
    }
    let current = storage.get_entry(id).await.unwrap();
    assert!(current.content.is_empty());

    let mut inputs = inputs;
    for (input, saved) in inputs.iter_mut().zip(&saved) {
        input.id = Some(saved.id.clone());
    }
    inputs[0].content = "正文".into();
    inputs[4].content = wiki::cells::encode_json(
        "quiz",
        &serde_json::json!({
            "_id": "q1",
            "type": "A1",
            "question": "题干",
            "options": [{"oid": "A", "text": "A. 选项"}],
            "answer": "A"
        }),
    )
    .unwrap()
    .unwrap();
    storage.set_cells(current, &inputs).await.unwrap();

    let updated = storage.list_cells(id).await.unwrap();
    assert_eq!(updated[0].id, saved[0].id);
    assert_eq!(updated[1], saved[1]);
    assert_eq!(updated[2], saved[2]);
    assert_eq!(updated[3], saved[3]);
    assert_eq!(updated[4].id, saved[4].id);
    let projected = storage.get_entry(id).await.unwrap().content;
    assert!(projected.starts_with("正文\n\n题干"), "{projected}");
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
        title: String::new(),
        id: "m".into(),
        position: 0,
        kind: "md".into(),
        content: "正文".into(),
        stored: false,
        layout: Default::default(),
    }];
    assert_eq!(project(&cells), "正文");
    assert_eq!(
        rebuild(&cells, &ENTRY.to_string(), "正文", &[])[0]
            .id
            .as_deref(),
        Some("m")
    );
}

const ENTRY: uuid::Uuid = uuid::Uuid::from_u128(0x1111_1111_1111_4111_8111_1111_1111_1111);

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

#[tokio::test]
async fn blocks_inside_a_markdown_cell_of_an_entry_that_already_had_cells_are_cut_out() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wiki.db");
    let storage = reopen(&path).await;
    storage
        .create_entry(KnowledgeEntryData {
            id: ENTRY.to_string(),
            title: "已有 cell".into(),
            alias: vec![],
            tags: vec![],
            content: String::new(),
            ctime: 1_000,
            mtime: 1_000,
        })
        .await
        .unwrap();
    let png: Vec<u8> = b"\x89PNG\r\n\x1a\n0123456789abcdef".to_vec();
    storage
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
    let demo_ref =
        wiki::attachments::demo_markdown_ref(&ENTRY.to_string(), &slider.id, "Slider.tsx");
    let inline = wiki::attachments::markdown_ref(&ENTRY.to_string(), &loose.id, "loose.png");
    // Written as one Markdown cell, the way the editor and the agent tools
    // did before attachments were cells.
    let text = format!("# 标题\n\n{demo_ref}\n\n结尾一句，带一张图 {inline} 继续写。");
    storage
        .set_cells(
            storage.get_entry(ENTRY).await.unwrap(),
            &[cell("md", &text)],
        )
        .await
        .unwrap();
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
            ("demo", false),
            ("md", false),
            // The inline image's cell, then `plot.png`, which the text never names.
            ("image", true),
            ("image", true),
        ],
        "the demo block leaves the Markdown cell; the inline image does not"
    );
    assert_eq!(cells[0].content, "# 标题");
    assert_eq!(
        cells[2].content,
        format!("结尾一句，带一张图 {inline} 继续写。")
    );
    assert!(cells[1].content.contains(&slider.id));
    let body = storage.get_entry(ENTRY).await.unwrap().content;
    assert_eq!(
        body,
        format!("# 标题\n\n{demo_ref}\n\n结尾一句，带一张图 {inline} 继续写。")
    );

    // Opening again changes nothing.
    drop(storage);
    let storage = reopen(&path).await;
    assert_eq!(storage.list_cells(ENTRY).await.unwrap(), cells);
}

const DEMO_SOURCE: &str = "export default function Slider() { return null; }\n";

#[tokio::test]
async fn agent_cell_hydrates_and_syncs_searchable_transcript_from_agent_db() {
    use agentik_core::TursoAgentStorage;
    use agentik_core::storage::{AgentRecord, AgentStorage};
    use agentik_types::{ContentBlock, Message, MessageOrigin, Role};
    use std::sync::Arc;

    let agent_store = Arc::new(TursoAgentStorage::open_in_memory().await.unwrap());
    let agent_id = uuid::Uuid::new_v4();
    let session_id = uuid::Uuid::new_v4();
    agent_store
        .upsert_agent(AgentRecord {
            id: agent_id,
            name: "/root/bio-analyst".into(),
            config_json: serde_json::json!({}),
            created_at: 1_000,
            last_active: 1_000,
        })
        .await
        .unwrap();
    agent_store
        .start_session(agent_id, session_id)
        .await
        .unwrap();
    agent_store
        .bind_agent_context(agent_id, session_id)
        .await
        .unwrap();
    agent_store
        .append_message(
            session_id,
            &Message {
                id: "u1".into(),
                type_: "message".into(),
                role: Role::User,
                origin: MessageOrigin::User,
                content: vec![ContentBlock::Text {
                    text: "比较单细胞转录组聚类算法".into(),
                }],
                model: None,
                stop_reason: None,
                stop_sequence: None,
                usage: None,
                request_id: None,
            },
        )
        .await
        .unwrap();
    agent_store
        .append_message(
            session_id,
            &Message {
                id: "a1".into(),
                type_: "message".into(),
                role: Role::Assistant,
                origin: MessageOrigin::User,
                content: vec![
                    ContentBlock::Thinking {
                        thinking: "隐藏思考过程不应入检索".into(),
                        signature: String::new(),
                    },
                    ContentBlock::ToolUse {
                        id: "tool-1".into(),
                        name: "bash".into(),
                        input: serde_json::json!({"cmd": "secret_tool_token"}),
                    },
                    ContentBlock::Text {
                        text: "Leiden 算法在模块化聚类中表现稳定。".into(),
                    },
                ],
                model: None,
                stop_reason: None,
                stop_sequence: None,
                usage: None,
                request_id: None,
            },
        )
        .await
        .unwrap();

    let wiki_store = Arc::new(TursoWikiStorage::open_in_memory().await.unwrap());
    let wiki = wiki::service::start_with_agent_storage(wiki_store.clone(), agent_store.clone());

    let entry_id = uuid::Uuid::new_v4();
    wiki.create_entry(entry(entry_id, "单细胞笔记", ""))
        .await
        .unwrap();
    let initial = wiki.get_entry(entry_id).await.unwrap();
    let agent_content = wiki::cells::encode_json(
        "agent",
        &serde_json::json!({
            "agent_id": agent_id.to_string(),
            "agent_path": "/root/bio-analyst"
        }),
    )
    .unwrap()
    .unwrap();
    let saved = wiki
        .set_cells(
            entry_id,
            vec![cell("md", "实验记录"), cell("agent", &agent_content)],
            initial.mtime,
        )
        .await
        .unwrap();
    let versions_before = wiki.list_versions(entry_id).await.unwrap().len();

    // Hydrated immediately on save and searchable via BM25.
    let hits = wiki.search("Leiden", 10).await.unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].entry_id, entry_id.to_string());
    assert!(
        wiki.search("隐藏思考过程不应入检索", 10)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        wiki.search("secret_tool_token", 10)
            .await
            .unwrap()
            .is_empty()
    );

    // Append another turn in agent.db and run sync_agent_cells.
    agent_store
        .append_message(
            session_id,
            &Message {
                id: "a2".into(),
                type_: "message".into(),
                role: Role::Assistant,
                origin: MessageOrigin::User,
                content: vec![ContentBlock::Text {
                    text: "补充结论：Harmony 适合批次效应校正。".into(),
                }],
                model: None,
                stop_reason: None,
                stop_sequence: None,
                usage: None,
                request_id: None,
            },
        )
        .await
        .unwrap();

    let updated_entries = wiki.sync_agent_cells(agent_id, None).await.unwrap();
    assert_eq!(updated_entries, vec![entry_id.to_string()]);

    // Searchable immediately, without bumping mtime or adding version snapshots.
    let hits = wiki.search("Harmony", 10).await.unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].entry_id, entry_id.to_string());
    let after = wiki.get_entry(entry_id).await.unwrap();
    assert_eq!(after.mtime, saved.mtime);
    assert_eq!(
        wiki.list_versions(entry_id).await.unwrap().len(),
        versions_before
    );
}

#[tokio::test]
async fn canvas_layout_edges_note_group_and_lightweight_patch_round_trip() {
    use wiki::cells::{
        CanvasEdgeInput, CanvasPatch, CellKind, CellLayout, CellLayoutPatch, GroupBody, GroupCell,
        NoteCell,
    };

    let storage = TursoWikiStorage::open_in_memory().await.unwrap();
    let id = uuid::Uuid::new_v4();
    storage
        .create_entry(entry(id, "CanvasEntry", ""))
        .await
        .unwrap();

    let e0 = storage.get_entry(id).await.unwrap();
    let inputs = vec![
        CellInput {
            id: Some("c-md".into()),
            kind: "md".into(),
            content: "# 核心论点".into(),
            stored: false,
            layout: CellLayout {
                x: Some(100.0),
                y: Some(80.0),
                width: Some(480.0),
                height: None,
                color: "1".into(),
                z_index: 1,
                collapsed: false,
            },
        },
        CellInput {
            id: Some("c-note".into()),
            kind: NoteCell::NAME.into(),
            content: "批注：需要复核样本量".into(),
            stored: false,
            layout: CellLayout {
                x: Some(660.0),
                y: Some(100.0),
                width: Some(280.0),
                height: Some(140.0),
                color: "3".into(),
                z_index: 2,
                collapsed: false,
            },
        },
        CellInput {
            id: Some("c-group".into()),
            kind: GroupCell::NAME.into(),
            content: GroupCell::encode(&GroupBody {
                label: "论证区".into(),
            })
            .unwrap(),
            stored: false,
            layout: CellLayout {
                x: Some(60.0),
                y: Some(40.0),
                width: Some(920.0),
                height: Some(420.0),
                color: "5".into(),
                z_index: 0,
                collapsed: false,
            },
        },
    ];
    let edge_in = vec![CanvasEdgeInput {
        id: Some("e1".into()),
        from_cell_id: "c-md".into(),
        from_side: "right".into(),
        from_end: "none".into(),
        to_cell_id: "c-note".into(),
        to_side: "left".into(),
        to_end: "arrow".into(),
        label: "补充批注".into(),
        color: "3".into(),
        style: "bezier".into(),
    }];

    storage
        .set_cells_and_edges_checked(
            wiki::storage::types::KnowledgeEntryData {
                mtime: e0.mtime + 1,
                ..e0.clone()
            },
            &inputs,
            Some(&edge_in),
            None,
        )
        .await
        .unwrap();

    // Group does not pollute projected markdown; note does.
    let updated = storage.get_entry(id).await.unwrap();
    assert!(updated.content.contains("# 核心论点"));
    assert!(updated.content.contains("批注：需要复核样本量"));
    assert!(!updated.content.contains("论证区"));

    let versions_before = storage.list_versions(id).await.unwrap().len();

    // Lightweight patch moves cell and updates edge label without appending a version snapshot.
    let edges = storage
        .patch_canvas(
            id,
            Some(updated.mtime),
            updated.mtime + 1,
            &CanvasPatch {
                cell_layouts: vec![CellLayoutPatch {
                    id: "c-note".into(),
                    x: Some(720.0),
                    y: Some(150.0),
                    width: None,
                    height: None,
                    clear_height: false,
                    color: Some("4".into()),
                    z_index: Some(5),
                    collapsed: Some(true),
                }],
                edges_upsert: vec![CanvasEdgeInput {
                    id: Some("e1".into()),
                    from_cell_id: "c-md".into(),
                    from_side: "right".into(),
                    from_end: "none".into(),
                    to_cell_id: "c-note".into(),
                    to_side: "left".into(),
                    to_end: "arrow".into(),
                    label: "已复核".into(),
                    color: "4".into(),
                    style: "bezier".into(),
                }],
                edge_ids_delete: vec![],
            },
        )
        .await
        .unwrap();

    assert_eq!(edges.len(), 1);
    assert_eq!(edges[0].label, "已复核");
    assert_eq!(
        storage.list_versions(id).await.unwrap().len(),
        versions_before,
        "patch_canvas should not create version snapshots"
    );

    let cells = storage.list_cells(id).await.unwrap();
    let note = cells.iter().find(|c| c.id == "c-note").unwrap();
    assert_eq!(note.layout.x, Some(720.0));
    assert_eq!(note.layout.y, Some(150.0));
    assert_eq!(note.layout.color, "4");
    assert!(note.layout.collapsed);

    // Removing the target cell prunes dangling edges automatically.
    let after = storage.get_entry(id).await.unwrap();
    storage
        .set_cells_and_edges_checked(
            wiki::storage::types::KnowledgeEntryData {
                mtime: after.mtime + 1,
                ..after
            },
            &[inputs[0].clone()],
            None,
            None,
        )
        .await
        .unwrap();
    assert!(storage.list_edges(id).await.unwrap().is_empty());

    // Restoring the earlier version brings back the cells, layouts, and edges.
    let latest_with_edge = storage
        .list_versions(id)
        .await
        .unwrap()
        .into_iter()
        .find(|v| v.version == versions_before as i64)
        .unwrap();
    storage
        .restore_version(id, latest_with_edge.version)
        .await
        .unwrap();
    assert_eq!(storage.list_edges(id).await.unwrap().len(), 1);
    assert_eq!(storage.list_cells(id).await.unwrap().len(), 3);
}

#[tokio::test]
async fn acp_cell_hydrates_on_save_and_syncs_transcript_without_bumping_mtime() {
    use std::sync::{Arc, Mutex};
    use wiki::cells::AcpBody;
    use wiki::service::{AcpCellSource, AcpSnapshotFuture};

    struct FakeAcp(Mutex<AcpBody>);
    impl AcpCellSource for FakeAcp {
        fn snapshot<'a>(&'a self, session_id: &'a str) -> AcpSnapshotFuture<'a> {
            let body = self.0.lock().unwrap().clone();
            Box::pin(async move { (body.session_id == session_id).then_some(body) })
        }
    }

    let source = Arc::new(FakeAcp(Mutex::new(AcpBody {
        session_id: "acp-s1".into(),
        title: "解析器优化".into(),
        harness_id: "codex".into(),
        harness_name: "Codex".into(),
        transcript: "**用户**\n\n检查内存分配\n\n**助手**\n\n已用小向量消除热点分配。".into(),
    })));

    let wiki_store = Arc::new(TursoWikiStorage::open_in_memory().await.unwrap());
    let wiki = wiki::service::start(wiki_store.clone());
    wiki.set_acp_source(source.clone()).await.unwrap();

    let entry_id = uuid::Uuid::new_v4();
    wiki.create_entry(entry(entry_id, "性能记录", ""))
        .await
        .unwrap();
    let initial = wiki.get_entry(entry_id).await.unwrap();
    let acp_content =
        wiki::cells::encode_json("acp", &serde_json::json!({ "session_id": "acp-s1" }))
            .unwrap()
            .unwrap();
    let saved = wiki
        .set_cells(
            entry_id,
            vec![cell("md", "实验背景"), cell("acp", &acp_content)],
            initial.mtime,
        )
        .await
        .unwrap();
    let versions_before = wiki.list_versions(entry_id).await.unwrap().len();

    let hits = wiki.search("小向量", 10).await.unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].entry_id, entry_id.to_string());

    {
        let mut body = source.0.lock().unwrap();
        body.title = "解析器内存优化".into();
        body.transcript
            .push_str("\n\n**助手**\n\n补充结论：基准测试吞吐提升三倍。");
    }
    let updated = wiki.sync_acp_cells("acp-s1".into()).await.unwrap();
    assert_eq!(updated, vec![entry_id.to_string()]);

    let hits = wiki.search("吞吐提升", 10).await.unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].entry_id, entry_id.to_string());
    let after = wiki.get_entry(entry_id).await.unwrap();
    assert_eq!(after.mtime, saved.mtime);
    assert_eq!(
        wiki.list_versions(entry_id).await.unwrap().len(),
        versions_before
    );

    let saved_cell = wiki.list_cells(entry_id).await.unwrap().remove(1);
    let current_body = wiki::cells::CellBody::parse(&saved_cell.kind, &saved_cell.content)
        .unwrap()
        .as_json();
    {
        let mut body = source.0.lock().unwrap();
        body.session_id = "acp-s2".into();
        body.transcript = "独立编辑后的新会话记录".into();
    }
    wiki.edit_cell_body(
        saved_cell.id,
        wiki::cells::CellBodyEdit {
            kind: "acp".into(),
            expected_body: current_body,
            body: serde_json::json!({ "session_id": "acp-s2" }),
        },
    )
    .await
    .unwrap();
    assert!(
        wiki.get_entry(entry_id)
            .await
            .unwrap()
            .content
            .contains("独立编辑后的新会话记录")
    );
}

#[tokio::test]
async fn shared_cells_keep_identity_and_refresh_every_entry_projection() {
    let storage = TursoWikiStorage::open_in_memory().await.unwrap();
    let first = uuid::Uuid::new_v4();
    let second = uuid::Uuid::new_v4();
    let first_entry = entry(first, "Original", "");
    storage.create_entry(first_entry.clone()).await.unwrap();
    storage
        .create_entry(entry(second, "Reference", "Existing body"))
        .await
        .unwrap();
    let mut input = cell("md", "Original cell body");
    input.layout.x = Some(42.0);
    storage
        .set_cells(first_entry, &[input.clone()])
        .await
        .unwrap();
    let id = storage.list_cells(first).await.unwrap()[0].id.clone();

    storage.rename_cell(&id, "Shared title").await.unwrap();
    assert_eq!(
        storage.search_cells("shared title", 10, 0).await.unwrap()[0].id,
        id
    );
    storage.reference_cell(second, &id).await.unwrap();
    storage.reference_cell(second, &id).await.unwrap();
    let second_cells = storage.list_cells(second).await.unwrap();
    assert_eq!(second_cells.len(), 2);
    assert_eq!(second_cells[1].id, id);
    assert_eq!(second_cells[1].title, "Shared title");
    assert_eq!(second_cells[1].layout.x, None);
    let second_before = storage.get_entry(second).await.unwrap();
    assert_eq!(second_before.content, "Existing body\n\nOriginal cell body");

    input.id = Some(id.clone());
    input.content = "Updated shared body".into();
    storage
        .set_cells(storage.get_entry(first).await.unwrap(), &[input])
        .await
        .unwrap();
    let second_after = storage.get_entry(second).await.unwrap();
    assert_eq!(second_after.content, "Existing body\n\nUpdated shared body");
    assert!(second_after.mtime > second_before.mtime);

    let references = storage.cell_references(&id).await.unwrap();
    assert_eq!(
        references
            .iter()
            .map(|reference| reference.title.as_str())
            .collect::<Vec<_>>(),
        ["Original", "Reference"]
    );
    storage.delete_entry(second).await.unwrap();
    assert!(storage.cell_references(&id).await.unwrap()[1].recycled);

    let storage = std::sync::Arc::new(storage);
    let wiki = wiki::service::start(storage.clone());
    let edit = || wiki::cells::CellBodyEdit {
        kind: "md".into(),
        expected_body: serde_json::json!("Updated shared body"),
        body: serde_json::json!("Body edited in its own tab"),
    };
    let saved = wiki.edit_cell_body(id.clone(), edit()).await.unwrap();
    assert_eq!(saved.content, "Body edited in its own tab");
    assert_eq!(wiki.get_entry(first).await.unwrap().content, saved.content);
    assert_eq!(
        wiki.list_cells(first).await.unwrap()[0].layout.x,
        Some(42.0)
    );
    assert!(matches!(
        wiki.edit_cell_body(id.clone(), edit()).await,
        Err(wiki::error::Error::Storage(
            wiki::storage::error::Error::Stale
        )),
    ));
    wiki.restore_entry(second).await.unwrap();
    assert_eq!(
        wiki.get_entry(second).await.unwrap().content,
        "Existing body\n\nBody edited in its own tab"
    );

    storage
        .set_cells(storage.get_entry(first).await.unwrap(), &[])
        .await
        .unwrap();
    assert_eq!(storage.list_cells(second).await.unwrap()[1].id, id);
    storage
        .set_cells(storage.get_entry(second).await.unwrap(), &[])
        .await
        .unwrap();
    assert_eq!(wiki.get_cell(id).await.unwrap().title, "Shared title");
}

#[tokio::test]
async fn legacy_cell_rows_migrate_with_ids_and_placement_intact() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy-wiki.db");
    let id = uuid::Uuid::new_v4();
    {
        let db = turso::Builder::new_local(path.to_str().unwrap())
            .experimental_multiprocess_wal(true)
            .build()
            .await
            .unwrap();
        let conn = db.connect().unwrap();
        conn.execute_batch(
            "CREATE TABLE wiki_cells (
                id TEXT PRIMARY KEY, entry_id TEXT NOT NULL, position INTEGER NOT NULL,
                kind TEXT NOT NULL, content TEXT NOT NULL, stored INTEGER NOT NULL,
                x REAL, y REAL
            );",
        )
        .await
        .unwrap();
        conn.execute(
            "INSERT INTO wiki_cells VALUES ('legacy-cell', ?1, 3, 'md', 'Legacy body', 1, 24.0, 36.0)",
            turso::params![id.to_string()],
        )
        .await
        .unwrap();
    }

    let storage = reopen(&path).await;
    let cells = storage.list_cells(id).await.unwrap();
    assert_eq!(cells.len(), 1);
    assert_eq!(cells[0].id, "legacy-cell");
    assert_eq!(cells[0].position, 3);
    assert!(cells[0].stored);
    assert_eq!(cells[0].layout.x, Some(24.0));
    assert_eq!(cells[0].layout.y, Some(36.0));
    assert_eq!(
        storage.get_cell("legacy-cell").await.unwrap().content,
        "Legacy body"
    );

    storage
        .rename_cell("legacy-cell", "Retained title")
        .await
        .unwrap();
    drop(storage);
    let storage = reopen(&path).await;
    assert_eq!(storage.list_cells(id).await.unwrap().len(), 1);
    assert_eq!(
        storage.get_cell("legacy-cell").await.unwrap().title,
        "Retained title"
    );
}
