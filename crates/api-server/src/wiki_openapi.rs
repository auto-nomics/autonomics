//! OpenAPI contract for the wiki HTTP module.
//! Paths include their gateway mount prefix, `/api/v1/wiki`.
//!
//! The wire types themselves (`KnowledgeEntryData`, `ListEntrySummary`,
//! `SearchHit`, ...) come from the `wiki` crate behind its `schema` feature;
//! this module only declares the document and the envelopes that handlers
//! currently build as dynamic JSON.
use utoipa::OpenApi;

#[derive(utoipa::ToSchema)]
#[allow(dead_code)] // Schema-only DTO: the actual handler reads multipart fields.
pub(crate) struct AttachmentUpload {
    /// Image bytes (maximum 50 MiB); the file name's extension picks the MIME type.
    #[schema(value_type = String, format = Binary)]
    file: Vec<u8>,
}

/// `GET /tasks` answers with a page of task-board tasks.
#[derive(utoipa::ToSchema)]
#[allow(dead_code)]
pub(crate) struct TaskListResponse {
    tasks: Vec<wiki::task_board::Task>,
}

#[derive(utoipa::ToSchema)]
#[allow(dead_code)]
pub(crate) struct TaskCreatedResponse {
    id: String,
}

/// `GET /artifacts` answers with a page of task-board artifacts.
#[derive(utoipa::ToSchema)]
#[allow(dead_code)]
pub(crate) struct ArtifactListResponse {
    artifacts: Vec<wiki::task_board::Artifact>,
}

#[derive(utoipa::ToSchema)]
#[allow(dead_code)]
pub(crate) struct ArtifactCreatedResponse {
    id: String,
}

/// One cell as the wire renders it: the typed body stays dynamic JSON.
#[derive(utoipa::ToSchema)]
#[allow(dead_code)]
pub(crate) struct CellOut {
    id: String,
    position: i64,
    kind: String,
    body: serde_json::Value,
    stored: bool,
    layout: wiki::cells::CellLayout,
}

/// `GET`/`PUT /entries/{id}/cells` answers with the entry's cells and canvas edges.
#[derive(utoipa::ToSchema)]
#[allow(dead_code)]
pub(crate) struct CellsResponse {
    id: String,
    mtime: i64,
    cells: Vec<CellOut>,
    edges: Vec<wiki::cells::CanvasEdge>,
}

/// `PATCH /entries/{id}/canvas` answers with the updated mtime and canvas edges.
#[derive(utoipa::ToSchema)]
#[allow(dead_code)]
pub(crate) struct PatchCanvasResponse {
    id: String,
    mtime: i64,
    edges: Vec<wiki::cells::CanvasEdge>,
}

#[derive(utoipa::ToSchema)]
#[allow(dead_code)]
pub(crate) struct HealthResponse {
    status: String,
}

#[derive(utoipa::ToSchema)]
#[allow(dead_code)]
pub(crate) struct CreateEntryResponse {
    id: String,
    title: String,
}

/// A summary when listing, or a full entry for an exact-title lookup.
#[derive(utoipa::ToSchema)]
#[serde(untagged)]
#[allow(dead_code)]
pub(crate) enum EntryListItem {
    Summary(wiki::storage::types::ListEntrySummary),
    Full(wiki::storage::types::KnowledgeEntryData),
}

/// `GET /entries` answers with a page of summaries, or when `title` is
/// given with the one full entry having that title.
#[derive(utoipa::ToSchema)]
#[allow(dead_code)]
pub(crate) struct EntryListResponse {
    /// Number of returned summaries. Absent for an exact-title lookup.
    count: Option<usize>,
    entries: Vec<EntryListItem>,
}

#[derive(utoipa::ToSchema)]
#[allow(dead_code)]
pub(crate) struct UpdateEntryResponse {
    entry: wiki::storage::types::KnowledgeEntryData,
    /// Number of referencing entries whose `[[links]]` were rewritten by a rename.
    renamed_count: usize,
}

#[derive(utoipa::ToSchema)]
#[allow(dead_code)]
pub(crate) struct PutContentResponse {
    id: String,
    title: String,
    /// Body length in bytes.
    size: usize,
    /// Modification time just stored; pass it as the next `expected_mtime`.
    mtime: i64,
}

