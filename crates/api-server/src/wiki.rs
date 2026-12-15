//! Wiki REST module: entries / recycle bin / versions / search / links /
//! mentions / attachments, all funneled through the worker handle.
//!
//! Mounted at `/api/v1/wiki`. The state is the worker handle
//! (`Arc<WikiHandle>`); the wiki feature has no runtime gate.

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Multipart, Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{delete as rdelete, get, patch, post, put},
};
use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Value, json};
use wiki::service::WikiHandle;
use wiki::storage::types::{ListFilter, SearchFilter};

const MAX_UPLOAD_BYTES: usize = wiki::attachments::MAX_IMAGE_BYTES;

#[derive(Deserialize, Default, utoipa::IntoParams)]
pub(crate) struct ListQuery {
    /// Exact title lookup. Returns that one full entry instead of a summary page.
    title: Option<String>,
    /// Comma-separated tags; an entry must carry all of them.
    tags: Option<String>,
    /// Only entries modified at or after this unix time (seconds).
    since: Option<i64>,
    /// Only entries modified at or before this unix time (seconds).
    until: Option<i64>,
    /// Page size, 1-200 (default 50).
    #[param(minimum = 1, maximum = 200)]
    limit: Option<usize>,
    /// Page offset (default 0).
    offset: Option<usize>,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct CreateEntryBody {
    /// Unique title; trimmed, and a duplicate (including recycled entries) is a 409.
    title: String,
    /// Markdown body.
    content: String,
    #[serde(default)]
    alias: Option<Vec<String>>,
    #[serde(default)]
    tags: Option<Vec<String>>,
}

#[derive(Deserialize, Default, utoipa::ToSchema)]
pub(crate) struct UpdateEntryBody {
    /// Rename the entry; `[[old title]]` links in other entries are rewritten.
    new_title: Option<String>,
    alias: Option<Vec<String>>,
    tags: Option<Vec<String>>,
    /// 乐观并发:调用方读到词条时的 `mtime`。与库中不符即 409,
    /// 不写入 —— 编辑器据此发现 agent 等他方已改过本词条。
    expected_mtime: Option<i64>,
}

#[derive(Deserialize, Default, utoipa::IntoParams)]
pub(crate) struct SearchQuery {
    /// Query text.
    q: Option<String>,
    /// Maximum number of hits (default 10).
    limit: Option<usize>,
    /// Comma-separated tags; an entry must carry all of them.
    tags: Option<String>,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct SearchBody {
    /// Query text.
    query: String,
    /// Maximum number of hits, clamped to 1-50 (default 10).
    #[serde(default = "default_search_limit")]
    limit: usize,
    /// An entry must carry all of these tags.
    #[serde(default)]
    tags: Vec<String>,
    /// Only entries modified at or after this unix time (seconds).
    #[serde(default)]
    since: Option<i64>,
    /// Only entries modified at or before this unix time (seconds).
    #[serde(default)]
    until: Option<i64>,
}

fn default_search_limit() -> usize {
    10
}

#[derive(serde::Serialize, utoipa::ToSchema)]
#[schema(as = WikiError)]
pub(crate) struct ApiError {
    error: String,
}

type ApiErr = (StatusCode, Json<ApiError>);
type ApiResult = Result<Json<Value>, ApiErr>;

fn error(status: StatusCode, message: impl Into<String>) -> ApiErr {
    (
        status,
        Json(ApiError {
            error: message.into(),
        }),
    )
}

fn internal(message: impl std::fmt::Display) -> ApiErr {
    error(StatusCode::INTERNAL_SERVER_ERROR, format!("{message}"))
}

/// wiki 错误 → HTTP:NotFound→404,撞名→409,空标题→400,worker 退场→503。
fn api_err(e: wiki::error::Error) -> ApiErr {
    match e {
        wiki::error::Error::Storage(wiki::storage::error::Error::NotFound(id)) => {
            error(StatusCode::NOT_FOUND, format!("entry not found: {id}"))
        }
        wiki::error::Error::Storage(wiki::storage::error::Error::DuplicateTitle {
            title,
            existing_id,
        }) => error(
            StatusCode::CONFLICT,
            format!("title \"{title}\" already used by entry {existing_id}"),
        ),
        wiki::error::Error::Storage(wiki::storage::error::Error::EmptyTitle) => {
            error(StatusCode::BAD_REQUEST, "title is empty after trim")
        }
        wiki::error::Error::Storage(wiki::storage::error::Error::Stale) => error(
            StatusCode::CONFLICT,
            "The entry changed elsewhere. Reload it and apply your edits again.",
        ),
        wiki::error::Error::WorkerGone(msg) => error(
            StatusCode::SERVICE_UNAVAILABLE,
            format!("wiki worker unavailable: {msg}"),
        ),
        wiki::error::Error::Storage(wiki::storage::error::Error::InvalidAttachment(message)) => {
            error(StatusCode::BAD_REQUEST, message)
        }
        wiki::error::Error::Storage(wiki::storage::error::Error::AttachmentInUse(message)) => {
            error(
                StatusCode::CONFLICT,
                format!("图片仍被引用，无法删除：{message}"),
            )
        }
        other => internal(other),
    }
}

fn parse_uuid(raw: &str, what: &str) -> Result<uuid::Uuid, ApiErr> {
    uuid::Uuid::parse_str(raw).map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            Json(ApiError {
                error: format!("invalid {what} id: {raw}"),
            }),
        )
    })
}

fn parse_tags(raw: &Option<String>) -> Vec<String> {
    raw.as_deref()
        .unwrap_or("")
        .split(',')
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .collect()
}

fn meta_json(m: &wiki::storage::types::AttachmentMeta) -> Value {
    json!({
        "attachment_id": m.id,
        "entry_id": m.entry_id,
        "filename": m.filename,
        "mime": m.mime,
        "size": m.size,
        "sha256": m.sha256,
        "created_at": m.created_at,
    })
}

pub fn router(handle: Arc<WikiHandle>) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/tasks", get(list_tasks).post(create_task))
        .route("/artifacts", get(list_artifacts).post(create_artifact))
        .route("/entries/{id}/cells", get(get_cells).put(put_cells))
        .route("/entries/{id}/canvas", patch(patch_canvas))
        .route("/entries", get(list_entries).post(create_entry))
        .route(
            "/entries/{id}",
            get(get_entry).put(update_entry).delete(delete_entry),
        )
        .route("/entries/{id}/content", put(put_entry_content))
        .route("/entries/{id}/restore", post(restore_entry))
        .route("/entries/{id}/purge", rdelete(purge_entry))
        .route("/entries/{id}/versions", get(list_versions))
        .route("/entries/{id}/versions/{version}", get(get_version))
        .route(
            "/entries/{id}/versions/{version}/restore",
            post(restore_version),
        )
        .route("/entries/{id}/links", get(links))
        .route("/entries/{id}/mentions", get(mentions))
        .route(
            "/entries/{id}/attachments",
            get(list_attachments).post(upload_attachment),
        )
        .route(
            "/entries/{id}/attachments/{attachment_id}/raw",
            get(download_attachment),
        )
        .route("/entries/{id}/demos", post(save_demo))
        .route("/entries/{id}/excalidraw", post(save_excalidraw))
        .route(
            "/entries/{id}/attachments/{attachment_id}/excalidraw",
            get(read_excalidraw),
        )
        .route(
            "/entries/{id}/attachments/{attachment_id}/demo",
            get(read_demo),
        )
        .route(
            "/entries/{id}/attachments/{attachment_id}",
            rdelete(detach_attachment),
        )
        .route("/graph", get(graph))
        .route("/search", get(search_get).post(search_post))
        .route("/recycle", get(recycle))
        .layer(DefaultBodyLimit::max(MAX_UPLOAD_BYTES + 64 * 1024))
        .with_state(handle)
}

