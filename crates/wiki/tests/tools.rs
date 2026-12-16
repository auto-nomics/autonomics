//! 工具层集成测试:真实存储 + worker + `ToolFunction::execute` 全链。
//! 每个工具都跑一遍核心路径与错误路径。

use std::sync::Arc;

use agentik_core::tools::ToolFunction;
use agentik_types::tools::{ToolResult, ToolResultContent};
use serde_json::{Value, json};

use wiki::service::WikiHandle;
use wiki::service::start;
use wiki::storage::turso_wiki_storage::TursoWikiStorage;
use wiki::tools::{
    WikiAttachImageTool, WikiAttachmentsTool, WikiCreateTool, WikiDeleteTool, WikiDetachTool,
    WikiEditTool, WikiGetAttachmentTool, WikiGetTool, WikiLinksTool, WikiListTool,
    WikiMentionsTool, WikiPatchTool, WikiPurgeTool, WikiRestoreTool, WikiRestoreVersionTool,
    WikiSearchTool, WikiUpdateTool, WikiVersionsTool, wiki_read_registrations,
    wiki_write_registrations,
};

/// success_json 的回执正文(Value),断言用。
fn json_of(result: ToolResult) -> Value {
    match result.content {
        ToolResultContent::Json(v) => v,
        other => panic!("expected Json content, got {other:?}"),
    }
}

async fn fixture() -> (Arc<WikiHandle>, WikiCreateTool, WikiGetTool) {
    let storage = Arc::new(TursoWikiStorage::open_in_memory().await.unwrap());
    let handle = Arc::new(start(storage));
    (
        handle.clone(),
        WikiCreateTool {
            handle: handle.clone(),
        },
        WikiGetTool { handle },
    )
}

fn validation_message(
    result: Result<agentik_types::tools::ToolResult, agentik_core::tools::ToolError>,
) -> String {
    match result {
        Err(agentik_core::tools::ToolError::ValidationFailed { message }) => message,
        other => panic!("expected ValidationFailed, got {other:?}"),
    }
}

#[tokio::test]
async fn create_get_by_title_and_search() {
    let (_handle, create, get) = fixture().await;

    let out = json_of(
        create
            .execute(json!({
                "title": "孟德尔随机化",
                "content": "以 [[遗传变异]] 作为工具变量的因果推断方法。",
                "alias": ["MR"],
                "tags": ["methods", "causal"],
            }))
            .await
            .unwrap(),
    );
    assert!(out["title"] == "孟德尔随机化");
    assert!(!out["id"].as_str().unwrap().is_empty());

    // 按标题取回:内容、别名、标签齐全。
    let got = json_of(
        get.execute(json!({ "title": "孟德尔随机化" }))
            .await
            .unwrap(),
    );
    assert!(
        got["content"]
            .as_str()
            .unwrap()
            .contains("工具变量的因果推断")
    );
    assert_eq!(got["alias"][0], "MR");
    assert!(
        got["tags"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t == "causal")
    );

    let selected = json_of(
        get.execute(json!({ "title": " 孟德尔随机化 ", "id": "ignored" }))
            .await
            .unwrap(),
    );
    assert_eq!(selected["id"], out["id"]);
    let fallback = json_of(
        get.execute(json!({ "title": "旧标题", "id": out["id"] }))
            .await
            .unwrap(),
    );
    assert_eq!(fallback["title"], out["title"]);

    // BM25 检索命中,带 snippet 与标签。
    let search = WikiSearchTool { handle: _handle };
    let hits = json_of(
        search
            .execute(json!({ "query": "因果推断" }))
            .await
            .unwrap(),
    );
    assert_eq!(hits["results"].as_array().unwrap().len(), 1);
    assert_eq!(hits["results"][0]["title"], "孟德尔随机化");
    assert!(
        hits["results"][0]["snippet"]
            .as_str()
            .unwrap()
            .contains("因果推断")
    );

    // 空查询是校验错误。
    let msg = validation_message(search.execute(json!({ "query": "  " })).await);
    assert!(msg.contains("查询为空"));
}

#[tokio::test]
async fn duplicate_title_and_missing_entry_are_validation_errors() {
    let (_handle, create, get) = fixture().await;

    create
        .execute(json!({ "title": "A", "content": "第一篇" }))
        .await
        .unwrap();

    let msg = validation_message(
        create
            .execute(json!({ "title": "A", "content": "撞名" }))
            .await,
    );
    assert!(msg.contains("已被词条"));

    let msg = validation_message(get.execute(json!({ "title": "不存在" })).await);
    assert!(msg.contains("没有标题为"));

    // id / title 都缺。
    let msg = validation_message(get.execute(json!({})).await);
    assert!(msg.contains("title 或 id"));
}

#[tokio::test]
async fn update_merges_partial_fields_and_renames() {
    let (handle, create, _) = fixture().await;
    let update = WikiUpdateTool {
        handle: handle.clone(),
    };

    create
        .execute(json!({ "title": "旧标题", "content": "v1", "tags": ["keep"] }))
        .await
        .unwrap();

    // 只改别名:标题、标签、正文全部保留(update 是纯元数据工具)。
    update
        .execute(json!({ "title": "旧标题", "alias": ["alt-name"] }))
        .await
        .unwrap();
    let got = handle.find_by_title("旧标题").await.unwrap().unwrap();
    assert_eq!(got.content, "v1");
    assert_eq!(got.tags, vec!["keep".to_string()]);
    assert_eq!(got.alias, vec!["alt-name".to_string()]);

    // 改名:新标题可寻址,旧标题消失;标签与正文仍在。
    update
        .execute(json!({ "title": "旧标题", "new_title": "新标题" }))
        .await
        .unwrap();
    assert!(handle.find_by_title("旧标题").await.unwrap().is_none());
    let got = handle.find_by_title("新标题").await.unwrap().unwrap();
    assert_eq!(got.tags, vec!["keep".to_string()]);
    assert_eq!(got.content, "v1");
}