#[derive(utoipa::ToSchema)]
#[allow(dead_code)]
pub(crate) struct IdResponse {
    /// Whether the requested change was applied.
    #[schema(example = true)]
    applied: bool,
    id: String,
}

/// The recycle-bin handlers answer `{ "<verb>": true, "id": ... }`.
macro_rules! acknowledged {
    ($name:ident, $verb:ident) => {
        #[derive(utoipa::ToSchema)]
        #[allow(dead_code)]
        pub(crate) struct $name {
            #[schema(example = true)]
            $verb: bool,
            id: String,
        }
    };
}
acknowledged!(DeleteResponse, deleted);
acknowledged!(RestoreResponse, restored);
acknowledged!(PurgeResponse, purged);

#[derive(utoipa::ToSchema)]
#[allow(dead_code)]
pub(crate) struct RecycleResponse {
    count: usize,
    items: Vec<wiki::storage::types::RecycleItem>,
}

#[derive(utoipa::ToSchema)]
#[allow(dead_code)]
pub(crate) struct VersionListResponse {
    count: usize,
    versions: Vec<wiki::storage::types::EntryVersionSummary>,
}

#[derive(utoipa::ToSchema)]
#[allow(dead_code)]
pub(crate) struct VersionResponse {
    version: i64,
    entry: wiki::storage::types::KnowledgeEntryData,
}

#[derive(utoipa::ToSchema)]
#[allow(dead_code)]
pub(crate) struct RollbackResponse {
    /// Version whose content is now current; the rollback itself is a new version.
    rolled_back_to: i64,
    id: String,
}

#[derive(utoipa::ToSchema)]
#[allow(dead_code)]
pub(crate) struct SearchResponse {
    /// Entry ids ranked by BM25 score.
    results: Vec<wiki::storage::types::SearchHit>,
}

#[derive(utoipa::ToSchema)]
#[allow(dead_code)]
pub(crate) struct GraphEdge {
    source: String,
    target: String,
}

#[derive(utoipa::ToSchema)]
#[allow(dead_code)]
pub(crate) struct GraphResponse {
    /// One page of entry summaries.
    nodes: Vec<wiki::storage::types::ListEntrySummary>,
    /// Outgoing links between the page's nodes, by entry id.
    edges: Vec<GraphEdge>,
    /// Offset of the next page; null when this is the last page.
    next_offset: Option<usize>,
}

#[derive(utoipa::ToSchema)]
#[allow(dead_code)]
pub(crate) struct EntryRef {
    id: String,
    title: String,
}

#[derive(utoipa::ToSchema)]
#[allow(dead_code)]
pub(crate) struct LinksResponse {
    entry: EntryRef,
    /// Entries this one links to.
    out_links: Vec<EntryRef>,
    /// Entries linking to this one.
    in_links: Vec<EntryRef>,
}

#[derive(utoipa::ToSchema)]
#[allow(dead_code)]
pub(crate) struct MentionsResponse {
    count: usize,
    /// Entries that name this one without linking it.
    unlinked_mentions: Vec<EntryRef>,
}

#[derive(utoipa::ToSchema)]
#[allow(dead_code)]
pub(crate) struct AttachmentResponse {
    attachment_id: String,
    entry_id: String,
    filename: String,
    mime: String,
    /// Size in bytes.
    size: i64,
    /// Hex sha256 of the content; also the ETag of the raw download.
    sha256: String,
    /// Unix time (seconds).
    created_at: i64,
}

#[derive(utoipa::ToSchema)]
#[allow(dead_code)]
pub(crate) struct AttachmentListResponse {
    count: usize,
    attachments: Vec<AttachmentResponse>,
}

#[derive(utoipa::ToSchema)]
#[allow(dead_code)]
pub(crate) struct DemoAttachmentResponse {
    attachment: AttachmentResponse,
    markdown: String,
}

#[derive(utoipa::ToSchema)]
#[allow(dead_code)]
pub(crate) struct DemoSourceResponse {
    attachment: AttachmentResponse,
    markdown: String,
    source: String,
}

#[derive(utoipa::ToSchema)]
#[allow(dead_code)]
pub(crate) struct ExcalidrawAttachmentResponse {
    attachment: AttachmentResponse,
    markdown: String,
}