#[utoipa::path(method(get), path = "/api/v1/wiki/health", tag = "wiki",
    operation_id = "wiki_health",
    summary = "Health",
    responses((status = 200, description = "Health", body = crate::wiki_openapi::HealthResponse, content_type = "application/json")),
)]
async fn health() -> impl IntoResponse {
    Json(json!({ "status": "ok" }))
}

// ─────────────────────── entries ───────────────────────

#[utoipa::path(method(get), path = "/api/v1/wiki/entries", tag = "wiki-entries",
    operation_id = "wiki_list_entries",
    summary = "List entries, or look one up by exact title",
    params(ListQuery),
    responses((status = 200, description = "Entry list", body = crate::wiki_openapi::EntryListResponse, content_type = "application/json"), (status = 400, description = "Invalid input (malformed UUID, empty title or invalid image)", body = ApiError, content_type = "application/json"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Entry, version or attachment not found", body = ApiError, content_type = "application/json"), (status = 503, description = "Wiki worker unavailable", body = ApiError, content_type = "application/json")),
)]
async fn list_entries(
    State(handle): State<Arc<WikiHandle>>,
    Query(query): Query<ListQuery>,
) -> ApiResult {
    // title 精确查找优先(标题可能含斜杠,不适合做路径段)。
    if let Some(title) = query.title.as_deref() {
        let entry = handle
            .find_by_title(title)
            .await
            .map_err(api_err)?
            .ok_or_else(|| {
                error(
                    StatusCode::NOT_FOUND,
                    format!("no entry titled \"{title}\""),
                )
            })?;
        return Ok(Json(json!({ "entries": [entry] })));
    }
    let entries = handle
        .list_entries(&ListFilter {
            tags: parse_tags(&query.tags),
            mtime_since: query.since,
            mtime_until: query.until,
            limit: query.limit.unwrap_or(50).clamp(1, 200),
            offset: query.offset.unwrap_or(0),
        })
        .await
        .map_err(api_err)?;
    let count = entries.len();
    Ok(Json(json!({ "count": count, "entries": entries })))
}

#[utoipa::path(method(post), path = "/api/v1/wiki/entries", tag = "wiki-entries",
    operation_id = "wiki_create_entry",
    summary = "Create entry",
    request_body(content = crate::wiki::CreateEntryBody, content_type = "application/json"),
    responses((status = 201, description = "Created entry", body = crate::wiki_openapi::CreateEntryResponse, content_type = "application/json"), (status = 400, description = "Invalid input (malformed UUID, empty title or invalid image)", body = ApiError, content_type = "application/json"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 409, description = "Duplicate title, stale expected_mtime, or attachment still referenced", body = ApiError, content_type = "application/json"), (status = 503, description = "Wiki worker unavailable", body = ApiError, content_type = "application/json")),
)]
async fn create_entry(
    State(handle): State<Arc<WikiHandle>>,
    Json(body): Json<CreateEntryBody>,
) -> ApiResult {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let entry = wiki::storage::types::KnowledgeEntryData {
        id: uuid::Uuid::new_v4().to_string(),
        title: body.title,
        alias: body.alias.unwrap_or_default(),
        tags: body.tags.unwrap_or_default(),
        content: body.content,
        ctime: now,
        mtime: now,
    };
    handle.create_entry(entry.clone()).await.map_err(api_err)?;
    Ok(Json(json!({ "id": entry.id, "title": entry.title })))
}

#[utoipa::path(method(get), path = "/api/v1/wiki/entries/{id}", tag = "wiki-entries",
    operation_id = "wiki_get_entry",
    summary = "Get entry",
    params(("id" = String, Path, /* Entry UUID */)),
    responses((status = 200, description = "Entry", body = wiki::storage::types::KnowledgeEntryData, content_type = "application/json"), (status = 400, description = "Invalid input (malformed UUID, empty title or invalid image)", body = ApiError, content_type = "application/json"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Entry, version or attachment not found", body = ApiError, content_type = "application/json"), (status = 503, description = "Wiki worker unavailable", body = ApiError, content_type = "application/json")),
)]
async fn get_entry(State(handle): State<Arc<WikiHandle>>, Path(id): Path<String>) -> ApiResult {
    let id = parse_uuid(&id, "entry")?;
    let entry = handle.get_entry(id).await.map_err(api_err)?;
    Ok(Json(json!(entry)))
}