#[tokio::test]
async fn delete_restore_purge_lifecycle() {
    let (handle, create, get) = fixture().await;
    let delete = WikiDeleteTool {
        handle: handle.clone(),
    };
    let restore = WikiRestoreTool {
        handle: handle.clone(),
    };
    let purge = WikiPurgeTool {
        handle: handle.clone(),
    };

    let out = create
        .execute(json!({ "title": "临时词条", "content": "内容" }))
        .await
        .unwrap();
    let id = {
        // success_json 的 content 是 Value::Array([Text]) 形态,直接从
        // handle 侧拿 id 更稳:按标题查。
        let _ = out;
        handle.find_by_title("临时词条").await.unwrap().unwrap().id
    };

    // 软删:不可见;按 title 取不到。
    delete
        .execute(json!({ "title": "临时词条" }))
        .await
        .unwrap();
    let msg = validation_message(get.execute(json!({ "title": "临时词条" })).await);
    assert!(msg.contains("没有标题为"));

    // 按 id 恢复(回收站词条无法按 title 寻址);恢复后标题重新可见。
    restore
        .execute(json!({ "title": "临时词条" }))
        .await
        .unwrap();
    let got = handle.find_by_title("临时词条").await.unwrap().unwrap();
    assert_eq!(got.id, id);

    // 净删(作用于可见词条):标题释放,可重建。
    purge.execute(json!({ "title": "临时词条" })).await.unwrap();
    create
        .execute(json!({ "title": "临时词条", "content": "重用标题" }))
        .await
        .unwrap();
}