#[derive(utoipa::ToSchema)]
#[allow(dead_code)]
pub(crate) struct ExcalidrawSourceResponse {
    attachment: AttachmentResponse,
    markdown: String,
    source: String,
}

#[derive(utoipa::ToSchema)]
#[allow(dead_code)]
pub(crate) struct DetachResponse {
    detached: bool,
    attachment_id: String,
}

#[derive(OpenApi)]
#[openapi(
    paths(
        crate::wiki::health,
        crate::wiki::list_entries,
        crate::wiki::create_entry,
        crate::wiki::get_entry,
        crate::wiki::update_entry,
        crate::wiki::put_entry_content,
        crate::wiki::delete_entry,
        crate::wiki::restore_entry,
        crate::wiki::purge_entry,
        crate::wiki::recycle,
        crate::wiki::list_versions,
        crate::wiki::get_version,
        crate::wiki::restore_version,
        crate::wiki::search_get,
        crate::wiki::search_post,
        crate::wiki::graph,
        crate::wiki::links,
        crate::wiki::mentions,
        crate::wiki::list_attachments,
        crate::wiki::upload_attachment,
        crate::wiki::download_attachment,
        crate::wiki::save_demo,
        crate::wiki::read_demo,
        crate::wiki::save_excalidraw,
        crate::wiki::read_excalidraw,
        crate::wiki::detach_attachment,
        crate::wiki::list_tasks,
        crate::wiki::create_task,
        crate::wiki::get_cells,
        crate::wiki::put_cells,
        crate::wiki::patch_canvas,
        crate::wiki::list_artifacts,
        crate::wiki::create_artifact,
    ),
    components(schemas(
        wiki::storage::types::KnowledgeEntryData,
        wiki::storage::types::ListEntrySummary,
        wiki::storage::types::SearchHit,
        wiki::storage::types::EntryVersionSummary,
        wiki::storage::types::RecycleItem,
        crate::wiki::ApiError,
        EntryListItem,
        crate::wiki::CreateEntryBody,
        crate::wiki::UpdateEntryBody,
        crate::wiki::PutContentBody,
        crate::wiki::SearchBody,
        crate::wiki::PutCellsBody,
        crate::wiki::PatchCanvasBody,
        crate::wiki::CellBodyIn,
        wiki::cells::CellLayout,
        wiki::cells::CanvasEdge,
        wiki::cells::CanvasEdgeInput,
        wiki::cells::CellLayoutPatch,
        wiki::task_board::Task,
        wiki::task_board::NewTask,
        wiki::task_board::Artifact,
        wiki::task_board::NewArtifact,
        TaskListResponse,
        TaskCreatedResponse,
        ArtifactListResponse,
        ArtifactCreatedResponse,
        CellOut,
        CellsResponse,
        PatchCanvasResponse,
    )),
    tags(
        (name = "wiki", description = "Wiki service health"),
        (name = "wiki-entries", description = "Entries, metadata, content and the recycle bin"),
        (name = "wiki-versions", description = "Version snapshots and rollback"),
        (name = "wiki-search", description = "BM25 search"),
        (name = "wiki-links", description = "Links, mentions and the entry graph"),
        (name = "wiki-attachments", description = "Image, TSX demo and Excalidraw drawing attachments"),
        (name = "wiki-tasks", description = "Task board tasks and artifacts"),
        (name = "wiki-cells", description = "Structured entry cells"),
    )
)]
pub struct WikiApiDoc;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::BTreeSet;
    use syn::visit::Visit;

    #[tokio::test]
    async fn demo_attachment_source_roundtrip_and_inert_download() {
        use axum::body::{Body, to_bytes};
        use axum::http::{Request, StatusCode, header};
        use std::sync::Arc;
        use tower::ServiceExt;
        use wiki::storage::blob::MemoryBlobStore;
        use wiki::storage::turso_wiki_storage::TursoWikiStorage;

        let storage = TursoWikiStorage::open_in_memory()
            .await
            .unwrap()
            .with_blob_store(MemoryBlobStore::new());
        let handle = Arc::new(wiki::service::start(Arc::new(storage)));
        let id = uuid::Uuid::new_v4().to_string();
        handle
            .create_entry(wiki::storage::types::KnowledgeEntryData {
                id: id.clone(),
                title: "Demo".into(),
                alias: vec![],
                tags: vec![],
                content: String::new(),
                ctime: 1,
                mtime: 1,
            })
            .await
            .unwrap();
        let app = crate::wiki::router(handle);
        let source = "export default () => <h1>Demo</h1>;";
        let created = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/entries/{id}/demos"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({ "filename": "demo.tsx", "source": source }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(created.status(), StatusCode::CREATED);
        let body: serde_json::Value =
            serde_json::from_slice(&to_bytes(created.into_body(), 1 << 20).await.unwrap()).unwrap();
        let demo = body["attachment"]["attachment_id"].as_str().unwrap();
        assert!(body["markdown"].as_str().unwrap().contains("wiki-demo://"));

        let read = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/entries/{id}/attachments/{demo}/demo"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(read.status(), StatusCode::OK);
        let read: serde_json::Value =
            serde_json::from_slice(&to_bytes(read.into_body(), 1 << 20).await.unwrap()).unwrap();
        assert_eq!(read["source"], source);

        let raw = app
            .oneshot(
                Request::builder()
                    .uri(format!("/entries/{id}/attachments/{demo}/raw"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            raw.headers()[header::CONTENT_TYPE],
            "text/plain; charset=utf-8"
        );
        assert_eq!(
            raw.headers()[header::CONTENT_DISPOSITION],
            "attachment; filename=\"demo.tsx\""
        );
        assert_eq!(
            to_bytes(raw.into_body(), 1 << 20).await.unwrap().as_ref(),
            source.as_bytes()
        );
    }

    #[tokio::test]
    async fn excalidraw_drawing_roundtrip_and_inert_download() {
        use axum::body::{Body, to_bytes};
        use axum::http::{Request, StatusCode, header};
        use std::sync::Arc;
        use tower::ServiceExt;
        use wiki::storage::blob::MemoryBlobStore;
        use wiki::storage::turso_wiki_storage::TursoWikiStorage;

        let storage = TursoWikiStorage::open_in_memory()
            .await
            .unwrap()
            .with_blob_store(MemoryBlobStore::new());
        let handle = Arc::new(wiki::service::start(Arc::new(storage)));
        let id = uuid::Uuid::new_v4().to_string();
        handle
            .create_entry(wiki::storage::types::KnowledgeEntryData {
                id: id.clone(),
                title: "Drawing".into(),
                alias: vec![],
                tags: vec![],
                content: String::new(),
                ctime: 1,
                mtime: 1,
            })
            .await
            .unwrap();
        let app = crate::wiki::router(handle);
        let scene = r#"{"type":"excalidraw","elements":[{"type":"rectangle","x":0,"y":0,"width":120,"height":60},{"type":"text","x":10,"y":10,"text":"样本测序"}]}"#;
        let save = |source: &str, previous: Option<&str>| {
            let app = app.clone();
            let id = id.clone();
            let source = source.to_string();
            let previous = previous.map(str::to_string);
            async move {
                app.oneshot(
                    Request::builder()
                        .method("POST")
                        .uri(format!("/entries/{id}/excalidraw"))
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(
                            json!({ "filename": "pipeline.excalidraw", "source": source,
                                    "previous_attachment_id": previous })
                            .to_string(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap()
            }
        };
        let created = save(scene, None).await;
        assert_eq!(created.status(), StatusCode::CREATED);
        let body: serde_json::Value =
            serde_json::from_slice(&to_bytes(created.into_body(), 1 << 20).await.unwrap()).unwrap();
        let drawing = body["attachment"]["attachment_id"].as_str().unwrap();
        let markdown = body["markdown"].as_str().unwrap();
        assert!(markdown.contains("wiki-excalidraw://"));
        assert!(markdown.contains("title pipeline"));
        assert!(markdown.contains("text 样本测序"));

        let read = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/entries/{id}/attachments/{drawing}/excalidraw"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(read.status(), StatusCode::OK);
        let read: serde_json::Value =
            serde_json::from_slice(&to_bytes(read.into_body(), 1 << 20).await.unwrap()).unwrap();
        assert_eq!(read["source"], scene);

        let raw = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/entries/{id}/attachments/{drawing}/raw"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            raw.headers()[header::CONTENT_TYPE],
            "application/json; charset=utf-8"
        );
        assert_eq!(
            raw.headers()[header::CONTENT_DISPOSITION],
            "attachment; filename=\"pipeline.excalidraw\""
        );

        // A revision must name a drawing of the same entry.
        assert_eq!(
            save(scene, Some(&uuid::Uuid::new_v4().to_string()))
                .await
                .status(),
            StatusCode::NOT_FOUND
        );
        let bad = save(r#"{"type":"excalidraw","elements":[{"x":1}]}"#, None).await;
        assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
        let revision = save(scene, Some(drawing)).await;
        assert_eq!(revision.status(), StatusCode::CREATED);
        let revision: serde_json::Value =
            serde_json::from_slice(&to_bytes(revision.into_body(), 1 << 20).await.unwrap())
                .unwrap();
        let next = revision["attachment"]["attachment_id"].as_str().unwrap();
        assert_ne!(next, drawing);
    }

    const METHODS: &[&str] = &[
        "get", "post", "put", "patch", "delete", "head", "options", "trace",
    ];

    #[derive(Default)]
    struct RouteMethods(BTreeSet<String>);
    impl<'ast> Visit<'ast> for RouteMethods {
        fn visit_expr_call(&mut self, node: &'ast syn::ExprCall) {
            if let syn::Expr::Path(path) = &*node.func {
                // The wiki router binds `delete` under the alias `rdelete`.
                let name = match path
                    .path
                    .segments
                    .last()
                    .unwrap()
                    .ident
                    .to_string()
                    .as_str()
                {
                    "rdelete" => "delete".to_string(),
                    other => other.to_string(),
                };
                if METHODS.contains(&name.as_str()) {
                    self.0.insert(name);
                }
            }
            syn::visit::visit_expr_call(self, node);
        }
        fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
            let name = node.method.to_string();
            if METHODS.contains(&name.as_str()) {
                self.0.insert(name);
            }
            syn::visit::visit_expr_method_call(self, node);
        }
    }

    #[derive(Default)]
    struct Routes(BTreeSet<(String, String)>);
    impl<'ast> Visit<'ast> for Routes {
        fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
            if node.method == "route" {
                let syn::Expr::Lit(path) = &node.args[0] else {
                    panic!("route must have a literal path")
                };
                let syn::Lit::Str(path) = &path.lit else {
                    panic!("route path must be a string")
                };
                let mut methods = RouteMethods::default();
                methods.visit_expr(&node.args[1]);
                for method in methods.0 {
                    self.0
                        .insert((format!("/api/v1/wiki{}", path.value()), method));
                }
            }
            syn::visit::visit_expr_method_call(self, node);
        }
    }

    fn operation<'a>(
        doc: &'a serde_json::Value,
        method: &str,
        path: &str,
    ) -> &'a serde_json::Value {
        &doc["paths"][path][method]
    }

    #[test]
    fn every_wiki_route_is_documented_with_the_correct_method() {
        let file = syn::parse_file(include_str!("wiki.rs")).unwrap();
        let router = file
            .items
            .iter()
            .find_map(|item| match item {
                syn::Item::Fn(function) if function.sig.ident == "router" => Some(function),
                _ => None,
            })
            .unwrap();
        let mut routes = Routes::default();
        routes.visit_block(&router.block);
        let doc = serde_json::to_value(WikiApiDoc::openapi()).unwrap();
        let mut documented = BTreeSet::new();
        let mut ids = BTreeSet::new();
        for (path, item) in doc["paths"].as_object().unwrap() {
            for (method, operation) in item.as_object().unwrap() {
                if !METHODS.contains(&method.as_str()) {
                    continue;
                }
                documented.insert((path.clone(), method.clone()));
                assert!(
                    ids.insert(operation["operationId"].as_str().unwrap()),
                    "duplicate operationId at {method} {path}"
                );
                for segment in path.split('/').filter(|s| s.starts_with('{')) {
                    let name = segment.trim_matches(['{', '}']);
                    assert!(
                        operation["parameters"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|p| p["name"] == name
                                && p["in"] == "path"
                                && p["required"] == true),
                        "missing required path parameter {name} in {method} {path}"
                    );
                }
            }
        }
        assert_eq!(documented, routes.0);
    }

    fn assert_references(value: &serde_json::Value, root: &serde_json::Value) {
        match value {
            serde_json::Value::Object(fields) => {
                if let Some(reference) = fields.get("$ref").and_then(serde_json::Value::as_str) {
                    assert!(
                        root.pointer(reference.strip_prefix('#').unwrap()).is_some(),
                        "unresolved schema: {reference}"
                    );
                }
                for child in fields.values() {
                    assert_references(child, root);
                }
            }
            serde_json::Value::Array(items) => {
                for item in items {
                    assert_references(item, root);
                }
            }
            _ => {}
        }
    }

    #[test]
    fn schemas_uploads_and_query_parameters_are_usable() {
        let doc = serde_json::to_value(WikiApiDoc::openapi()).unwrap();
        assert_references(&doc, &doc);

        let schemas = &doc["components"]["schemas"];
        assert!(schemas["KnowledgeEntryData"]["properties"]["content"].is_object());
        assert_eq!(
            schemas["SearchHit"]["properties"]["score"]["format"],
            "double"
        );
        assert_eq!(
            schemas["UpdateEntryBody"]["properties"]["expected_mtime"]["format"],
            "int64"
        );

        // The wiki wire types must stay in sync with what the handlers serialise.
        let entry: wiki::storage::types::KnowledgeEntryData = serde_json::from_value(json!({
            "id": "s", "title": "s", "alias": [], "tags": [],
            "content": "s", "ctime": 0, "mtime": 0,
        }))
        .unwrap();
        assert_eq!(entry.title, "s");
        let listed = schemas["KnowledgeEntryData"]["properties"]
            .as_object()
            .unwrap()
            .keys()
            .collect::<BTreeSet<_>>();
        let serialised = serde_json::to_value(&entry).unwrap();
        let serialised = serialised.as_object().unwrap();
        for key in serialised.keys() {
            assert!(listed.contains(key), "schema lacks serialised field {key}");
        }

        let items = schemas["EntryListItem"]["oneOf"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v["$ref"].as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            items,
            [
                "#/components/schemas/ListEntrySummary",
                "#/components/schemas/KnowledgeEntryData"
            ]
        );
        let errors = operation(&doc, "get", "/api/v1/wiki/entries/{id}")["responses"]["404"]["content"]
            ["application/json"]["schema"]["$ref"]
            .as_str();
        assert_eq!(errors, Some("#/components/schemas/WikiError"));
        let delete = &schemas["DeleteResponse"]["properties"];
        assert!(delete["deleted"].is_object() && delete.get("applied").is_none());

        let upload = &doc["paths"]["/api/v1/wiki/entries/{id}/attachments"]["post"]["requestBody"]
            ["content"];
        assert!(upload.get("multipart/form-data").is_some());
        assert_eq!(
            schemas["AttachmentUpload"]["properties"]["file"]["format"],
            "binary"
        );

        // Query DTOs are expanded into individual parameters; each carries
        // the field's own schema.
        let query_param = |path: &str, name: &str| {
            operation(&doc, "get", path)["parameters"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["name"] == name && p["in"] == "query")
                .unwrap_or_else(|| panic!("missing query parameter {name} in GET {path}"))
                .clone()
        };
        let title = query_param("/api/v1/wiki/entries", "title");
        assert_eq!(title["required"], false);
        // Optional query fields are nullable: `["string", "null"]`.
        assert_eq!(title["schema"]["type"], json!(["string", "null"]));
        assert!(title["description"].as_str().is_some());
        assert_eq!(
            query_param("/api/v1/wiki/entries", "since")["schema"]["format"],
            "int64"
        );
        let limit = query_param("/api/v1/wiki/entries", "limit");
        assert_eq!(limit["schema"]["minimum"], 1);
        assert_eq!(limit["schema"]["maximum"], 200);
        assert_eq!(
            query_param("/api/v1/wiki/search", "q")["schema"]["type"],
            json!(["string", "null"])
        );

        let version =
            operation(&doc, "get", "/api/v1/wiki/entries/{id}/versions/{version}")["parameters"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["name"] == "version")
                .unwrap();
        assert_eq!(version["schema"]["format"], "int64");

        assert!(
            operation(&doc, "get", "/api/v1/wiki/recycle")
                .get("requestBody")
                .is_none()
        );
    }
}