#[utoipa::path(method(put), path = "/api/v1/wiki/entries/{id}", tag = "wiki-entries",
    operation_id = "wiki_update_entry",
    summary = "Update entry metadata (title, aliases, tags); renaming rewrites [[links]] in referencing entries",
    params(("id" = String, Path, /* Entry UUID */)),
    request_body(content = crate::wiki::UpdateEntryBody, content_type = "application/json"),
    responses((status = 200, description = "Updated entry", body = crate::wiki_openapi::UpdateEntryResponse, content_type = "application/json"), (status = 400, description = "Invalid input (malformed UUID, empty title or invalid image)", body = ApiError, content_type = "application/json"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Entry, version or attachment not found", body = ApiError, content_type = "application/json"), (status = 409, description = "Duplicate title, stale expected_mtime, or attachment still referenced", body = ApiError, content_type = "application/json"), (status = 503, description = "Wiki worker unavailable", body = ApiError, content_type = "application/json")),
)]
async fn update_entry(
    State(handle): State<Arc<WikiHandle>>,
    Path(id): Path<String>,
    Json(body): Json<UpdateEntryBody>,
) -> ApiResult {
    let id = parse_uuid(&id, "entry")?;
    let mut entry = handle.get_entry(id).await.map_err(api_err)?;
    check_mtime(body.expected_mtime, &entry)?;
    // 纯元数据合并(与工具面同语义):正文改动走 wiki_patch 端点链路
    // (edit/patch 属 agent 工具面;REST v1 以整篇 PUT 为准时不在此处)。
    let old_title = entry.title.clone();
    if let Some(new_title) = body.new_title {
        entry.title = new_title;
    }
    if let Some(alias) = body.alias {
        entry.alias = alias;
    }
    if let Some(tags) = body.tags {
        entry.tags = tags;
    }
    entry.mtime = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(entry.mtime);
    // 改名时同步改写引用方正文里的 [[旧标题]] 内链,防断链。
    let outcome = handle
        .update_entry_meta(entry, &old_title)
        .await
        .map_err(api_err)?;
    // `{ entry, renamed_count }`:词条完整收在 `entry` 里(与 GET 同形,
    // `rewrote_links_in` 明细只留给工具面),调用方再按需追加字段不会
    // 和词条字段混在同一层。
    Ok(Json(json!({
        "entry": outcome.entry,
        "renamed_count": outcome.renamed_count(),
    })))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct PutContentBody {
    /// New Markdown body, replacing the whole document.
    content: String,
    /// 乐观并发,语义同 [`UpdateEntryBody::expected_mtime`]。
    #[serde(default)]
    expected_mtime: Option<i64>,
}

/// `expected_mtime` 与词条当前 `mtime` 不符 → 409。
fn check_mtime(
    expected: Option<i64>,
    entry: &wiki::storage::types::KnowledgeEntryData,
) -> Result<(), ApiErr> {
    match expected {
        Some(expected) if expected != entry.mtime => Err(error(
            StatusCode::CONFLICT,
            format!(
                "词条已被其他来源修改(当前 mtime {}),请加载最新版本后再保存",
                entry.mtime
            ),
        )),
        _ => Ok(()),
    }
}

/// 整篇替换正文(存储层同事务重建倒排/链接/版本快照)。元数据更新走
/// `PUT /entries/{id}`。
#[utoipa::path(method(put), path = "/api/v1/wiki/entries/{id}/content", tag = "wiki-entries",
    operation_id = "wiki_put_entry_content",
    summary = "Replace entry content (whole document)",
    params(("id" = String, Path, /* Entry UUID */)),
    request_body(content = crate::wiki::PutContentBody, content_type = "application/json"),
    responses((status = 200, description = "Saved content", body = crate::wiki_openapi::PutContentResponse, content_type = "application/json"), (status = 400, description = "Invalid input (malformed UUID, empty title or invalid image)", body = ApiError, content_type = "application/json"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Entry, version or attachment not found", body = ApiError, content_type = "application/json"), (status = 409, description = "Duplicate title, stale expected_mtime, or attachment still referenced", body = ApiError, content_type = "application/json"), (status = 503, description = "Wiki worker unavailable", body = ApiError, content_type = "application/json")),
)]
async fn put_entry_content(
    State(handle): State<Arc<WikiHandle>>,
    Path(id): Path<String>,
    Json(body): Json<PutContentBody>,
) -> ApiResult {
    let id = parse_uuid(&id, "entry")?;
    let mut entry = handle.get_entry(id).await.map_err(api_err)?;
    check_mtime(body.expected_mtime, &entry)?;
    entry.content = body.content;
    entry.mtime = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(entry.mtime);
    handle.update_entry(entry.clone()).await.map_err(api_err)?;
    // `mtime` 是刚落库的新值:调用方带着它做下一次 `expected_mtime`。
    Ok(Json(json!({
        "id": entry.id,
        "title": entry.title,
        "size": entry.content.len(),
        "mtime": entry.mtime,
    })))
}

#[utoipa::path(method(delete), path = "/api/v1/wiki/entries/{id}", tag = "wiki-entries",
    operation_id = "wiki_delete_entry",
    summary = "Move entry to the recycle bin",
    params(("id" = String, Path, /* Entry UUID */)),
    responses((status = 200, description = "Deleted", body = crate::wiki_openapi::DeleteResponse, content_type = "application/json"), (status = 400, description = "Invalid input (malformed UUID, empty title or invalid image)", body = ApiError, content_type = "application/json"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Entry, version or attachment not found", body = ApiError, content_type = "application/json"), (status = 503, description = "Wiki worker unavailable", body = ApiError, content_type = "application/json")),
)]
async fn delete_entry(State(handle): State<Arc<WikiHandle>>, Path(id): Path<String>) -> ApiResult {
    let id = parse_uuid(&id, "entry")?;
    handle.delete_entry(id).await.map_err(api_err)?;
    Ok(Json(json!({ "deleted": true, "id": id })))
}

#[utoipa::path(method(post), path = "/api/v1/wiki/entries/{id}/restore", tag = "wiki-entries",
    operation_id = "wiki_restore_entry",
    summary = "Restore entry from the recycle bin",
    params(("id" = String, Path, /* Entry UUID */)),
    responses((status = 200, description = "Restored", body = crate::wiki_openapi::RestoreResponse, content_type = "application/json"), (status = 400, description = "Invalid input (malformed UUID, empty title or invalid image)", body = ApiError, content_type = "application/json"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Entry, version or attachment not found", body = ApiError, content_type = "application/json"), (status = 409, description = "Duplicate title, stale expected_mtime, or attachment still referenced", body = ApiError, content_type = "application/json"), (status = 503, description = "Wiki worker unavailable", body = ApiError, content_type = "application/json")),
)]
async fn restore_entry(State(handle): State<Arc<WikiHandle>>, Path(id): Path<String>) -> ApiResult {
    let id = parse_uuid(&id, "entry")?;
    handle.restore_entry(id).await.map_err(api_err)?;
    Ok(Json(json!({ "restored": true, "id": id })))
}

#[utoipa::path(method(delete), path = "/api/v1/wiki/entries/{id}/purge", tag = "wiki-entries",
    operation_id = "wiki_purge_entry",
    summary = "Permanently delete a recycled entry",
    params(("id" = String, Path, /* Entry UUID */)),
    responses((status = 200, description = "Purged", body = crate::wiki_openapi::PurgeResponse, content_type = "application/json"), (status = 400, description = "Invalid input (malformed UUID, empty title or invalid image)", body = ApiError, content_type = "application/json"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Entry, version or attachment not found", body = ApiError, content_type = "application/json"), (status = 409, description = "Duplicate title, stale expected_mtime, or attachment still referenced", body = ApiError, content_type = "application/json"), (status = 503, description = "Wiki worker unavailable", body = ApiError, content_type = "application/json")),
)]
async fn purge_entry(State(handle): State<Arc<WikiHandle>>, Path(id): Path<String>) -> ApiResult {
    let id = parse_uuid(&id, "entry")?;
    handle.purge_entry(id).await.map_err(api_err)?;
    Ok(Json(json!({ "purged": true, "id": id })))
}

#[utoipa::path(method(get), path = "/api/v1/wiki/recycle", tag = "wiki-entries",
    operation_id = "wiki_recycle",
    summary = "List recycled entries",
    responses((status = 200, description = "Recycle bin", body = crate::wiki_openapi::RecycleResponse, content_type = "application/json"), (status = 400, description = "Invalid input (malformed UUID, empty title or invalid image)", body = ApiError, content_type = "application/json"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Entry, version or attachment not found", body = ApiError, content_type = "application/json"), (status = 503, description = "Wiki worker unavailable", body = ApiError, content_type = "application/json")),
)]
async fn recycle(State(handle): State<Arc<WikiHandle>>) -> ApiResult {
    let items = handle.list_deleted().await.map_err(api_err)?;
    let count = items.len();
    Ok(Json(json!({ "count": count, "items": items })))
}

// ─────────────────────── versions ───────────────────────

#[utoipa::path(method(get), path = "/api/v1/wiki/entries/{id}/versions", tag = "wiki-versions",
    operation_id = "wiki_list_versions",
    summary = "List version snapshots",
    params(("id" = String, Path, /* Entry UUID */)),
    responses((status = 200, description = "Versions", body = crate::wiki_openapi::VersionListResponse, content_type = "application/json"), (status = 400, description = "Invalid input (malformed UUID, empty title or invalid image)", body = ApiError, content_type = "application/json"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Entry, version or attachment not found", body = ApiError, content_type = "application/json"), (status = 503, description = "Wiki worker unavailable", body = ApiError, content_type = "application/json")),
)]
async fn list_versions(State(handle): State<Arc<WikiHandle>>, Path(id): Path<String>) -> ApiResult {
    let id = parse_uuid(&id, "entry")?;
    let versions = handle.list_versions(id).await.map_err(api_err)?;
    let count = versions.len();
    Ok(Json(json!({ "count": count, "versions": versions })))
}

#[utoipa::path(method(get), path = "/api/v1/wiki/entries/{id}/versions/{version}", tag = "wiki-versions",
    operation_id = "wiki_get_version",
    summary = "Get a version snapshot",
    params(("id" = String, Path, /* Entry UUID */), ("version" = i64, Path, /* Version number */)),
    responses((status = 200, description = "Snapshot", body = crate::wiki_openapi::VersionResponse, content_type = "application/json"), (status = 400, description = "Invalid input (malformed UUID, empty title or invalid image)", body = ApiError, content_type = "application/json"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Entry, version or attachment not found", body = ApiError, content_type = "application/json"), (status = 503, description = "Wiki worker unavailable", body = ApiError, content_type = "application/json")),
)]
async fn get_version(
    State(handle): State<Arc<WikiHandle>>,
    Path((id, version)): Path<(String, i64)>,
) -> ApiResult {
    let id = parse_uuid(&id, "entry")?;
    let entry = handle.get_version(id, version).await.map_err(api_err)?;
    Ok(Json(json!({ "version": version, "entry": entry })))
}

#[utoipa::path(method(post), path = "/api/v1/wiki/entries/{id}/versions/{version}/restore", tag = "wiki-versions",
    operation_id = "wiki_restore_version",
    summary = "Roll back to a version (appends a new version; history is kept)",
    params(("id" = String, Path, /* Entry UUID */), ("version" = i64, Path, /* Version number */)),
    responses((status = 200, description = "Rolled back", body = crate::wiki_openapi::RollbackResponse, content_type = "application/json"), (status = 400, description = "Invalid input (malformed UUID, empty title or invalid image)", body = ApiError, content_type = "application/json"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Entry, version or attachment not found", body = ApiError, content_type = "application/json"), (status = 409, description = "Duplicate title, stale expected_mtime, or attachment still referenced", body = ApiError, content_type = "application/json"), (status = 503, description = "Wiki worker unavailable", body = ApiError, content_type = "application/json")),
)]
async fn restore_version(
    State(handle): State<Arc<WikiHandle>>,
    Path((id, version)): Path<(String, i64)>,
) -> ApiResult {
    let id = parse_uuid(&id, "entry")?;
    handle.restore_version(id, version).await.map_err(api_err)?;
    Ok(Json(json!({ "rolled_back_to": version, "id": id })))
}

// ─────────────────────── search / graph ───────────────────────

#[utoipa::path(method(get), path = "/api/v1/wiki/search", tag = "wiki-search",
    operation_id = "wiki_search_get",
    summary = "Search entries (BM25)",
    params(SearchQuery),
    responses((status = 200, description = "Search hits", body = crate::wiki_openapi::SearchResponse, content_type = "application/json"), (status = 400, description = "Invalid input (malformed UUID, empty title or invalid image)", body = ApiError, content_type = "application/json"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 503, description = "Wiki worker unavailable", body = ApiError, content_type = "application/json")),
)]
async fn search_get(
    State(handle): State<Arc<WikiHandle>>,
    Query(query): Query<SearchQuery>,
) -> ApiResult {
    let q = query.q.unwrap_or_default();
    let hits = match parse_tags(&query.tags) {
        tags if tags.is_empty() => handle.search(&q, query.limit.unwrap_or(10)).await,
        tags => {
            handle
                .search_filtered(
                    &q,
                    query.limit.unwrap_or(10),
                    &SearchFilter {
                        tags,
                        ..Default::default()
                    },
                )
                .await
        }
    };
    Ok(Json(json!({ "results": hits.map_err(api_err)? })))
}