#[tokio::test]
async fn links_and_mentions_flow_through_tools() {
    let (handle, create, _) = fixture().await;
    let links = WikiLinksTool {
        handle: handle.clone(),
    };
    let mentions = WikiMentionsTool {
        handle: handle.clone(),
    };

    create
        .execute(json!({ "title": "孟德尔随机化", "content": "定义。" }))
        .await
        .unwrap();
    create
        .execute(json!({ "title": "已链接笔记", "content": "见 [[孟德尔随机化]]。" }))
        .await
        .unwrap();
    create
        .execute(json!({ "title": "纯文本笔记", "content": "用到了孟德尔随机化方法。" }))
        .await
        .unwrap();

    let out = json_of(
        links
            .execute(json!({ "title": "已链接笔记" }))
            .await
            .unwrap(),
    );
    assert_eq!(out["entry"]["title"], "已链接笔记");
    let out_titles: Vec<&Value> = out["out_links"].as_array().unwrap().iter().collect();
    assert!(out_titles.iter().any(|v| v["title"] == "孟德尔随机化"));
    assert!(out["in_links"].as_array().unwrap().is_empty());

    let out = json_of(
        mentions
            .execute(json!({ "title": "孟德尔随机化" }))
            .await
            .unwrap(),
    );
    let mentioned: Vec<&str> = out["unlinked_mentions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["title"].as_str().unwrap())
        .collect();
    assert!(
        mentioned.contains(&"纯文本笔记"),
        "纯文本提及应出现:{mentioned:?}"
    );
    assert!(
        !mentioned.contains(&"已链接笔记"),
        "已链接的不算提及:{mentioned:?}"
    );
}

#[tokio::test]
async fn versions_list_and_restore() {
    let (handle, create, _) = fixture().await;
    let versions = WikiVersionsTool {
        handle: handle.clone(),
    };
    let restore = WikiRestoreVersionTool {
        handle: handle.clone(),
    };
    let edit = WikiEditTool {
        handle: handle.clone(),
    };

    create
        .execute(json!({ "title": "草稿", "content": "第一版" }))
        .await
        .unwrap();
    edit.execute(json!({
        "title": "草稿",
        "old_string": "第一版",
        "new_string": "第二版",
    }))
    .await
    .unwrap();

    let out = json_of(versions.execute(json!({ "title": "草稿" })).await.unwrap());
    let versions_list = out["versions"].as_array().unwrap();
    assert_eq!(versions_list.len(), 2);
    assert_eq!(versions_list[0]["version"], 2, "新→旧");

    // 回滚到 v1:正文回去,历史追加 v3。
    restore
        .execute(json!({ "title": "草稿", "version": 1 }))
        .await
        .unwrap();
    let got = handle.find_by_title("草稿").await.unwrap().unwrap();
    assert_eq!(got.content, "第一版");
    assert_eq!(
        handle
            .list_versions(got.id.parse().unwrap())
            .await
            .unwrap()
            .len(),
        3
    );
}

#[tokio::test]
async fn edit_replaces_with_fuzzy_and_reports_ambiguity() {
    let (handle, create, _) = fixture().await;
    let edit = WikiEditTool {
        handle: handle.clone(),
    };

    create
        .execute(json!({
            "title": "方法笔记",
            "content": "# 方法\n\n旧的结论一段。\n\n尾注。",
        }))
        .await
        .unwrap();

    // 精确替换。
    let out = json_of(
        edit.execute(json!({
            "title": "方法笔记",
            "old_string": "旧的结论一段。",
            "new_string": "新的结论一段。",
        }))
        .await
        .unwrap(),
    );
    assert_eq!(out["replacements"], 1);
    assert_eq!(out["fuzzy"], false);

    // 模糊匹配(尾随空白差异)。
    let out = json_of(
        edit.execute(json!({
            "title": "方法笔记",
            "old_string": "新的结论一段。  \n",
            "new_string": "修正后的结论。",
        }))
        .await
        .unwrap(),
    );
    assert_eq!(out["fuzzy"], true);
    let got = handle.find_by_title("方法笔记").await.unwrap().unwrap();
    assert!(got.content.contains("修正后的结论"));

    // 未命中:不写入。
    let msg = validation_message(
        edit.execute(json!({
            "title": "方法笔记",
            "old_string": "不存在的句子",
            "new_string": "x",
        }))
        .await,
    );
    assert!(msg.contains("未命中"));

    // 多处命中且未开 replace_all:用 edit 把唯一行铺成三份。
    edit.execute(json!({
        "title": "方法笔记",
        "old_string": "修正后的结论。",
        "new_string": "重复行\n重复行\n重复行",
    }))
    .await
    .unwrap();
    let msg = validation_message(
        edit.execute(json!({
            "title": "方法笔记",
            "old_string": "重复行",
            "new_string": "唯一行",
        }))
        .await,
    );
    assert!(msg.contains("3 处"));
    // old == new 拒绝。
    let msg = validation_message(
        edit.execute(json!({
            "title": "方法笔记",
            "old_string": "重复行",
            "new_string": "重复行",
        }))
        .await,
    );
    assert!(msg.contains("不能相同"));
}

#[tokio::test]
async fn patch_applies_multi_hunk_atomically() {
    let (handle, create, _) = fixture().await;
    let patch = WikiPatchTool {
        handle: handle.clone(),
    };

    create
        .execute(json!({
            "title": "综述",
            "content": "# 综述\n\n## 背景\n\n旧背景内容。\n\n## 方法\n\n旧方法内容。\n",
        }))
        .await
        .unwrap();

    let out = json_of(
        patch
            .execute(json!({
                "title": "综述",
                "patch": "*** Begin Patch\n*** Update File: 综述\n@@\n 旧背景内容。\n+补充背景。\n@@\n-旧方法内容。\n+新方法内容。\n*** End Patch",
            }))
            .await
            .unwrap(),
    );
    assert_eq!(out["chunks_applied"], 2);
    assert_eq!(out["patched"], true);

    let got = handle.find_by_title("综述").await.unwrap().unwrap();
    assert!(got.content.contains("补充背景。"));
    assert!(got.content.contains("新方法内容。"));
    assert!(!got.content.contains("旧方法内容。"));

    // 版本快照:创建 v1 + patch v2。
    let id = uuid::Uuid::parse_str(&got.id).unwrap();
    assert_eq!(handle.list_versions(id).await.unwrap().len(), 2);

    // 上下文未命中:报错且不写入。
    let msg = validation_message(
        patch
            .execute(json!({
                "title": "综述",
                "patch": "*** Begin Patch\n*** Update File: 综述\n@@\n 不存在的上下文\n-旧\n+新\n*** End Patch",
            }))
            .await,
    );
    assert!(msg.contains("patch 应用失败"));

    // Add File hunk 拒绝。
    let msg = validation_message(
        patch
            .execute(json!({
                "title": "综述",
                "patch": "*** Begin Patch\n*** Add File: 其他\n+内容\n*** End Patch",
            }))
            .await,
    );
    assert!(msg.contains("只支持"));

    // 解析失败。
    let msg = validation_message(
        patch
            .execute(json!({ "title": "综述", "patch": "不是 patch" }))
            .await,
    );
    assert!(msg.contains("解析失败") || msg.contains("不含任何 hunk"));
}

#[tokio::test]
async fn registrations_cover_all_tools() {
    let storage = Arc::new(TursoWikiStorage::open_in_memory().await.unwrap());
    let handle = Arc::new(start(storage));
    let read = wiki_read_registrations(handle.clone());
    let write = wiki_write_registrations(handle);
    assert_eq!(read.len(), 11);
    assert_eq!(write.len(), 17);
    assert!(
        write
            .iter()
            .any(|tool| tool.definition.name == "wiki_write_edge")
    );
    assert!(
        write
            .iter()
            .any(|tool| tool.definition.name == "wiki_layout_canvas")
    );
    assert!(
        write
            .iter()
            .any(|tool| tool.definition.name == "wiki_patch_demo")
    );
    assert!(
        read.iter()
            .any(|tool| tool.definition.name == "wiki_get_demo")
    );
    assert!(
        write
            .iter()
            .any(|tool| tool.definition.name == "wiki_attach_demo")
    );
    assert!(
        read.iter()
            .any(|tool| tool.definition.name == "wiki_get_excalidraw")
    );
    assert!(
        write
            .iter()
            .any(|tool| tool.definition.name == "wiki_attach_excalidraw")
    );
    assert!(
        write
            .iter()
            .any(|tool| tool.definition.name == "wiki_patch_excalidraw")
    );
    // 定义齐全:名字与参数 schema 均非空。
    for reg in read.iter().chain(write.iter()) {
        assert!(reg.definition.name.starts_with("wiki_"));
        assert!(!reg.definition.description.is_empty());
    }
}

#[tokio::test]
async fn demo_tools_roundtrip_revisions_and_protect_snapshots() {
    let storage = Arc::new(
        TursoWikiStorage::open_in_memory()
            .await
            .unwrap()
            .with_blob_store(wiki::storage::blob::MemoryBlobStore::new()),
    );
    let handle = Arc::new(start(storage));
    let create = WikiCreateTool {
        handle: handle.clone(),
    };
    let write = wiki_write_registrations(handle.clone());
    let read = wiki_read_registrations(handle.clone());
    let save = &write
        .iter()
        .find(|reg| reg.definition.name == "wiki_attach_demo")
        .unwrap()
        .implementation;
    let get = &read
        .iter()
        .find(|reg| reg.definition.name == "wiki_get_demo")
        .unwrap()
        .implementation;
    let patch = &write
        .iter()
        .find(|reg| reg.definition.name == "wiki_patch_demo")
        .unwrap()
        .implementation;
    create
        .execute(json!({ "title": "演示", "content": "" }))
        .await
        .unwrap();
    let source = "export default () => <strong>概念</strong>;";
    let original = json_of(
        save.execute(json!({ "title": "演示", "filename": "concept.tsx", "source": source }))
            .await
            .unwrap(),
    );
    let owner: uuid::Uuid = original["entry_id"].as_str().unwrap().parse().unwrap();
    let attachment = original["attachment_id"].as_str().unwrap();
    assert_eq!(original["mime"], wiki::attachments::DEMO_MIME);
    let paged = json_of(
        get.execute(json!({ "title": "演示", "attachment_id": attachment, "limit": 6 }))
            .await
            .unwrap(),
    );
    assert_eq!(paged["source"], "export");
    assert_eq!(paged["next_offset"], 6);
    let full = json_of(
        get.execute(json!({ "title": "演示", "attachment_id": attachment }))
            .await
            .unwrap(),
    );
    assert_eq!(full["source"], source);
    assert_eq!(full["markdown"], original["markdown"]);

    let mut entry = handle.get_entry(owner).await.unwrap();
    entry.content =
        original["markdown"]
            .as_str()
            .unwrap()
            .replacen("```wiki-demo\n", "```wiki-demo\n\n", 1);
    handle.update_entry(entry.clone()).await.unwrap();
    let revised = json_of(
        save.execute(json!({
            "title": "演示", "filename": "concept.tsx",
            "source": "const label = \"修订\";\nexport default () => <strong>{label}</strong>;",
            "previous_attachment_id": attachment,
        }))
        .await
        .unwrap(),
    );
    assert_ne!(revised["attachment_id"], original["attachment_id"]);
    entry.content = revised["markdown"].as_str().unwrap().to_string();
    handle.update_entry(entry).await.unwrap();
    let error = handle
        .detach_attachment(owner, attachment.parse().unwrap())
        .await
        .unwrap_err();
    assert!(error.to_string().contains("历史版本"), "{error}");
    let (_, preserved) = handle
        .get_demo(owner, attachment.parse().unwrap())
        .await
        .unwrap();
    assert_eq!(preserved, source);

    let revised_id = revised["attachment_id"].as_str().unwrap();
    let patched = json_of(
        patch
            .execute(json!({
                "id": owner,
                "attachment_id": revised_id,
                "patch": "*** Begin Patch\n*** Update File: concept.tsx\n@@\n-const label = \"修订\";\n+const label = \"局部修改\";\n*** End Patch"
            }))
            .await
            .unwrap(),
    );
    let patched_id = patched["attachment_id"].as_str().unwrap();
    assert_ne!(patched_id, revised_id);
    assert_eq!(patched["previous_attachment_id"], revised_id);
    assert_eq!(patched["filename"], "concept.tsx");
    assert_eq!(
        handle
            .get_demo(owner, patched_id.parse().unwrap())
            .await
            .unwrap()
            .1,
        "const label = \"局部修改\";\nexport default () => <strong>{label}</strong>;"
    );
    assert_eq!(
        handle
            .get_demo(owner, revised_id.parse().unwrap())
            .await
            .unwrap()
            .1,
        "const label = \"修订\";\nexport default () => <strong>{label}</strong>;"
    );
    assert!(
        patch.execute(json!({
            "id": owner,
            "attachment_id": patched_id,
            "patch": "*** Begin Patch\n*** Update File: concept.tsx\n@@\n-const label = \"局部修改\";\n+const label = \"不会保存\";\n@@\n-missing context\n+replacement\n*** End Patch"
        })).await.is_err()
    );
    assert_eq!(handle.list_attachments(owner).await.unwrap().len(), 3);
}

#[tokio::test]
async fn excalidraw_tools_roundtrip_revisions_and_search() {
    let storage = Arc::new(
        TursoWikiStorage::open_in_memory()
            .await
            .unwrap()
            .with_blob_store(wiki::storage::blob::MemoryBlobStore::new()),
    );
    let handle = Arc::new(start(storage));
    let create = WikiCreateTool {
        handle: handle.clone(),
    };
    let write = wiki_write_registrations(handle.clone());
    let read = wiki_read_registrations(handle.clone());
    let save = &write
        .iter()
        .find(|reg| reg.definition.name == "wiki_attach_excalidraw")
        .unwrap()
        .implementation;
    let get = &read
        .iter()
        .find(|reg| reg.definition.name == "wiki_get_excalidraw")
        .unwrap()
        .implementation;
    let patch = &write
        .iter()
        .find(|reg| reg.definition.name == "wiki_patch_excalidraw")
        .unwrap()
        .implementation;
    let write_cell = &write
        .iter()
        .find(|reg| reg.definition.name == "wiki_write_cell")
        .unwrap()
        .implementation;
    let search = &read
        .iter()
        .find(|reg| reg.definition.name == "wiki_search")
        .unwrap()
        .implementation;

    create
        .execute(json!({ "title": "绘图词条", "content": "" }))
        .await
        .unwrap();

    // Reject malicious SVG/HTML dataURL in embedded files.
    let bad = save
        .execute(json!({
            "title": "绘图词条",
            "filename": "bad.excalidraw",
            "source": r#"{"type":"excalidraw","elements":[],"files":{"x":{"mimeType":"image/svg+xml","dataURL":"data:image/svg+xml;base64,AAAA"}}}"#,
        }))
        .await;
    assert!(bad.is_err());

    let scene = "{\n  \"type\": \"excalidraw\",\n  \"elements\": [\n    {\"type\": \"rectangle\", \"id\": \"a\", \"x\": 0, \"y\": 0, \"width\": 180, \"height\": 70},\n    {\"type\": \"text\", \"id\": \"t1\", \"x\": 20, \"y\": 20, \"text\": \"单细胞质控流程\"},\n    {\"type\": \"image\", \"id\": \"img1\", \"fileId\": \"f1\"}\n  ],\n  \"files\": {\n    \"f1\": {\"mimeType\": \"image/png\", \"dataURL\": \"data:image/png;base64,iVBORw0KGgo=\"}\n  }\n}";
    let original = json_of(
        save.execute(json!({
            "title": "绘图词条",
            "filename": "pipeline.excalidraw",
            "source": scene,
        }))
        .await
        .unwrap(),
    );
    let owner: uuid::Uuid = original["entry_id"].as_str().unwrap().parse().unwrap();
    let att_id = original["attachment_id"].as_str().unwrap();
    assert_eq!(original["mime"], wiki::attachments::EXCALIDRAW_MIME);

    // Default read strips base64 files and returns an image_files index.
    let stripped = json_of(
        get.execute(json!({ "title": "绘图词条", "attachment_id": att_id }))
            .await
            .unwrap(),
    );
    let stripped_scene: serde_json::Value =
        serde_json::from_str(stripped["source"].as_str().unwrap()).unwrap();
    assert_eq!(stripped_scene["files"], json!({}));
    assert_eq!(stripped_scene["image_files"]["f1"]["mime"], "image/png");

    // include_files=true returns the raw scene with base64 data intact.
    let full = json_of(
        get.execute(json!({
            "title": "绘图词条",
            "attachment_id": att_id,
            "include_files": true,
        }))
        .await
        .unwrap(),
    );
    assert_eq!(full["source"], scene);

    // Attach to an excalidraw cell via wiki_write_cell; its text becomes searchable via BM25.
    let wiki_get = &read
        .iter()
        .find(|reg| reg.definition.name == "wiki_get")
        .unwrap()
        .implementation;
    let doc = json_of(wiki_get.execute(json!({ "id": owner })).await.unwrap());
    write_cell
        .execute(json!({
            "title": "绘图词条",
            "expected_revision": doc["revision"],
            "operation": "insert",
            "kind": "excalidraw",
            "body": original["cell_body"],
        }))
        .await
        .unwrap();

    let hits = json_of(
        search
            .execute(json!({ "query": "单细胞质控流程" }))
            .await
            .unwrap(),
    );
    assert!(
        hits["results"]
            .as_array()
            .unwrap()
            .iter()
            .any(|hit| hit["title"] == "绘图词条"),
        "expected drawing text to be indexed by BM25: {hits}"
    );

    // Patching creates a new immutable revision while preserving the previous one.
    let patched = json_of(
        patch
            .execute(json!({
                "id": owner,
                "attachment_id": att_id,
                "patch": "*** Begin Patch\n*** Update File: pipeline.excalidraw\n@@\n-    {\"type\": \"text\", \"id\": \"t1\", \"x\": 20, \"y\": 20, \"text\": \"单细胞质控流程\"},\n+    {\"type\": \"text\", \"id\": \"t1\", \"x\": 20, \"y\": 20, \"text\": \"差异表达分析\"},\n*** End Patch"
            }))
            .await
            .unwrap(),
    );
    let patched_id = patched["attachment_id"].as_str().unwrap();
    assert_ne!(patched_id, att_id);
    assert_eq!(patched["previous_attachment_id"], att_id);

    // Referenced original drawing cannot be detached.
    assert!(
        handle
            .detach_attachment(owner, att_id.parse().unwrap())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn list_browses_without_query_and_pages() {
    let (handle, create, _) = fixture().await;
    let list = WikiListTool {
        handle: handle.clone(),
    };

    create
        .execute(json!({ "title": "新笔记", "content": "x", "tags": ["recent"] }))
        .await
        .unwrap();
    create
        .execute(json!({ "title": " tagged", "content": "x", "tags": [" gwas  "] }))
        .await
        .unwrap();

    // 无过滤:全部词条(同秒创建时 mtime 并列,顺序由 id 决定,
    // 断言取集合而非顺序)。
    let out = json_of(list.execute(json!({})).await.unwrap());
    let mut titles: Vec<&str> = out["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["title"].as_str().unwrap())
        .collect();
    titles.sort_unstable();
    assert_eq!(titles, vec!["tagged", "新笔记"]);
    assert_eq!(out["count"], 2);

    // 标签过滤(trim 后匹配)。
    let out = json_of(list.execute(json!({ "tags": ["gwas"] })).await.unwrap());
    let titles: Vec<&str> = out["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles, vec!["tagged"]);

    // 分页:两页拼回全集(offset 语义不依赖同刻条目的先后)。
    let out = json_of(list.execute(json!({ "limit": 1 })).await.unwrap());
    assert_eq!(out["count"], 1);
    let first = out["entries"][0]["title"].as_str().unwrap().to_string();
    let out = json_of(
        list.execute(json!({ "limit": 1, "offset": 1 }))
            .await
            .unwrap(),
    );
    assert_eq!(out["count"], 1);
    let second = out["entries"][0]["title"].as_str().unwrap().to_string();
    assert_ne!(first, second);
    assert!(["新笔记", "tagged"].contains(&first.as_str()));
    assert!(["新笔记", "tagged"].contains(&second.as_str()));

    // 元数据里没有正文,但有 ctime/mtime。
    let first = &out["entries"][0];
    assert!(first.get("content").is_none());
    assert!(first["mtime"].as_i64().unwrap() > 0);
}

#[tokio::test]
async fn attach_image_tool_roundtrip() {
    use base64::Engine as _;
    use wiki::storage::blob::MemoryBlobStore;

    // 附件工具需要 blob 后端:内存实现 + worker 单循环。
    let storage = Arc::new(
        TursoWikiStorage::open_in_memory()
            .await
            .unwrap()
            .with_blob_store(MemoryBlobStore::new()),
    );
    let handle = Arc::new(start(storage));
    let create = WikiCreateTool {
        handle: handle.clone(),
    };
    let attach = WikiAttachImageTool {
        handle: handle.clone(),
    };
    let list = WikiAttachmentsTool {
        handle: handle.clone(),
    };
    let get = WikiGetAttachmentTool {
        handle: handle.clone(),
    };
    let detach = WikiDetachTool { handle };

    create
        .execute(json!({ "title": "图注词条", "content": "见下图。" }))
        .await
        .unwrap();

    let png = b"\x89PNG\r\n\x1a\nfake-image-bytes";
    let b64 = base64::engine::general_purpose::STANDARD.encode(png);
    let out = json_of(
        attach
            .execute(json!({
                "title": "图注词条",
                "filename": "figure.png",
                "data_base64": b64,
            }))
            .await
            .unwrap(),
    );
    assert_eq!(out["mime"], "image/png");
    let attachment_id = out["attachment_id"].as_str().unwrap().to_string();
    let markdown = out["markdown"].as_str().unwrap();
    assert!(markdown.starts_with("![figure.png](wiki-attach://"));

    // 清单。
    let out = json_of(list.execute(json!({ "title": "图注词条" })).await.unwrap());
    assert_eq!(out["count"], 1);
    assert_eq!(out["attachments"][0]["filename"], "figure.png");

    // 取回:base64 往返一致。
    let out = json_of(
        get.execute(json!({
            "title": "图注词条",
            "attachment_id": attachment_id,
        }))
        .await
        .unwrap(),
    );
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(out["data_base64"].as_str().unwrap())
        .unwrap();
    assert_eq!(decoded, png);

    // 摘除 + 幂等。
    detach
        .execute(json!({
            "title": "图注词条",
            "attachment_id": attachment_id,
        }))
        .await
        .unwrap();
    detach
        .execute(json!({
            "title": "图注词条",
            "attachment_id": attachment_id,
        }))
        .await
        .unwrap();
    let out = json_of(list.execute(json!({ "title": "图注词条" })).await.unwrap());
    assert_eq!(out["count"], 0);

    // 非法 base64 → 校验错误。
    let msg = validation_message(
        attach
            .execute(json!({
                "title": "图注词条",
                "filename": "x.png",
                "data_base64": "!!!not-base64!!!",
            }))
            .await,
    );
    assert!(msg.contains("base64"));
}

#[tokio::test]
async fn cell_tools_preserve_structure_and_check_revisions_and_anchors() {
    let storage = Arc::new(TursoWikiStorage::open_in_memory().await.unwrap());
    let board = storage.task_board().await.unwrap();
    let handle = Arc::new(start(storage));
    let read = wiki_read_registrations(handle.clone());
    let write = wiki_write_registrations(handle);
    let find = |name| {
        read.iter()
            .chain(&write)
            .find(|reg| reg.definition.name == name)
            .unwrap()
            .implementation
            .as_ref()
    };
    let title = "Cell tools";
    let make_plan = |title| json!({"steps": [{"title": title}], "notes": ""});
    let created = json_of(
        find("wiki_create")
            .execute(json!({
                "title": title,
                "cells": [
                    {"kind": "md", "body": "Repeated"},
                    {"kind": "plan", "body": make_plan("Review")},
                    {"kind": "md", "body": "Repeated"},
                    {"kind": "md", "body": ""}
                ]
            }))
            .await
            .unwrap(),
    );
    let id = &created["id"];
    let first = &created["cell_ids"][0];
    let plan = &created["cell_ids"][1];
    let last = &created["cell_ids"][2];
    let empty = &created["cell_ids"][3];
    let original = json_of(find("wiki_get").execute(json!({"id": id})).await.unwrap());
    let revision = &original["revision"];
    assert_eq!(original["cells"].as_array().unwrap().len(), 4);
    let selected = json_of(
        find("wiki_get")
            .execute(json!({
                "id": id, "cell_id": plan
            }))
            .await
            .unwrap(),
    );
    assert_eq!(selected["cells"], json!([original["cells"][1]]));
    assert!(selected.get("content").is_none());

    let task = serde_json::from_value(json!({
        "entry_id": id, "entry_mtime": original["mtime"], "cell_id": plan, "step_id": "Review",
        "quote": "Review", "instruction": "Check the note"
    }))
    .unwrap();
    assert!(board.create(task).await.unwrap().is_some());

    let missing_id = find("wiki_edit")
        .execute(json!({
            "id": id, "old_string": "Repeated", "new_string": "Edited"
        }))
        .await;
    assert!(validation_message(missing_id).contains("cell_id"));

    let edited = json_of(
        find("wiki_edit")
            .execute(json!({
                "id": id, "cell_id": first, "expected_revision": revision,
                "old_string": "Repeated", "new_string": "Edited"
            }))
            .await
            .unwrap(),
    );
    let stale = find("wiki_write_cell")
        .execute(json!({
            "id": id, "expected_revision": revision, "operation": "delete", "cell_id": empty
        }))
        .await;
    assert!(validation_message(stale).contains("重新读取"));

    let patched = json_of(find("wiki_patch").execute(json!({
        "id": id, "cell_id": last, "expected_revision": edited["revision"],
        "patch": "*** Begin Patch\n*** Update File: note\n@@\n-Repeated\n+Patched\n*** End Patch"
    })).await.unwrap());
    let rejected = find("wiki_write_cell")
        .execute(json!({
            "id": id, "cell_id": plan, "expected_revision": patched["revision"],
            "operation": "update", "body": make_plan("Renamed")
        }))
        .await;
    assert!(validation_message(rejected).contains("Review"));

    let inserted = json_of(
        find("wiki_write_cell")
            .execute(json!({
                "id": id, "expected_revision": patched["revision"],
                "operation": "insert", "kind": "plan", "body": make_plan("Unassigned")
            }))
            .await
            .unwrap(),
    );
    let updated = json_of(
        find("wiki_write_cell")
            .execute(json!({
                "id": id, "expected_revision": inserted["revision"], "cell_id": inserted["cell_id"],
                "operation": "update", "body": make_plan("Renamed")
            }))
            .await
            .unwrap(),
    );
    let moved = json_of(
        find("wiki_write_cell")
            .execute(json!({
                "id": id, "expected_revision": updated["revision"],
                "operation": "move", "cell_id": empty, "position": 0
            }))
            .await
            .unwrap(),
    );
    find("wiki_write_cell")
        .execute(json!({
            "id": id, "expected_revision": moved["revision"],
            "operation": "delete", "cell_id": inserted["cell_id"]
        }))
        .await
        .unwrap();

    let current = json_of(find("wiki_get").execute(json!({"id": id})).await.unwrap());
    assert_eq!(current["cells"][0]["id"], *empty);
    assert_eq!(
        current["cells"][1]["body"].as_str().unwrap().trim_end(),
        "Edited"
    );
    assert_eq!(current["cells"][2]["id"], *plan);
    assert_eq!(current["cells"][2]["body"], original["cells"][1]["body"]);
    assert_eq!(
        current["cells"][3]["body"].as_str().unwrap().trim_end(),
        "Patched"
    );

    find("wiki_restore_version")
        .execute(json!({"id": id, "version": revision}))
        .await
        .unwrap();
    let restored = json_of(find("wiki_get").execute(json!({"id": id})).await.unwrap());
    assert_eq!(restored["cells"], original["cells"]);
    assert_eq!(
        restored["revision"],
        current["revision"].as_i64().unwrap() + 1
    );
}

#[tokio::test]
async fn renaming_a_link_target_preserves_cell_ids_and_task_anchors() {
    let storage = Arc::new(TursoWikiStorage::open_in_memory().await.unwrap());
    let board = storage.task_board().await.unwrap();
    let handle = Arc::new(start(storage));
    let create = WikiCreateTool {
        handle: handle.clone(),
    };
    let get = WikiGetTool {
        handle: handle.clone(),
    };
    let update = WikiUpdateTool { handle };

    create
        .execute(json!({"title": "Old target", "content": ""}))
        .await
        .unwrap();
    let source = json_of(create.execute(json!({
        "title": "Source",
        "cells": [
            {"kind": "md", "body": "[[Old target]]"},
            {"kind": "plan", "body": {"steps": [{"title": "Review [[Old target]]"}], "notes": ""}},
            {"kind": "md", "body": ""}
        ]
    })).await.unwrap());
    let entry = json_of(get.execute(json!({"id": source["id"]})).await.unwrap());
    let task = serde_json::from_value(json!({
        "entry_id": source["id"], "entry_mtime": entry["mtime"], "cell_id": source["cell_ids"][1],
        "step_id": "Review [[Old target]]", "quote": "[[Old target]]", "instruction": "Check link"
    }))
    .unwrap();
    assert!(board.create(task).await.unwrap().is_some());
    let artifact = serde_json::from_value(json!({
        "entry_id": source["id"], "cell_id": source["cell_ids"][1],
        "step_id": "Review [[Old target]]", "kind": "note", "label": "Existing result"
    }))
    .unwrap();
    board.add_artifact("test-agent", artifact).await.unwrap();

    update
        .execute(json!({"title": "Old target", "new_title": "New target"}))
        .await
        .unwrap();

    let current = json_of(get.execute(json!({"id": source["id"]})).await.unwrap());
    let ids: Vec<_> = current["cells"]
        .as_array()
        .unwrap()
        .iter()
        .map(|cell| cell["id"].clone())
        .collect();
    assert_eq!(json!(ids), source["cell_ids"]);
    assert_eq!(current["cells"][0]["body"], "[[New target]]");
    assert_eq!(
        current["cells"][1]["body"]["steps"][0]["title"],
        "Review [[New target]]"
    );
    assert_eq!(current["cells"][2], entry["cells"][2]);
    let (task, _) = board.claim("test-agent").await.unwrap().unwrap();
    assert_eq!(task.step_id.as_deref(), Some("Review [[New target]]"));
    let cell_id = source["cell_ids"][1].as_str().unwrap().parse().unwrap();
    let artifacts = board.list_artifacts(None, Some(cell_id)).await.unwrap();
    assert_eq!(
        artifacts[0].step_id.as_deref(),
        Some("Review [[New target]]")
    );
}

#[tokio::test]
async fn editing_a_legacy_entry_materializes_its_first_cell() {
    let (handle, _, get) = fixture().await;
    let id = uuid::Uuid::new_v4().to_string();
    handle
        .create_entry(wiki::storage::types::KnowledgeEntryData {
            id: id.clone(),
            title: "Legacy".into(),
            alias: Vec::new(),
            tags: Vec::new(),
            content: "Legacy body".into(),
            ctime: 1,
            mtime: 1,
        })
        .await
        .unwrap();
    let before = json_of(get.execute(json!({"id": id})).await.unwrap());
    assert!(before["cells"][0]["id"].is_null());
    let edit = WikiEditTool { handle };
    let result = json_of(
        edit.execute(json!({
            "id": id,
            "expected_revision": before["revision"],
            "old_string": "Legacy body",
            "new_string": "New body"
        }))
        .await
        .unwrap(),
    );
    let after = json_of(get.execute(json!({"id": id})).await.unwrap());
    assert_eq!(after["cells"][0]["id"], result["cell_id"]);
    assert_eq!(after["content"], "New body");
}

#[tokio::test]
async fn canvas_tools_create_connect_edit_note_stow_and_layout() {
    let storage = Arc::new(
        TursoWikiStorage::open_in_memory()
            .await
            .unwrap()
            .with_blob_store(wiki::storage::blob::MemoryBlobStore::new()),
    );
    let handle = Arc::new(start(storage));
    let read = wiki_read_registrations(handle.clone());
    let write = wiki_write_registrations(handle.clone());
    let find = |name: &str| {
        read.iter()
            .chain(&write)
            .find(|reg| reg.definition.name == name)
            .unwrap_or_else(|| panic!("missing tool {name}"))
            .implementation
            .as_ref()
    };

    // 1. wiki_create: multi-cell canvas with ref_id, edges, auto DAG layout, and group wrap_ref_ids
    let created = json_of(
        find("wiki_create")
            .execute(json!({
                "title": "Linear Algebra Canvas",
                "cells": [
                    { "ref_id": "core", "kind": "md", "body": "# Vector Spaces\nCore definitions." },
                    { "ref_id": "caveat", "kind": "note", "body": "Watch out for basis dependence." },
                    { "ref_id": "grp", "kind": "group", "body": { "label": "Foundations" }, "wrap_ref_ids": ["core", "caveat"] }
                ],
                "edges": [
                    { "from": "core", "to": "caveat", "label": "caveat", "color": "3" }
                ]
            }))
            .await
            .unwrap(),
    );
    let entry_id = created["id"].as_str().unwrap().to_string();
    let core_id = created["cell_refs"]["core"].as_str().unwrap().to_string();
    let caveat_id = created["cell_refs"]["caveat"].as_str().unwrap().to_string();
    let grp_id = created["cell_refs"]["grp"].as_str().unwrap().to_string();
    let edge_id = created["edge_ids"][0].as_str().unwrap().to_string();

    // 2. wiki_get(summary_only: true) returns compact previews, layouts, edges, and omits full content/body
    let summary = json_of(
        find("wiki_get")
            .execute(json!({ "title": "Linear Algebra Canvas", "summary_only": true }))
            .await
            .unwrap(),
    );
    assert!(summary.get("content").is_none());
    assert_eq!(summary["edges"].as_array().unwrap().len(), 1);
    let summary_cells = summary["cells"].as_array().unwrap();
    assert_eq!(summary_cells.len(), 3);
    assert!(summary_cells[0].get("body").is_none());
    assert_eq!(summary_cells[0]["preview"], "Vector Spaces");
    // DAG auto-layout placed `caveat` to the right of `core`
    let core_x = summary_cells[0]["layout"]["x"].as_f64().unwrap();
    let caveat_x = summary_cells[1]["layout"]["x"].as_f64().unwrap();
    assert!(
        caveat_x > core_x,
        "DAG layout should put target in next column"
    );
    // Group wraps both `core` and `caveat`
    let grp_x = summary_cells[2]["layout"]["x"].as_f64().unwrap();
    let grp_w = summary_cells[2]["layout"]["width"].as_f64().unwrap();
    assert!(grp_x < core_x);
    assert!(grp_x + grp_w > caveat_x);

    // 3. wiki_get(cell_id) returns only connected edges
    let single = json_of(
        find("wiki_get")
            .execute(json!({ "id": entry_id, "cell_id": grp_id }))
            .await
            .unwrap(),
    );
    assert_eq!(single["edges"].as_array().unwrap().len(), 0);
    let single_core = json_of(
        find("wiki_get")
            .execute(json!({ "id": entry_id, "cell_id": core_id }))
            .await
            .unwrap(),
    );
    assert_eq!(single_core["edges"].as_array().unwrap().len(), 1);

    // 4. wiki_edit and wiki_patch work on `note` cells
    let rev = summary["revision"].as_i64().unwrap();
    let edited_note = json_of(
        find("wiki_edit")
            .execute(json!({
                "id": entry_id,
                "cell_id": caveat_id,
                "expected_revision": rev,
                "old_string": "Watch out for basis dependence.",
                "new_string": "Basis choice changes coordinates, not the linear map."
            }))
            .await
            .unwrap(),
    );
    let rev = edited_note["revision"].as_i64().unwrap();
    let patched_note = json_of(
        find("wiki_patch")
            .execute(json!({
                "id": entry_id,
                "cell_id": caveat_id,
                "expected_revision": rev,
                "patch": "*** Begin Patch\n*** Update File: note\n@@\n-Basis choice changes coordinates, not the linear map.\n+Basis choice changes coordinates, not the underlying map.\n*** End Patch"
            }))
            .await
            .unwrap(),
    );
    let rev = patched_note["revision"].as_i64().unwrap();

    // 5. wiki_write_cell insert with near_cell_id + connect + returned layout & edge_id
    let inserted = json_of(
        find("wiki_write_cell")
            .execute(json!({
                "id": entry_id,
                "expected_revision": rev,
                "operation": "insert",
                "kind": "md",
                "body": "## Eigenvalues\n$Av = \\lambda v$",
                "near_cell_id": core_id,
                "placement": "below",
                "connect": { "label": "leads to", "direction": "from_near" }
            }))
            .await
            .unwrap(),
    );
    let eigen_id = inserted["cell_id"].as_str().unwrap().to_string();
    let rev = inserted["revision"].as_i64().unwrap();
    assert!(inserted["layout"]["y"].as_f64().is_some());
    assert!(inserted["edge_id"].as_str().is_some());

    // 6. wiki_write_cell converts md <-> note and supports stored archive/restore
    let converted = json_of(
        find("wiki_write_cell")
            .execute(json!({
                "id": entry_id,
                "expected_revision": rev,
                "operation": "update",
                "cell_id": caveat_id,
                "kind": "md"
            }))
            .await
            .unwrap(),
    );
    let rev = converted["revision"].as_i64().unwrap();
    let stowed = json_of(
        find("wiki_write_cell")
            .execute(json!({
                "id": entry_id,
                "expected_revision": rev,
                "operation": "update",
                "cell_id": eigen_id,
                "stored": true
            }))
            .await
            .unwrap(),
    );
    assert_eq!(stowed["stored"], true);
    let rev = stowed["revision"].as_i64().unwrap();

    // Self-loop and stowed endpoints fail with ValidationFailed (not ExecutionFailed)
    let self_loop = find("wiki_write_edge")
        .execute(json!({
            "id": entry_id,
            "operation": "upsert",
            "from_cell_id": core_id,
            "to_cell_id": core_id
        }))
        .await;
    assert!(validation_message(self_loop).contains("自身"));

    let stowed_edge = find("wiki_write_edge")
        .execute(json!({
            "id": entry_id,
            "operation": "upsert",
            "from_cell_id": core_id,
            "to_cell_id": eigen_id
        }))
        .await;
    assert!(validation_message(stowed_edge).contains("收纳"));

    // 7. wiki_write_edge partial update preserves endpoints/color while changing label
    let updated_edge = json_of(
        find("wiki_write_edge")
            .execute(json!({
                "id": entry_id,
                "operation": "upsert",
                "edge_id": edge_id,
                "label": "key insight"
            }))
            .await
            .unwrap(),
    );
    assert_eq!(updated_edge["edge"]["label"], "key insight");
    assert_eq!(updated_edge["edge"]["color"], "3");
    assert_eq!(updated_edge["edge"]["from_cell_id"], core_id);

    // Restore eigen_id back to canvas
    let restored_cell = json_of(
        find("wiki_write_cell")
            .execute(json!({
                "id": entry_id,
                "expected_revision": rev,
                "operation": "update",
                "cell_id": eigen_id,
                "stored": false
            }))
            .await
            .unwrap(),
    );
    let rev_before_layout = restored_cell["revision"].as_i64().unwrap();

    // 8. wiki_layout_canvas arranges, colors, wraps group, and upserts edge WITHOUT bumping revision
    let laid_out = json_of(
        find("wiki_layout_canvas")
            .execute(json!({
                "id": entry_id,
                "arrange": "grid",
                "columns": 2,
                "cell_layouts": [
                    { "cell_id": core_id, "color": "4" },
                    { "cell_id": grp_id, "wrap_cell_ids": [core_id, eigen_id], "color": "2" }
                ],
                "edges_upsert": [
                    { "from_cell_id": core_id, "to_cell_id": eigen_id, "label": "spectral" }
                ]
            }))
            .await
            .unwrap(),
    );
    assert_eq!(laid_out["edges"].as_array().unwrap().len(), 2);
    let after_layout = json_of(
        find("wiki_get")
            .execute(json!({ "id": entry_id }))
            .await
            .unwrap(),
    );
    assert_eq!(
        after_layout["revision"].as_i64().unwrap(),
        rev_before_layout,
        "wiki_layout_canvas must not create redundant version snapshots"
    );
    let core_after = after_layout["cells"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == core_id)
        .unwrap();
    assert_eq!(core_after["layout"]["color"], "4");

    // 9. wiki_attach_image returns cell_body ready for wiki_write_cell(kind: "image")
    let tiny_svg = base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        b"<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'></svg>",
    );
    let img = json_of(
        find("wiki_attach_image")
            .execute(json!({
                "id": entry_id,
                "filename": "basis.svg",
                "data_base64": tiny_svg
            }))
            .await
            .unwrap(),
    );
    assert_eq!(img["cell_body"]["entry_id"], entry_id);
    assert_eq!(img["cell_body"]["filename"], "basis.svg");
    assert_eq!(img["cell_body"]["attachment_id"], img["attachment_id"]);
}