#[utoipa::path(method(post), path = "/api/v1/wiki/search", tag = "wiki-search",
    operation_id = "wiki_search_post",
    summary = "Search entries with tag and mtime filters",
    request_body(content = crate::wiki::SearchBody, content_type = "application/json"),
    responses((status = 200, description = "Search hits", body = crate::wiki_openapi::SearchResponse, content_type = "application/json"), (status = 400, description = "Invalid input (malformed UUID, empty title or invalid image)", body = ApiError, content_type = "application/json"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 503, description = "Wiki worker unavailable", body = ApiError, content_type = "application/json")),
)]
async fn search_post(
    State(handle): State<Arc<WikiHandle>>,
    Json(body): Json<SearchBody>,
) -> ApiResult {
    let hits = handle
        .search_filtered(
            &body.query,
            body.limit.clamp(1, 50),
            &SearchFilter {
                tags: body.tags,
                mtime_since: body.since,
                mtime_until: body.until,
            },
        )
        .await
        .map_err(api_err)?;
    Ok(Json(json!({ "results": hits })))
}

/// Pages through live entries and their outgoing edges in one batch per page.
#[utoipa::path(method(get), path = "/api/v1/wiki/graph", tag = "wiki-links",
    operation_id = "wiki_graph",
    summary = "Page through entries and their outgoing edges",
    params(("limit" = Option<usize>, Query, /* Page size, 1-200 (default 200) */), ("offset" = Option<usize>, Query, /* Page offset (default 0) */)),
    responses((status = 200, description = "Graph page", body = crate::wiki_openapi::GraphResponse, content_type = "application/json"), (status = 400, description = "Invalid input (malformed UUID, empty title or invalid image)", body = ApiError, content_type = "application/json"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 503, description = "Wiki worker unavailable", body = ApiError, content_type = "application/json")),
)]
async fn graph(State(handle): State<Arc<WikiHandle>>, Query(query): Query<ListQuery>) -> ApiResult {
    let limit = query.limit.unwrap_or(200).clamp(1, 200);
    let offset = query.offset.unwrap_or(0);
    let nodes = handle
        .list_entries(&ListFilter {
            limit,
            offset,
            ..Default::default()
        })
        .await
        .map_err(api_err)?;
    let ids: Vec<String> = nodes.iter().map(|entry| entry.id.clone()).collect();
    let outgoing = handle.get_out_links_batch(&ids).await.map_err(api_err)?;
    let edges: Vec<Value> = ids
        .iter()
        .zip(outgoing)
        .flat_map(|(source, targets)| {
            targets
                .into_iter()
                .map(move |target| json!({ "source": source, "target": target }))
        })
        .collect();
    let next_offset = if nodes.len() == limit {
        Some(offset + nodes.len())
    } else {
        None
    };
    Ok(Json(
        json!({ "nodes": nodes, "edges": edges, "next_offset": next_offset }),
    ))
}

#[utoipa::path(method(get), path = "/api/v1/wiki/entries/{id}/links", tag = "wiki-links",
    operation_id = "wiki_links",
    summary = "Outgoing and incoming wiki links",
    params(("id" = String, Path, /* Entry UUID */)),
    responses((status = 200, description = "Links", body = crate::wiki_openapi::LinksResponse, content_type = "application/json"), (status = 400, description = "Invalid input (malformed UUID, empty title or invalid image)", body = ApiError, content_type = "application/json"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Entry, version or attachment not found", body = ApiError, content_type = "application/json"), (status = 503, description = "Wiki worker unavailable", body = ApiError, content_type = "application/json")),
)]
async fn links(State(handle): State<Arc<WikiHandle>>, Path(id): Path<String>) -> ApiResult {
    let id = parse_uuid(&id, "entry")?;
    let entry = handle.get_entry(id).await.map_err(api_err)?;
    let out = handle
        .get_out_links_batch(std::slice::from_ref(&entry.id))
        .await
        .map_err(api_err)?
        .into_iter()
        .next()
        .unwrap_or_default();
    let inn = handle
        .get_in_links_batch(std::slice::from_ref(&entry.id))
        .await
        .map_err(api_err)?
        .into_iter()
        .next()
        .unwrap_or_default();
    // UI 按名称显示链接,不显示裸 id。
    Ok(Json(json!({
        "entry": { "id": entry.id, "title": entry.title },
        "out_links": link_refs(&handle, out).await,
        "in_links": link_refs(&handle, inn).await,
    })))
}

/// 批量把链接 id 列表解析成 {id, title}(与 wiki_links 工具同一语义)。
async fn link_refs(handle: &WikiHandle, ids: Vec<String>) -> Vec<serde_json::Value> {
    handle
        .id_title_pairs(ids)
        .await
        .into_iter()
        .map(|(id, title)| json!({ "id": id, "title": title }))
        .collect()
}

#[utoipa::path(method(get), path = "/api/v1/wiki/entries/{id}/mentions", tag = "wiki-links",
    operation_id = "wiki_mentions",
    summary = "Entries naming this one without a link",
    params(("id" = String, Path, /* Entry UUID */)),
    responses((status = 200, description = "Mentions", body = crate::wiki_openapi::MentionsResponse, content_type = "application/json"), (status = 400, description = "Invalid input (malformed UUID, empty title or invalid image)", body = ApiError, content_type = "application/json"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Entry, version or attachment not found", body = ApiError, content_type = "application/json"), (status = 503, description = "Wiki worker unavailable", body = ApiError, content_type = "application/json")),
)]
async fn mentions(State(handle): State<Arc<WikiHandle>>, Path(id): Path<String>) -> ApiResult {
    let id = parse_uuid(&id, "entry")?;
    let entry = handle.get_entry(id).await.map_err(api_err)?;
    let ids = handle.get_mentions(&entry.id).await.map_err(api_err)?;
    let count = ids.len();
    let mentions = link_refs(&handle, ids).await;
    Ok(Json(
        json!({ "count": count, "unlinked_mentions": mentions }),
    ))
}

// ─────────────────────── attachments ───────────────────────

#[utoipa::path(method(get), path = "/api/v1/wiki/entries/{id}/attachments", tag = "wiki-attachments",
    operation_id = "wiki_list_attachments",
    summary = "List image attachments",
    params(("id" = String, Path, /* Entry UUID */)),
    responses((status = 200, description = "Attachments", body = crate::wiki_openapi::AttachmentListResponse, content_type = "application/json"), (status = 400, description = "Invalid input (malformed UUID, empty title or invalid image)", body = ApiError, content_type = "application/json"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Entry, version or attachment not found", body = ApiError, content_type = "application/json"), (status = 503, description = "Wiki worker unavailable", body = ApiError, content_type = "application/json")),
)]
async fn list_attachments(
    State(handle): State<Arc<WikiHandle>>,
    Path(id): Path<String>,
) -> ApiResult {
    let id = parse_uuid(&id, "entry")?;
    let items = handle.list_attachments(id).await.map_err(api_err)?;
    let count = items.len();
    Ok(Json(json!({
        "count": count,
        "attachments": items.iter().map(meta_json).collect::<Vec<_>>(),
    })))
}

#[utoipa::path(method(post), path = "/api/v1/wiki/entries/{id}/attachments", tag = "wiki-attachments",
    operation_id = "wiki_upload_attachment",
    summary = "Upload an image attachment (maximum 50 MiB)",
    params(("id" = String, Path, /* Entry UUID */)),
    request_body(content = crate::wiki_openapi::AttachmentUpload, content_type = "multipart/form-data"),
    responses((status = 201, description = "Attachment metadata", body = crate::wiki_openapi::AttachmentResponse, content_type = "application/json"), (status = 400, description = "Invalid input (malformed UUID, empty title or invalid image)", body = ApiError, content_type = "application/json"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Entry, version or attachment not found", body = ApiError, content_type = "application/json"), (status = 413, description = "Attachment exceeds 50 MiB", body = ApiError, content_type = "application/json"), (status = 503, description = "Wiki worker unavailable", body = ApiError, content_type = "application/json")),
)]
async fn upload_attachment(
    State(handle): State<Arc<WikiHandle>>,
    Path(id): Path<String>,
    mut multipart: Multipart,
) -> ApiResult {
    let entry_id = parse_uuid(&id, "entry")?;
    let mut filename: Option<String> = None;
    let mut data: Option<Vec<u8>> = None;
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| error(StatusCode::BAD_REQUEST, e.to_string()))?
    {
        if field.name() == Some("file") {
            filename = field
                .file_name()
                .map(str::to_owned)
                .or_else(|| field.content_type().map(str::to_owned));
            let bytes = field
                .bytes()
                .await
                .map_err(|e| error(StatusCode::BAD_REQUEST, e.to_string()))?;
            if bytes.len() > MAX_UPLOAD_BYTES {
                return Err(error(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "attachment exceeds 50 MiB",
                ));
            }
            data = Some(bytes.to_vec());
        }
    }
    let filename =
        filename.ok_or_else(|| error(StatusCode::BAD_REQUEST, "missing 'file' field"))?;
    let data = data.ok_or_else(|| error(StatusCode::BAD_REQUEST, "missing 'file' field"))?;
    let meta = handle
        .attach_image(entry_id, filename, data)
        .await
        .map_err(api_err)?;
    Ok(Json(meta_json(&meta)))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct SaveDemoBody {
    filename: String,
    source: String,
    previous_attachment_id: Option<String>,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct SaveExcalidrawBody {
    filename: String,
    source: String,
    previous_attachment_id: Option<String>,
}

fn excalidraw_markdown(meta: &wiki::storage::types::AttachmentMeta, source: &str) -> String {
    wiki::attachments::excalidraw_markdown_ref(
        &meta.entry_id,
        &meta.id,
        &meta.filename,
        &wiki::attachments::extract_excalidraw_text(source),
    )
}

#[utoipa::path(post, path = "/api/v1/wiki/entries/{id}/excalidraw", tag = "wiki-attachments",
    operation_id = "wiki_save_excalidraw",
    summary = "Create a Wiki Excalidraw drawing attachment or save a new immutable revision",
    params(("id" = String, Path, description = "Entry UUID")),
    request_body = SaveExcalidrawBody,
    responses((status = 201, body = crate::wiki_openapi::ExcalidrawAttachmentResponse),
        (status = 400, body = ApiError), (status = 404, body = ApiError)),
)]
async fn save_excalidraw(
    State(handle): State<Arc<WikiHandle>>,
    Path(id): Path<String>,
    Json(body): Json<SaveExcalidrawBody>,
) -> Result<(StatusCode, Json<Value>), ApiErr> {
    let entry_id = parse_uuid(&id, "entry")?;
    let previous = body
        .previous_attachment_id
        .as_deref()
        .map(|id| parse_uuid(id, "attachment"))
        .transpose()?;
    let markdown_source = body.source.clone();
    let meta = handle
        .attach_excalidraw(entry_id, body.filename, body.source, previous)
        .await
        .map_err(api_err)?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "attachment": meta_json(&meta),
            "markdown": excalidraw_markdown(&meta, &markdown_source)
        })),
    ))
}

#[utoipa::path(get, path = "/api/v1/wiki/entries/{id}/attachments/{attachment_id}/excalidraw",
    tag = "wiki-attachments", operation_id = "wiki_read_excalidraw",
    summary = "Read the stored JSON scene of a Wiki Excalidraw drawing",
    params(("id" = String, Path, description = "Entry UUID"), ("attachment_id" = String, Path, description = "Attachment UUID")),
    responses((status = 200, body = crate::wiki_openapi::ExcalidrawSourceResponse),
        (status = 400, body = ApiError), (status = 404, body = ApiError)),
)]
async fn read_excalidraw(
    State(handle): State<Arc<WikiHandle>>,
    Path((entry_id, attachment_id)): Path<(String, String)>,
) -> ApiResult {
    let (meta, source) = handle
        .get_excalidraw(
            parse_uuid(&entry_id, "entry")?,
            parse_uuid(&attachment_id, "attachment")?,
        )
        .await
        .map_err(api_err)?;
    Ok(Json(json!({
        "attachment": meta_json(&meta),
        "source": source,
        "markdown": excalidraw_markdown(&meta, &source)
    })))
}

#[utoipa::path(post, path = "/api/v1/wiki/entries/{id}/demos", tag = "wiki-attachments",
    operation_id = "wiki_save_demo",
    summary = "Create a Wiki TSX demo attachment or save a new immutable revision",
    params(("id" = String, Path, description = "Entry UUID")),
    request_body = SaveDemoBody,
    responses((status = 201, body = crate::wiki_openapi::DemoAttachmentResponse),
        (status = 400, body = ApiError), (status = 404, body = ApiError)),
)]
async fn save_demo(
    State(handle): State<Arc<WikiHandle>>,
    Path(id): Path<String>,
    Json(body): Json<SaveDemoBody>,
) -> Result<(StatusCode, Json<Value>), ApiErr> {
    let entry_id = parse_uuid(&id, "entry")?;
    let previous = body
        .previous_attachment_id
        .as_deref()
        .map(|id| parse_uuid(id, "attachment"))
        .transpose()?;
    let meta = handle
        .attach_demo(entry_id, body.filename, body.source, previous)
        .await
        .map_err(api_err)?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "attachment": meta_json(&meta),
            "markdown": wiki::attachments::demo_markdown_ref(&meta.entry_id, &meta.id, &meta.filename)
        })),
    ))
}

#[utoipa::path(get, path = "/api/v1/wiki/entries/{id}/attachments/{attachment_id}/demo",
    tag = "wiki-attachments", operation_id = "wiki_read_demo",
    summary = "Read the stored source of a Wiki TSX demo",
    params(("id" = String, Path, description = "Entry UUID"), ("attachment_id" = String, Path, description = "Attachment UUID")),
    responses((status = 200, body = crate::wiki_openapi::DemoSourceResponse),
        (status = 400, body = ApiError), (status = 404, body = ApiError)),
)]
async fn read_demo(
    State(handle): State<Arc<WikiHandle>>,
    Path((entry_id, attachment_id)): Path<(String, String)>,
) -> ApiResult {
    let (meta, source) = handle
        .get_demo(
            parse_uuid(&entry_id, "entry")?,
            parse_uuid(&attachment_id, "attachment")?,
        )
        .await
        .map_err(api_err)?;
    Ok(Json(json!({
        "attachment": meta_json(&meta),
        "source": source,
        "markdown": wiki::attachments::demo_markdown_ref(&meta.entry_id, &meta.id, &meta.filename)
    })))
}

#[utoipa::path(method(get), path = "/api/v1/wiki/entries/{id}/attachments/{attachment_id}/raw", tag = "wiki-attachments",
    operation_id = "wiki_download_attachment",
    summary = "Get attachment bytes; demo sources and drawing scenes download as inert files",
    params(("id" = String, Path, /* Entry UUID */), ("attachment_id" = String, Path, /* Attachment UUID */), ("If-None-Match" = Option<String>, Header, /* ETag from a previous download */)),
    responses((status = 200, description = "Attachment bytes", body = String, content_type = "application/octet-stream"), (status = 304, description = "Not modified"), (status = 400, description = "Invalid input", body = ApiError, content_type = "application/json"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Entry or attachment not found", body = ApiError, content_type = "application/json"), (status = 503, description = "Wiki worker unavailable", body = ApiError, content_type = "application/json")),
)]
async fn download_attachment(
    State(handle): State<Arc<WikiHandle>>,
    Path((id, attachment_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, Response> {
    let entry_id = match parse_uuid(&id, "entry") {
        Ok(id) => id,
        Err(response) => return Err(response.into_response()),
    };
    let attachment_id = match parse_uuid(&attachment_id, "attachment") {
        Ok(id) => id,
        Err(response) => return Err(response.into_response()),
    };
    let (meta, data) = handle
        .get_attachment(entry_id, attachment_id)
        .await
        .map_err(|e| api_err(e).into_response())?;
    let etag = format!("\"{}\"", meta.sha256);
    let mut response_headers = HeaderMap::new();
    response_headers.insert(
        header::ETAG,
        etag.parse()
            .map_err(|_| internal("invalid hash").into_response())?,
    );
    response_headers.insert(header::CACHE_CONTROL, "private, no-cache".parse().unwrap());
    response_headers.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    // Also applies when an SVG is opened as its own document.
    response_headers.insert(
        header::CONTENT_SECURITY_POLICY,
        "sandbox; default-src 'none'; style-src 'unsafe-inline'"
            .parse()
            .unwrap(),
    );
    if headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|value| {
            value
                .split(',')
                .any(|tag| tag.trim().trim_start_matches("W/") == etag || tag.trim() == "*")
        })
    {
        return Ok((StatusCode::NOT_MODIFIED, response_headers).into_response());
    }
    let demo = meta.mime == wiki::attachments::DEMO_MIME;
    // A scene is JSON: handed over as a file, never run as a document.
    let drawing = meta.mime == wiki::attachments::EXCALIDRAW_MIME;
    let inert = demo || drawing;
    response_headers.insert(
        header::CONTENT_TYPE,
        (if demo {
            "text/plain; charset=utf-8"
        } else if drawing {
            "application/json; charset=utf-8"
        } else {
            &meta.mime
        })
        .parse()
        .map_err(|_| internal("invalid stored mime type").into_response())?,
    );
    let filename: String = meta
        .filename
        .chars()
        .filter(|c| c.is_ascii() && !c.is_control() && !matches!(c, '\"' | '\\'))
        .collect();
    response_headers.insert(
        header::CONTENT_DISPOSITION,
        format!(
            "{}; filename=\"{filename}\"",
            if inert { "attachment" } else { "inline" }
        )
        .parse()
        .map_err(|_| internal("invalid filename").into_response())?,
    );
    Ok((response_headers, data).into_response())
}

#[utoipa::path(method(delete), path = "/api/v1/wiki/entries/{id}/attachments/{attachment_id}", tag = "wiki-attachments",
    operation_id = "wiki_detach_attachment",
    summary = "Detach an image or demo attachment",
    params(("id" = String, Path, /* Entry UUID */), ("attachment_id" = String, Path, /* Attachment UUID */)),
    responses((status = 200, description = "Detached", body = crate::wiki_openapi::DetachResponse, content_type = "application/json"), (status = 400, description = "Invalid input (malformed UUID, empty title or invalid image)", body = ApiError, content_type = "application/json"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Entry, version or attachment not found", body = ApiError, content_type = "application/json"), (status = 409, description = "Duplicate title, stale expected_mtime, or attachment still referenced", body = ApiError, content_type = "application/json"), (status = 503, description = "Wiki worker unavailable", body = ApiError, content_type = "application/json")),
)]
async fn detach_attachment(
    State(handle): State<Arc<WikiHandle>>,
    Path((id, attachment_id)): Path<(String, String)>,
) -> ApiResult {
    let entry_id = parse_uuid(&id, "entry")?;
    let attachment_id = parse_uuid(&attachment_id, "attachment")?;
    handle
        .detach_attachment(entry_id, attachment_id)
        .await
        .map_err(api_err)?;
    Ok(Json(
        json!({ "detached": true, "attachment_id": attachment_id }),
    ))
}

#[derive(Deserialize, utoipa::IntoParams)]
struct TaskQuery {
    /// Only completed tasks.
    completed_only: Option<bool>,
    /// Only tasks filed to this plan cell.
    cell_id: Option<uuid::Uuid>,
    /// Only tasks of this entry.
    entry_id: Option<uuid::Uuid>,
    /// Page offset.
    offset: Option<i64>,
}

#[utoipa::path(method(get), path = "/api/v1/wiki/tasks", tag = "wiki-tasks",
    operation_id = "wiki_list_tasks",
    summary = "List tasks",
    params(TaskQuery),
    responses((status = 200, description = "Task list", body = crate::wiki_openapi::TaskListResponse, content_type = "application/json"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 503, description = "Wiki task board unavailable", body = ApiError, content_type = "application/json")),
)]
async fn list_tasks(
    State(handle): State<Arc<WikiHandle>>,
    Query(query): Query<TaskQuery>,
) -> ApiResult {
    let board = handle.task_board().ok_or_else(|| {
        error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Wiki task board unavailable",
        )
    })?;
    let mut tasks = board
        .list(
            query.entry_id,
            query.offset.unwrap_or_default().max(0),
            query.completed_only.unwrap_or(false),
        )
        .await
        .map_err(internal)?;
    if let Some(cell_id) = query.cell_id {
        let cell_id = cell_id.to_string();
        tasks.retain(|task| task.cell_id.as_deref() == Some(cell_id.as_str()));
    }
    Ok(Json(json!({ "tasks": tasks })))
}

#[utoipa::path(method(post), path = "/api/v1/wiki/tasks", tag = "wiki-tasks",
    operation_id = "wiki_create_task",
    summary = "Create task",
    request_body(content = wiki::task_board::NewTask, content_type = "application/json"),
    responses((status = 200, description = "Created task", body = crate::wiki_openapi::TaskCreatedResponse, content_type = "application/json"), (status = 400, description = "Invalid input", body = ApiError, content_type = "application/json"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 409, description = "The entry changed or is no longer available; reload it and select the passage again", body = ApiError, content_type = "application/json"), (status = 503, description = "Wiki task board unavailable", body = ApiError, content_type = "application/json")),
)]
async fn create_task(
    State(handle): State<Arc<WikiHandle>>,
    Json(mut task): Json<wiki::task_board::NewTask>,
) -> ApiResult {
    task.instruction = task.instruction.trim().to_string();
    if task.quote.trim().is_empty()
        || task.quote.len() > 16_000
        || task.instruction.is_empty()
        || task.instruction.len() > 16_000
    {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "Quote and instruction must contain 1–16,000 bytes",
        ));
    }
    let board = handle.task_board().ok_or_else(|| {
        error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Wiki task board unavailable",
        )
    })?;
    let id = board.create(task).await.map_err(internal)?.ok_or_else(|| {
        error(
            StatusCode::CONFLICT,
            "The entry changed or is no longer available. Reload it and select the passage again.",
        )
    })?;
    Ok(Json(json!({ "id": id })))
}

/// One cell of an entry, with its structured body and 2D canvas layout.
fn cell_json(cell: &wiki::cells::Cell) -> Result<Value, ApiErr> {
    let body = wiki::cells::CellBody::parse(&cell.kind, &cell.content)
        .map_err(|cause| internal(format!("cell {}: {cause}", cell.id)))?;
    Ok(json!({
        "id": cell.id,
        "position": cell.position,
        "kind": body.kind(),
        "body": body.as_json(),
        "stored": cell.stored,
        "layout": cell.layout,
    }))
}

fn cells_json(
    entry: &wiki::storage::types::KnowledgeEntryData,
    cells: &[wiki::cells::Cell],
    edges: &[wiki::cells::CanvasEdge],
) -> ApiResult {
    let mut out = Vec::with_capacity(cells.len());
    for cell in cells {
        out.push(cell_json(cell)?);
    }
    Ok(Json(json!({
        "id": entry.id,
        "mtime": entry.mtime,
        "cells": out,
        "edges": edges,
    })))
}

/// A cell as the client sends it: an existing cell keeps its `id`, a new one
/// has none and is assigned one.
#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct CellBodyIn {
    id: Option<String>,
    kind: String,
    body: serde_json::Value,
    /// A stored cell belongs to the entry without being shown in its flow.
    #[serde(default)]
    stored: bool,
    #[serde(default)]
    layout: wiki::cells::CellLayout,
}

/// The cells and canvas edges of an entry. An entry that has none yet reports
/// its whole body as a single Markdown cell, so every entry reads the same way.
#[utoipa::path(method(get), path = "/api/v1/wiki/entries/{id}/cells", tag = "wiki-cells",
    operation_id = "wiki_get_cells",
    summary = "The cells and canvas edges of an entry",
    params(("id" = String, Path, description = "Entry id")),
    responses((status = 200, description = "Cells and canvas edges", body = crate::wiki_openapi::CellsResponse, content_type = "application/json"), (status = 400, description = "Invalid input", body = ApiError, content_type = "application/json"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Entry not found", body = ApiError, content_type = "application/json")),
)]
async fn get_cells(State(handle): State<Arc<WikiHandle>>, Path(id): Path<String>) -> ApiResult {
    let id = parse_uuid(&id, "entry")?;
    let entry = handle.get_entry(id).await.map_err(api_err)?;
    let mut cells = handle.list_cells(id).await.map_err(api_err)?;
    let edges = handle.list_edges(id).await.map_err(api_err)?;
    if cells.is_empty() && !entry.content.trim().is_empty() {
        cells.push(wiki::cells::Cell {
            id: String::new(),
            position: 0,
            kind: "md".into(),
            content: entry.content.clone(),
            stored: false,
            layout: Default::default(),
        });
    }
    cells_json(&entry, &cells, &edges)
}

/// Replace every cell (and optionally every edge) of an entry. The entry body
/// becomes the cells joined in order, so search, links and version history keep
/// working on it.
#[utoipa::path(method(put), path = "/api/v1/wiki/entries/{id}/cells", tag = "wiki-cells",
    operation_id = "wiki_put_cells",
    summary = "Replace every cell (and optionally every edge) of an entry",
    params(("id" = String, Path, description = "Entry id")),
    request_body(content = crate::wiki::PutCellsBody, content_type = "application/json"),
    responses((status = 200, description = "Saved cells and canvas edges", body = crate::wiki_openapi::CellsResponse, content_type = "application/json"), (status = 400, description = "Invalid input", body = ApiError, content_type = "application/json"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Entry or cell kind not found", body = ApiError, content_type = "application/json"), (status = 409, description = "Stale mtime; someone else saved first", body = ApiError, content_type = "application/json")),
)]
async fn put_cells(
    State(handle): State<Arc<WikiHandle>>,
    Path(id): Path<String>,
    Json(body): Json<PutCellsBody>,
) -> ApiResult {
    let id = parse_uuid(&id, "entry")?;
    if body.cells.len() > 2_000 {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "An entry can hold at most 2,000 cells",
        ));
    }
    if let Some(edges) = &body.edges
        && edges.len() > 4_000
    {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "An entry can hold at most 4,000 edges",
        ));
    }
    let mut cells = Vec::with_capacity(body.cells.len());
    for cell in body.cells {
        let Some(content) = wiki::cells::encode_json(&cell.kind, &cell.body) else {
            return Err(error(
                StatusCode::NOT_FOUND,
                format!("Unknown cell kind {:?}", cell.kind),
            ));
        };
        cells.push(wiki::cells::CellInput {
            id: cell.id.filter(|id| !id.is_empty()),
            kind: cell.kind,
            content: content.map_err(|cause| {
                error(
                    StatusCode::BAD_REQUEST,
                    format!("Invalid body for this cell kind: {cause}"),
                )
            })?,
            stored: cell.stored,
            layout: cell.layout,
        });
    }
    let entry = handle
        .set_cells_and_edges(id, cells, body.edges, body.mtime)
        .await
        .map_err(api_err)?;
    let cells = handle.list_cells(id).await.map_err(api_err)?;
    let edges = handle.list_edges(id).await.map_err(api_err)?;
    cells_json(&entry, &cells, &edges)
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct PutCellsBody {
    /// The `mtime` the caller read; a mismatch means someone else saved first.
    mtime: i64,
    cells: Vec<CellBodyIn>,
    #[serde(default)]
    edges: Option<Vec<wiki::cells::CanvasEdgeInput>>,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct PatchCanvasBody {
    expected_mtime: Option<i64>,
    #[serde(default)]
    cell_layouts: Vec<wiki::cells::CellLayoutPatch>,
    #[serde(default)]
    edges_upsert: Vec<wiki::cells::CanvasEdgeInput>,
    #[serde(default)]
    edge_ids_delete: Vec<String>,
}

/// Lightweight incremental update for 2D cell coordinates/sizes/colors and
/// edges/annotations. Advances `mtime` without rebuilding BM25 or appending
/// content version snapshots.
#[utoipa::path(method(patch), path = "/api/v1/wiki/entries/{id}/canvas", tag = "wiki-cells",
    operation_id = "wiki_patch_canvas",
    summary = "Incrementally update 2D canvas layouts and edges",
    params(("id" = String, Path, description = "Entry id")),
    request_body(content = crate::wiki::PatchCanvasBody, content_type = "application/json"),
    responses((status = 200, description = "Updated canvas state", body = crate::wiki_openapi::PatchCanvasResponse, content_type = "application/json"), (status = 400, description = "Invalid input", body = ApiError, content_type = "application/json"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Entry not found", body = ApiError, content_type = "application/json"), (status = 409, description = "Stale mtime; someone else saved first", body = ApiError, content_type = "application/json")),
)]
async fn patch_canvas(
    State(handle): State<Arc<WikiHandle>>,
    Path(id): Path<String>,
    Json(body): Json<PatchCanvasBody>,
) -> ApiResult {
    let id = parse_uuid(&id, "entry")?;
    let patch = wiki::cells::CanvasPatch {
        cell_layouts: body.cell_layouts,
        edges_upsert: body.edges_upsert,
        edge_ids_delete: body.edge_ids_delete,
    };
    let (mtime, edges) = handle
        .patch_canvas(id, body.expected_mtime, patch)
        .await
        .map_err(api_err)?;
    Ok(Json(json!({
        "id": id.to_string(),
        "mtime": mtime,
        "edges": edges,
    })))
}

#[derive(Deserialize, utoipa::IntoParams)]
struct ArtifactQuery {
    /// Only artifacts of this entry.
    entry_id: Option<uuid::Uuid>,
    /// Only artifacts filed to this cell.
    cell_id: Option<uuid::Uuid>,
}

#[utoipa::path(method(get), path = "/api/v1/wiki/artifacts", tag = "wiki-tasks",
    operation_id = "wiki_list_artifacts",
    summary = "List artifacts",
    params(ArtifactQuery),
    responses((status = 200, description = "Artifact list", body = crate::wiki_openapi::ArtifactListResponse, content_type = "application/json"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 503, description = "Wiki task board unavailable", body = ApiError, content_type = "application/json")),
)]
async fn list_artifacts(
    State(handle): State<Arc<WikiHandle>>,
    Query(query): Query<ArtifactQuery>,
) -> ApiResult {
    let board = task_board(&handle)?;
    let artifacts = board
        .list_artifacts(query.entry_id, query.cell_id)
        .await
        .map_err(internal)?;
    Ok(Json(json!({ "artifacts": artifacts })))
}

#[utoipa::path(method(post), path = "/api/v1/wiki/artifacts", tag = "wiki-tasks",
    operation_id = "wiki_create_artifact",
    summary = "Create artifact",
    request_body(content = wiki::task_board::NewArtifact, content_type = "application/json"),
    responses((status = 200, description = "Created artifact", body = crate::wiki_openapi::ArtifactCreatedResponse, content_type = "application/json"), (status = 400, description = "Invalid input", body = ApiError, content_type = "application/json"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 503, description = "Wiki task board unavailable", body = ApiError, content_type = "application/json")),
)]
async fn create_artifact(
    State(handle): State<Arc<WikiHandle>>,
    Json(mut artifact): Json<wiki::task_board::NewArtifact>,
) -> ApiResult {
    artifact.label = artifact.label.trim().to_string();
    artifact.kind = artifact.kind.trim().to_string();
    if artifact.label.is_empty() || artifact.kind.is_empty() {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "label and kind must not be empty",
        ));
    }
    let board = task_board(&handle)?;
    let artifact_id = board
        .add_artifact("user", artifact)
        .await
        .map_err(internal)?;
    Ok(Json(json!({ "id": artifact_id })))
}

fn task_board(handle: &Arc<WikiHandle>) -> Result<wiki::task_board::TaskBoard, ApiErr> {
    handle.task_board().cloned().ok_or_else(|| {
        let unavailable: ApiErr = error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Wiki task board unavailable",
        );
        unavailable
    })
}
