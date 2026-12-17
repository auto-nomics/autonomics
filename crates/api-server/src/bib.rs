use bib_base::LiteratureFiles;
use local_fs::LocalFsError;
use std::collections::HashMap;
use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Multipart, Path, Query, State},
    http::header,
    http::{HeaderMap, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
};
use bib_base::collections::{CollectionAssignment, CollectionChange, CollectionQuery};
use bib_base::extraction::read_full;
use bib_base::{
    AttachmentTypeSummary, BibShared, NewAttachment, attachment_figure_object_path,
    extracted_attachment_object_path, extracted_object_path, fetch_fulltext_stored,
    figure_object_path, literature_address, sanitize_figure_name, scan_image_refs,
    spawn_attachment_extraction, stored_attachment, stored_fulltext,
};
use bib_types::{
    AddedBy, AnnotationKind, AnnotationRect, Article, ArticleRole, ArticleSource, Author,
    Collection, CollectionStatus, ExportFormat, ExtractStatus, FileFormat, FullText,
    FullTextSource, IdKind, Identifier, SearchRequestV2, StructuredSearch, TextFormat,
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

// Large journal PDFs (scanned back-catalog, theses) routinely exceed
// 50 MiB; 256 MiB leaves headroom while still bounding handler memory
// (the file is buffered in full before streaming to VFS).
const MAX_UPLOAD_BYTES: usize = 256 * 1024 * 1024;
const DEFAULT_FULLTEXT_CHARS: usize = 100_000;
const MAX_FULLTEXT_CHARS: usize = 500_000;

#[derive(Deserialize, Default, utoipa::IntoParams)]
struct FulltextPageQuery {
    /// Character offset (default 0).
    offset: Option<usize>,
    /// Character limit (default 100000, maximum 500000).
    limit: Option<usize>,
}

impl FulltextPageQuery {
    fn normalized(self) -> (usize, usize) {
        (
            self.offset.unwrap_or(0),
            self.limit
                .unwrap_or(DEFAULT_FULLTEXT_CHARS)
                .clamp(1, MAX_FULLTEXT_CHARS),
        )
    }
}

#[derive(Serialize, utoipa::ToSchema)]
struct ApiError {
    error: String,
}

type ApiResult = Result<Json<Value>, (StatusCode, Json<ApiError>)>;

pub fn router(shared: BibShared) -> Router {
    // Resume enabled RSS feeds on host startup, independently of GUI views.
    if let Ok(runtime) = tokio::runtime::Handle::try_current() {
        let startup = shared.clone();
        runtime.spawn(async move {
            if let Err(error) = startup.rss_service().await {
                tracing::error!(%error, "RSS subscription scheduler startup failed");
            }
        });
    }
    Router::new()
        .merge(crate::manuscripts::router())
        .merge(crate::discovery::router())
        .merge(crate::bib_transfer::router())
        .merge(crate::rss::router())
        .route("/health", get(health))
        .route("/articles", get(list_articles).post(create_article))
        .route("/articles/manual", post(create_manual_article))
        .route("/articles/trash", get(list_article_trash))
        .route("/articles/{id}/restore", post(restore_article))
        .route(
            "/articles/{id}/permanent",
            delete(permanently_delete_article),
        )
        .route("/articles/unfiled", get(list_unfiled_articles))
        .route("/articles/import", post(import_article))
        .route(
            "/articles/{id}",
            get(get_article).put(update_article).delete(delete_article),
        )
        .route(
            "/articles/{id}/attachments",
            get(list_attachments).post(upload_attachment),
        )
        .route(
            "/articles/{id}/attachments/{key}",
            get(get_attachment).delete(delete_attachment_by_key),
        )
        .route(
            "/articles/{id}/attachments/{key}/preferred",
            put(set_preferred_attachment),
        )
        .route(
            "/articles/{id}/attachments/{key}/annotations",
            get(list_attachment_annotations).post(add_attachment_annotation),
        )
        .route(
            "/articles/{id}/attachments/{key}/fulltext",
            get(get_attachment_fulltext),
        )
        .route(
            "/articles/{id}/attachments/{key}/fulltext/reextract",
            post(reextract_attachment_fulltext),
        )
        .route(
            "/articles/{id}/attachments/{key}/raw",
            get(download_attachment).head(download_attachment),
        )
        .route(
            "/articles/{id}/fulltext",
            get(get_fulltext)
                .post(upload_fulltext)
                .delete(delete_fulltext),
        )
        .route(
            "/articles/{id}/fulltext/structured",
            get(get_structured_fulltext).post(generate_structured_fulltext),
        )
        .route(
            "/articles/{id}/attachments/{key}/fulltext/structured",
            get(get_attachment_structure).post(generate_attachment_structure),
        )
        .route(
            "/articles/{id}/fulltext/raw",
            get(download_fulltext).head(download_fulltext),
        )
        .route(
            "/articles/{id}/fulltext/images/{name}",
            get(download_figure),
        )
        .route(
            "/articles/{id}/fulltext/reextract",
            post(reextract_fulltext),
        )
        .route(
            "/articles/{id}/annotations",
            get(list_annotations).post(add_annotation),
        )
        .route(
            "/annotations/{id}",
            delete(delete_annotation).patch(update_annotation),
        )
        .route(
            "/collections",
            get(list_collections).post(create_collection),
        )
        .route(
            "/collections/{id}",
            get(get_collection)
                .delete(delete_collection)
                .patch(update_collection),
        )
        .route(
            "/collections/{id}/articles",
            get(list_collection_articles).post(add_to_collection),
        )
        .route(
            "/collections/{id}/articles/{article_id}",
            delete(remove_from_collection),
        )
        .route("/collections/top", get(list_top_collections))
        .route("/collections/changes", get(collection_changes))
        .route("/collections/trash", get(list_trashed_collections))
        .route("/collections/{id}/collections", get(list_child_collections))
        .route("/collections/{id}/restore", post(restore_collection))
        .route("/collections/{id}/status", put(update_collection_status))
        .route("/requests", get(list_requests))
        .route("/export", get(export))
        .route("/search/external", get(search_external))
        .route("/search/v2", post(search_local_v2))
        .route(
            "/search/explore",
            post(explore_literature)
                .layer(axum::middleware::from_fn(crate::cache_control::no_cache)),
        )
        .route("/search/parse", post(parse_search_query))
        .route("/search/cancel", post(cancel_search_request))
        .route("/search/export", post(export_search))
        .route("/articles/{id}/search-evidence", post(search_evidence))
        .route(
            "/saved-searches",
            get(list_saved_searches).post(create_saved_search),
        )
        .route(
            "/saved-searches/{id}",
            put(update_saved_search).delete(delete_saved_search),
        )
        .route("/search/status", get(search_index_status))
        .route(
            "/search/semantic",
            get(semantic_search_status).put(configure_semantic_search),
        )
        .route("/search/rebuild", post(rebuild_search_index))
        .route("/search/semantic/models", post(semantic_models))
        .route("/search/semantic/maintenance", post(semantic_maintenance))
        .with_state(Arc::new(shared))
        .layer(DefaultBodyLimit::max(MAX_UPLOAD_BYTES))
}

#[utoipa::path(method(get), path = "/api/v1/bib/health", tag = "bibliography",
    operation_id = "bib_bib_health",
    summary = "Health",
    responses((status = 200, description = "Health", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn health(State(shared): State<Arc<BibShared>>) -> ApiResult {
    let count = shared.bib.article_count().await.map_err(internal)?;
    Ok(Json(json!({
        "status": "ok",
        "article_count": count,
        "sources": shared.gateway.source_names(),
    })))
}

/// Multipart read failures carry a generic "Error parsing
/// `multipart/form-data` request" message that hides the real cause —
/// most often the router-level body limit cutting the stream mid-field.
/// `MultipartError::status()` already classifies body-limit failures as
/// 413, so route through it and give those a actionable message instead
/// of a misleading 400.
fn multipart_rejection(
    multipart_error: axum::extract::multipart::MultipartError,
) -> (StatusCode, Json<ApiError>) {
    let status = multipart_error.status();
    if status == StatusCode::PAYLOAD_TOO_LARGE {
        error(
            status,
            format!("upload exceeds {} byte limit", MAX_UPLOAD_BYTES),
        )
    } else {
        error(status, multipart_error.to_string())
    }
}

fn error(status: StatusCode, message: impl Into<String>) -> (StatusCode, Json<ApiError>) {
    (
        status,
        Json(ApiError {
            error: message.into(),
        }),
    )
}

fn internal(message: impl std::fmt::Display) -> (StatusCode, Json<ApiError>) {
    error(StatusCode::INTERNAL_SERVER_ERROR, message.to_string())
}

fn parse_limit(raw: Option<&str>, default: usize) -> Result<usize, (StatusCode, Json<ApiError>)> {
    let value = raw
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(default);
    if value == 0 {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "limit must be greater than 0",
        ));
    }
    Ok(value.clamp(1, 500))
}

fn parse_offset(raw: Option<&str>) -> Result<usize, (StatusCode, Json<ApiError>)> {
    raw.unwrap_or("0").parse::<usize>().map_err(|_| {
        error(
            StatusCode::BAD_REQUEST,
            "offset must be a non-negative integer",
        )
    })
}

fn attachment_type_summary(summary: &AttachmentTypeSummary) -> Value {
    json!({
        "pdf": summary.pdf,
        "snapshot": summary.snapshot,
        "link": summary.link,
        "file": summary.file,
        "note": summary.note,
        "count": summary.count,
    })
}

async fn attachment_summary_map(
    shared: &BibShared,
    articles: &[Article],
) -> Result<HashMap<String, Value>, (StatusCode, Json<ApiError>)> {
    let ids = articles
        .iter()
        .map(|article| article.id.clone())
        .collect::<Vec<_>>();
    let summaries = shared
        .bib
        .attachment_type_summaries(&ids)
        .await
        .map_err(internal)?;
    Ok(summaries
        .into_iter()
        .map(|summary| {
            (
                summary.article_id.clone(),
                attachment_type_summary(&summary),
            )
        })
        .collect())
}

fn search_error(failure: bib_base::Error) -> (StatusCode, Json<ApiError>) {
    let status = match &failure {
        bib_base::Error::InvalidSearchQuery(_) => StatusCode::BAD_REQUEST,
        bib_base::Error::SearchConflict(_) => StatusCode::CONFLICT,
        bib_base::Error::SemanticUnavailable(_) | bib_base::Error::SemanticResourceLimit { .. } => {
            StatusCode::SERVICE_UNAVAILABLE
        }
        bib_base::Error::SearchCancelled => StatusCode::from_u16(499).expect("valid status"),
        bib_base::Error::NotFound(_) => StatusCode::NOT_FOUND,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    error(status, failure.to_string())
}
#[utoipa::path(method(get), path = "/api/v1/bib/saved-searches", tag = "bibliography-search",
    operation_id = "bib_bib_list_saved_searches",
    summary = "List saved searches",
    responses((status = 200, description = "List saved searches", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn list_saved_searches(State(shared): State<Arc<BibShared>>) -> ApiResult {
    Ok(Json(
        json!({"saved_searches":shared.bib.list_saved_searches().await.map_err(search_error)?}),
    ))
}
#[utoipa::path(method(post), path = "/api/v1/bib/saved-searches", tag = "bibliography-search",
    operation_id = "bib_bib_create_saved_search",
    summary = "Create saved search",
    request_body = bib_types::SaveSearchInput,
    responses((status = 201, description = "Create saved search", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn create_saved_search(
    State(shared): State<Arc<BibShared>>,
    Json(input): Json<bib_types::SaveSearchInput>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<ApiError>)> {
    let rule = shared
        .bib
        .save_search(None, input)
        .await
        .map_err(search_error)?;
    Ok((StatusCode::CREATED, Json(json!({"saved_search":rule}))))
}
#[utoipa::path(method(put), path = "/api/v1/bib/saved-searches/{id}", tag = "bibliography-search",
    operation_id = "bib_bib_update_saved_search",
    summary = "Update saved search",
    params(("id" = String, Path, description = "id")),
    request_body = bib_types::SaveSearchInput,
    responses((status = 200, description = "Update saved search", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn update_saved_search(
    State(shared): State<Arc<BibShared>>,
    Path(id): Path<String>,
    Json(input): Json<bib_types::SaveSearchInput>,
) -> ApiResult {
    let rule = shared
        .bib
        .save_search(Some(&id), input)
        .await
        .map_err(search_error)?;
    Ok(Json(json!({"saved_search":rule})))
}
#[derive(Deserialize, utoipa::IntoParams)]
struct DeleteSavedSearchQuery {
    expected_version: u64,
}
#[utoipa::path(method(delete), path = "/api/v1/bib/saved-searches/{id}", tag = "bibliography-search",
    operation_id = "bib_bib_delete_saved_search",
    summary = "Delete saved search",
    params(("id" = String, Path, description = "id"), DeleteSavedSearchQuery),
    responses((status = 204, description = "Completed"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn delete_saved_search(
    State(shared): State<Arc<BibShared>>,
    Path(id): Path<String>,
    Query(query): Query<DeleteSavedSearchQuery>,
) -> Result<StatusCode, (StatusCode, Json<ApiError>)> {
    shared
        .bib
        .delete_saved_search(&id, query.expected_version)
        .await
        .map_err(search_error)?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(method(post), path = "/api/v1/bib/articles/{id}/search-evidence", tag = "bibliography-search",
    operation_id = "bib_bib_search_evidence",
    summary = "Search evidence",
    params(("x-search-request-id" = Option<String>, Header), ("id" = String, Path, description = "id")),
    request_body = bib_types::SearchEvidenceRequest,
    responses((status = 200, description = "Search evidence", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn search_evidence(
    State(shared): State<Arc<BibShared>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(input): Json<bib_types::SearchEvidenceRequest>,
) -> ApiResult {
    let page = cancellable_search(&shared, &headers, shared.bib.search_evidence(&id, input))
        .await
        .map_err(search_error)?;
    Ok(Json(serde_json::to_value(page).map_err(internal)?))
}

#[derive(Deserialize, utoipa::ToSchema)]
struct SearchExportInput {
    search: SearchRequestV2,
    format: Option<String>,
}
#[utoipa::path(method(post), path = "/api/v1/bib/search/export", tag = "bibliography-search",
    operation_id = "bib_bib_export_search",
    summary = "Export search",
    request_body = SearchExportInput,
    params(("x-search-request-id" = Option<String>, Header)),
    responses((status = 200, description = "Export search", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn export_search(
    State(shared): State<Arc<BibShared>>,
    headers: HeaderMap,
    Json(input): Json<SearchExportInput>,
) -> ApiResult {
    let format = match input.format.as_deref().unwrap_or("bibtex") {
        "bibtex" => ExportFormat::Bibtex,
        "ris" => ExportFormat::Ris,
        "markdown" => ExportFormat::Markdown,
        "csl_json" => ExportFormat::CslJson,
        _ => return Err(error(StatusCode::BAD_REQUEST, "unsupported export format")),
    };
    let basis = if input.search.mode == bib_types::SearchMode::Hybrid {
        "candidate_pool"
    } else {
        "complete_matches"
    };
    let articles = cancellable_search(&shared, &headers, shared.bib.export_search(input.search))
        .await
        .map_err(search_error)?;
    Ok(Json(
        json!({"format":format.extension(),"count":articles.len(),"result_basis":basis,"export":bib_base::render_all(&articles,format)}),
    ))
}

#[derive(Deserialize, utoipa::ToSchema)]
struct ParseSearchInput {
    query: String,
}
#[utoipa::path(method(post), path = "/api/v1/bib/search/parse", tag = "bibliography-search",
    operation_id = "bib_bib_parse_search_query",
    summary = "Parse search query",
    request_body = ParseSearchInput,
    responses((status = 200, description = "Parse search query", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn parse_search_query(Json(input): Json<ParseSearchInput>) -> ApiResult {
    let expression = bib_types::parse_search_query(&input.query)
        .map_err(|e| error(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(json!({"expression":expression})))
}

#[derive(Deserialize, utoipa::ToSchema)]
struct CancelSearchInput {
    request_id: String,
}
#[utoipa::path(method(post), path = "/api/v1/bib/search/cancel", tag = "bibliography-search",
    operation_id = "bib_bib_cancel_search_request",
    summary = "Cancel search request",
    request_body = CancelSearchInput,
    responses((status = 202, description = "Cancel search request", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn cancel_search_request(
    State(shared): State<Arc<BibShared>>,
    Json(input): Json<CancelSearchInput>,
) -> Result<StatusCode, (StatusCode, Json<ApiError>)> {
    shared
        .search_cancellations
        .cancel(&input.request_id)
        .map_err(search_error)?;
    Ok(StatusCode::ACCEPTED)
}
async fn cancellable_search<T>(
    shared: &BibShared,
    headers: &HeaderMap,
    future: impl std::future::Future<Output = bib_base::Result<T>>,
) -> bib_base::Result<T> {
    let Some(id) = headers.get("x-search-request-id") else {
        return future.await;
    };
    let id = id
        .to_str()
        .map_err(|_| bib_base::Error::InvalidSearchQuery("invalid request ID".into()))?;
    let mut guard = shared.search_cancellations.register(id)?;
    tokio::select! {biased; _=guard.cancelled()=>Err(bib_base::Error::SearchCancelled),result=future=>result}
}

#[utoipa::path(method(post), path = "/api/v1/bib/search/explore", tag = "bibliography-search",
    operation_id = "bib_bib_explore_literature",
    summary = "Explore literature",
    request_body = bib_base::literature_exploration::ExplorationRequest,
    params(("x-search-request-id" = Option<String>, Header)),
    responses((status = 200, description = "Explore literature", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn explore_literature(
    State(shared): State<Arc<BibShared>>,
    headers: HeaderMap,
    Json(input): Json<bib_base::literature_exploration::ExplorationRequest>,
) -> Response {
    use bib_base::literature_exploration::{ExplorationError, explore};
    use bib_types::discovery::SourceFailureKind;
    let guard = if let Some(id) = headers.get("x-search-request-id") {
        let id = match id.to_str() {
            Ok(id) => id,
            Err(_) => return error(StatusCode::BAD_REQUEST, "invalid request ID").into_response(),
        };
        match shared.search_cancellations.register(id) {
            Ok(guard) => Some(guard),
            Err(failure) => return search_error(failure).into_response(),
        }
    } else {
        None
    };
    let result = if let Some(mut guard) = guard {
        tokio::select! {biased;
            _=guard.cancelled()=>return search_error(bib_base::Error::SearchCancelled).into_response(),
            result=explore(&shared.s2,input)=>result,
        }
    } else {
        explore(&shared.s2, input).await
    };
    match result {
        Ok(page) => Json(page).into_response(),
        Err(ExplorationError::Invalid(message)) => {
            error(StatusCode::BAD_REQUEST, message).into_response()
        }
        Err(ExplorationError::CursorExpired) => error(
            StatusCode::CONFLICT,
            "Exploration cursor expired; restart this list",
        )
        .into_response(),
        Err(ExplorationError::Upstream(failure)) => {
            let status = match failure.kind {
                SourceFailureKind::RateLimited => StatusCode::TOO_MANY_REQUESTS,
                SourceFailureKind::Timeout => StatusCode::GATEWAY_TIMEOUT,
                SourceFailureKind::InvalidQuery | SourceFailureKind::Unsupported => {
                    StatusCode::BAD_REQUEST
                }
                SourceFailureKind::AuthRequired => StatusCode::SERVICE_UNAVAILABLE,
                _ => StatusCode::BAD_GATEWAY,
            };
            let mut response = (
                status,
                Json(json!({"error":failure.message,"failure":failure})),
            )
                .into_response();
            if let Some(seconds) = failure.retry_after_seconds {
                if let Ok(value) = seconds.to_string().parse() {
                    response.headers_mut().insert(header::RETRY_AFTER, value);
                }
            }
            response
        }
    }
}

#[utoipa::path(method(get), path = "/api/v1/bib/search/status", tag = "bibliography-search",
    operation_id = "bib_bib_search_index_status",
    summary = "Search index status",
    responses((status = 200, description = "Search index status", body = bib_types::SearchIndexStatus, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn search_index_status(State(shared): State<Arc<BibShared>>) -> ApiResult {
    Ok(Json(
        serde_json::to_value(shared.bib.search_index_status().await.map_err(internal)?)
            .map_err(internal)?,
    ))
}
#[utoipa::path(method(get), path = "/api/v1/bib/search/semantic", tag = "bibliography-search",
    operation_id = "bib_bib_semantic_search_status",
    summary = "Semantic search status",
    responses((status = 200, description = "Semantic search status", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn semantic_search_status(State(shared): State<Arc<BibShared>>) -> ApiResult {
    Ok(Json(
        serde_json::to_value(shared.bib.semantic_search_status().map_err(search_error)?)
            .map_err(internal)?,
    ))
}
#[utoipa::path(method(post), path = "/api/v1/bib/search/semantic/models", tag = "bibliography-search",
    operation_id = "bib_bib_semantic_models",
    summary = "Semantic models",
    request_body = bib_base::semantic_service::SemanticModelDiscovery,
    responses((status = 200, description = "Semantic models", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn semantic_models(
    Json(input): Json<bib_base::semantic_service::SemanticModelDiscovery>,
) -> ApiResult {
    let models = bib_base::semantic_service::installed_semantic_models(input)
        .await
        .map_err(search_error)?;
    Ok(Json(json!({"models":models})))
}
#[utoipa::path(method(post), path = "/api/v1/bib/search/semantic/maintenance", tag = "bibliography-search",
    operation_id = "bib_bib_semantic_maintenance",
    summary = "Semantic maintenance",
    request_body = bib_base::semantic_service::SemanticMaintenanceRequest,
    responses((status = 202, description = "Semantic maintenance", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn semantic_maintenance(
    State(shared): State<Arc<BibShared>>,
    Json(input): Json<bib_base::semantic_service::SemanticMaintenanceRequest>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<ApiError>)> {
    let maintenance = shared
        .bib
        .maintain_semantic_search(input)
        .await
        .map_err(search_error)?;
    Ok((
        StatusCode::ACCEPTED,
        Json(
            json!({"maintenance":maintenance,"status":shared.bib.semantic_search_status().map_err(search_error)?}),
        ),
    ))
}
#[utoipa::path(method(put), path = "/api/v1/bib/search/semantic", tag = "bibliography-search",
    operation_id = "bib_bib_configure_semantic_search",
    summary = "Configure semantic search",
    request_body = bib_base::semantic_service::SemanticConfig,
    responses((status = 202, description = "Configure semantic search", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn configure_semantic_search(
    State(shared): State<Arc<BibShared>>,
    Json(config): Json<bib_base::semantic_service::SemanticConfig>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<ApiError>)> {
    let generation = shared
        .bib
        .configure_semantic_search(config)
        .await
        .map_err(search_error)?;
    Ok((
        StatusCode::ACCEPTED,
        Json(
            json!({"configuration_generation":generation,"status":shared.bib.semantic_search_status().map_err(search_error)?}),
        ),
    ))
}
#[utoipa::path(method(post), path = "/api/v1/bib/search/rebuild", tag = "bibliography-search",
    operation_id = "bib_bib_rebuild_search_index",
    summary = "Rebuild search index",
    responses((status = 202, description = "Rebuild search index", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn rebuild_search_index(
    State(shared): State<Arc<BibShared>>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<ApiError>)> {
    shared
        .bib
        .request_search_rebuild()
        .await
        .map_err(|failure| {
            let status = if matches!(&failure, bib_base::Error::InvalidSearchQuery(_)) {
                StatusCode::BAD_REQUEST
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            };
            error(status, failure.to_string())
        })?;
    let status = shared.bib.search_index_status().await.map_err(internal)?;
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::to_value(status).map_err(internal)?),
    ))
}

#[utoipa::path(method(post), path = "/api/v1/bib/search/v2", tag = "bibliography-search",
    operation_id = "bib_bib_search_local_v2",
    summary = "Search local v2",
    request_body = SearchRequestV2,
    params(("x-search-request-id" = Option<String>, Header)),
    responses((status = 200, description = "Search local v2", body = bib_types::SearchPageV2, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn search_local_v2(
    State(shared): State<Arc<BibShared>>,
    headers: HeaderMap,
    Json(request): Json<SearchRequestV2>,
) -> ApiResult {
    let page = cancellable_search(&shared, &headers, shared.bib.search_v2(request))
        .await
        .map_err(search_error)?;
    let summaries = attachment_summary_map(&shared, &page.articles).await?;
    let mut payload = serde_json::to_value(page).map_err(internal)?;
    payload["attachment_summaries"] = serde_json::to_value(summaries).map_err(internal)?;
    Ok(Json(payload))
}

#[utoipa::path(method(get), path = "/api/v1/bib/articles", tag = "bibliography",
    operation_id = "bib_bib_list_articles",
    summary = "List articles",
    params(("limit" = Option<usize>, Query), ("offset" = Option<usize>, Query), ("query" = Option<String>, Query)),
    responses((status = 200, description = "List articles", body = crate::bib_openapi::ArticleListResponse, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn list_articles(
    State(shared): State<Arc<BibShared>>,
    Query(params): Query<HashMap<String, String>>,
) -> ApiResult {
    let query = params.get("query").map(String::as_str).unwrap_or("");
    let limit = parse_limit(params.get("limit").map(String::as_str), 100)?;
    let offset = parse_offset(params.get("offset").map(String::as_str))?;
    let page = shared
        .bib
        .query_collection_articles(CollectionQuery {
            collection_id: None,
            include_descendants: false,
            unfiled: false,
            query: query.to_owned(),
            limit,
            offset,
        })
        .await
        .map_err(collection_error)?;
    let attachment_summaries = attachment_summary_map(&shared, &page.articles).await?;
    Ok(Json(
        json!({"total":page.total,"articles":page.articles,"associations":page.associations,"attachment_summaries":attachment_summaries}),
    ))
}

#[utoipa::path(method(get), path = "/api/v1/bib/articles/unfiled", tag = "bibliography",
    operation_id = "bib_bib_list_unfiled_articles",
    summary = "List unfiled articles",
    params(("limit" = Option<usize>, Query), ("offset" = Option<usize>, Query), ("query" = Option<String>, Query)),
    responses((status = 200, description = "List unfiled articles", body = crate::bib_openapi::ArticleListResponse, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn list_unfiled_articles(
    State(shared): State<Arc<BibShared>>,
    Query(params): Query<HashMap<String, String>>,
) -> ApiResult {
    let limit = parse_limit(params.get("limit").map(String::as_str), 500)?;
    let offset = parse_offset(params.get("offset").map(String::as_str))?;
    let page = shared
        .bib
        .query_collection_articles(CollectionQuery {
            collection_id: None,
            include_descendants: false,
            unfiled: true,
            query: params.get("query").cloned().unwrap_or_default(),
            limit,
            offset,
        })
        .await
        .map_err(collection_error)?;
    let attachment_summaries = attachment_summary_map(&shared, &page.articles).await?;
    Ok(Json(
        json!({"total":page.total,"articles":page.articles,"associations":page.associations,"attachment_summaries":attachment_summaries}),
    ))
}

#[derive(Deserialize, utoipa::ToSchema)]
struct CreateArticleRequest {
    title: String,
    doi: Option<String>,
    pmid: Option<String>,
    arxiv: Option<String>,
    #[serde(default)]
    authors: Vec<String>,
    year: Option<u16>,
    journal: Option<String>,
    volume: Option<String>,
    issue: Option<String>,
    pages: Option<String>,
    abstract_text: Option<String>,
    #[serde(default)]
    keywords: Vec<String>,
    #[serde(default)]
    pub_types: Vec<String>,
    source: Option<String>,
}

#[utoipa::path(method(post), path = "/api/v1/bib/articles", tag = "bibliography",
    operation_id = "bib_bib_create_article",
    summary = "Create article",
    request_body = CreateArticleRequest,
    responses((status = 201, description = "Create article", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn create_article(
    State(shared): State<Arc<BibShared>>,
    Json(input): Json<CreateArticleRequest>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<ApiError>)> {
    let article = article_from_input(input)?;

    for identifier in &article.identifiers {
        if let Some(existing) = shared
            .bib
            .find_by_identifier(identifier.kind, &identifier.value)
            .await
            .map_err(internal)?
        {
            return Err(error(
                StatusCode::CONFLICT,
                format!(
                    "identifier {}:{} is already stored as {}",
                    identifier.kind.as_str(),
                    identifier.value,
                    existing.id
                ),
            ));
        }
    }

    shared
        .bib
        .upsert_article(&article)
        .await
        .map_err(internal)?;
    Ok((StatusCode::CREATED, Json(json!({ "article": article }))))
}

fn article_from_input(
    input: CreateArticleRequest,
) -> Result<Article, (StatusCode, Json<ApiError>)> {
    if input.title.trim().is_empty() {
        return Err(error(StatusCode::BAD_REQUEST, "title is required"));
    }

    let mut identifiers = Vec::new();
    if let Some(doi) = normalize_optional(input.doi.as_deref()) {
        identifiers.push(Identifier::doi(doi));
    }
    if let Some(pmid) = normalize_optional(input.pmid.as_deref()) {
        identifiers.push(Identifier::pmid(pmid));
    }
    if let Some(arxiv) = normalize_optional(input.arxiv.as_deref()) {
        identifiers.push(Identifier::new(IdKind::Arxiv, arxiv));
    }

    let authors = input
        .authors
        .iter()
        .filter_map(|display| parse_display_author(display))
        .collect::<Vec<_>>();
    let id = identifiers
        .first()
        .map(|primary| format!("{}:{}", primary.kind.as_str(), primary.value))
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let now = Utc::now();

    Ok(Article {
        id,
        citekey: None,
        title: input.title.trim().to_owned(),
        authors,
        identifiers,
        abstract_text: clean_optional(input.abstract_text),
        year: input.year,
        month: None,
        journal: clean_optional(input.journal),
        volume: clean_optional(input.volume),
        issue: clean_optional(input.issue),
        pages: clean_optional(input.pages),
        issn: None,
        essn: None,
        language: None,
        pub_types: input.pub_types,
        keywords: input.keywords,
        source: parse_article_source(input.source.as_deref()),
        extra_fields: Default::default(),
        created_at: Some(now),
        updated_at: Some(now),
    })
}

fn normalize_optional(value: Option<&str>) -> Option<String> {
    let value = value?.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

fn clean_optional(value: Option<String>) -> Option<String> {
    let value = value?.trim().to_owned();
    (!value.is_empty()).then_some(value)
}

fn parse_display_author(display: &str) -> Option<Author> {
    let display = display.trim();
    if display.is_empty() {
        return None;
    }
    let (last_name, fore_name) = match display.split_once(' ') {
        Some((last, fore)) => (last.to_owned(), Some(fore.trim().to_owned())),
        None => (display.to_owned(), None),
    };
    Some(Author {
        last_name,
        fore_name,
        initials: None,
        affiliation: None,
        orcid: None,
        corresponding: false,
    })
}

fn parse_article_source(source: Option<&str>) -> ArticleSource {
    match source.unwrap_or("manual").to_ascii_lowercase().as_str() {
        "pubmed" => ArticleSource::Pubmed,
        "crossref" | "doi" => ArticleSource::CrossRef,
        "arxiv" => ArticleSource::Arxiv,
        "biorxiv" => ArticleSource::Biorxiv,
        "europepmc" => ArticleSource::EuropePmc,
        "semantic_scholar" | "s2" => ArticleSource::SemanticScholar,
        "openalex" => ArticleSource::OpenAlex,
        "manual" => ArticleSource::Manual,
        _ => ArticleSource::Unknown,
    }
}

#[utoipa::path(method(post), path = "/api/v1/bib/articles/import", tag = "bibliography",
    operation_id = "bib_bib_import_article",
    summary = "Import article",
    request_body = ImportArticleRequest,
    responses((status = 200, description = "Import article", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn import_article(
    State(shared): State<Arc<BibShared>>,
    Json(input): Json<ImportArticleRequest>,
) -> ApiResult {
    if input.id.trim().is_empty() {
        return Err(error(StatusCode::BAD_REQUEST, "id is required"));
    }
    let kind = parse_id_kind(&input.id_type).ok_or_else(|| {
        error(
            StatusCode::BAD_REQUEST,
            "id_type must be doi, pmid, arxiv, biorxiv, s2, or openalex",
        )
    })?;
    let identifier = Identifier::new(kind, input.id.trim());

    if let Some(existing) = shared
        .bib
        .find_by_identifier(identifier.kind, &identifier.value)
        .await
        .map_err(internal)?
    {
        if let Some(collection_id) = input.collection_id.as_deref() {
            shared
                .bib
                .ensure_collection_membership(collection_id, &existing.id)
                .await
                .map_err(collection_error)?;
        }
        let fulltext_fetched = if input.fetch_fulltext.unwrap_or(true) {
            fetch_fulltext_stored(&shared, &existing).await.is_some()
        } else {
            false
        };
        return Ok(Json(
            json!({ "cached": true, "article": existing,"fulltext_fetched":fulltext_fetched }),
        ));
    }

    let fetched = if let Some(source) = input.source.as_deref() {
        shared
            .gateway
            .fetch_from(source, &identifier)
            .await
            .ok()
            .flatten()
            .map(|article| (source.to_owned(), article))
    } else {
        shared.gateway.fetch(&identifier).await
    };

    let Some((source, mut article)) = fetched else {
        return Err(error(
            StatusCode::NOT_FOUND,
            format!("article {}:{} was not found", input.id_type, input.id),
        ));
    };
    if article.title.trim().is_empty() {
        return Err(error(
            StatusCode::BAD_GATEWAY,
            format!("source {source} returned an article without a title"),
        ));
    }
    article.updated_at = Some(Utc::now());
    save_imported_article(&shared, &article, input.collection_id.as_deref()).await?;

    let fulltext_fetched = if input.fetch_fulltext.unwrap_or(true) {
        fetch_fulltext_stored(&shared, &article).await.is_some()
    } else {
        false
    };

    Ok(Json(json!({
        "cached": false,
        "source": source,
        "fulltext_fetched": fulltext_fetched,
        "article": article,
    })))
}

#[derive(Deserialize, utoipa::ToSchema)]
struct ImportArticleRequest {
    collection_id: Option<String>,
    id_type: String,
    id: String,
    source: Option<String>,
    fetch_fulltext: Option<bool>,
}

async fn save_imported_article(
    shared: &BibShared,
    article: &Article,
    collection_id: Option<&str>,
) -> Result<(), (StatusCode, Json<ApiError>)> {
    if let Some(id) = collection_id {
        shared
            .bib
            .upsert_articles_with_collection(
                std::slice::from_ref(article),
                id,
                &[CollectionAssignment {
                    article_id: article.id.clone(),
                    role: ArticleRole::Referenced,
                    added_by: AddedBy::User,
                    note: None,
                }],
            )
            .await
            .map_err(collection_error)?;
    } else {
        shared.bib.upsert_article(article).await.map_err(internal)?;
    }
    Ok(())
}

fn parse_id_kind(value: &str) -> Option<IdKind> {
    match value.to_ascii_lowercase().as_str() {
        "doi" => Some(IdKind::Doi),
        "pmid" => Some(IdKind::Pmid),
        "pmc" => Some(IdKind::Pmc),
        "arxiv" => Some(IdKind::Arxiv),
        "biorxiv" => Some(IdKind::Biorxiv),
        "s2" => Some(IdKind::S2),
        "openalex" => Some(IdKind::OpenAlex),
        _ => None,
    }
}

#[utoipa::path(method(get), path = "/api/v1/bib/articles/{id}", tag = "bibliography",
    operation_id = "bib_bib_get_article",
    summary = "Get article",
    params(("id" = String, Path, description = "id"), FulltextPageQuery),
    responses((status = 200, description = "Get article", body = crate::bib_openapi::ArticleDetailResponse, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn get_article(
    State(shared): State<Arc<BibShared>>,
    Path(id): Path<String>,
    Query(page_query): Query<FulltextPageQuery>,
) -> ApiResult {
    // The path segment is the internal id OR a stable citekey — the wiki
    // citation chips navigate by citekey.
    let article = match shared.bib.get_article(&id).await.map_err(internal)? {
        Some(a) => a,
        None => shared
            .bib
            .find_by_citekey(&id)
            .await
            .map_err(internal)?
            .ok_or_else(|| error(StatusCode::NOT_FOUND, format!("article {id} not found")))?,
    };
    let id = article.id.clone();
    let (offset, limit) = page_query.normalized();
    let fulltext_page = shared
        .bib
        .get_fulltext_page(&id, offset, limit)
        .await
        .map_err(internal)?;
    let annotations = shared
        .bib
        .list_annotations(&id, None)
        .await
        .map_err(internal)?;
    let pagination = fulltext_page.as_ref().map(|page| {
        json!({
            "offset": page.offset,
            "limit": page.limit,
            "total_chars": page.total_chars,
            "truncated": page.truncated,
            "next_offset": page.next_offset,
        })
    });
    let fulltext = fulltext_page.map(|page| page.fulltext);

    let attachments = shared.bib.zotero_attachments(&id).await.map_err(internal)?;
    Ok(Json(json!({
        "revision": bib_base::article_revision(&article),
        "article": article,
        "attachments":attachments,
        "fulltext": fulltext,
        "fulltext_pagination": pagination,
        "annotations": annotations,
    })))
}

#[derive(Deserialize, utoipa::ToSchema)]
struct UpdateArticleRequest {
    #[serde(flatten)]
    article: Article,
    expected_revision: Option<String>,
}

fn reliability_error(failure: bib_base::Error) -> (StatusCode, Json<ApiError>) {
    let status = match &failure {
        bib_base::Error::MetadataConflict(_) => StatusCode::CONFLICT,
        bib_base::Error::NotFound(_) => StatusCode::NOT_FOUND,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    error(status, failure.to_string())
}

fn validate_edited_article(article: &mut Article) -> Result<(), (StatusCode, Json<ApiError>)> {
    article.title = article.title.trim().to_owned();
    if article.title.is_empty() {
        return Err(error(StatusCode::BAD_REQUEST, "title cannot be empty"));
    }
    if article.year.is_some_and(|year| year == 0 || year > 9999) {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "year must be between 1 and 9999",
        ));
    }
    if article.month.is_some_and(|month| month == 0 || month > 12) {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "month must be between 1 and 12",
        ));
    }
    for author in &mut article.authors {
        author.last_name = author.last_name.trim().to_owned();
        if author.last_name.is_empty() {
            return Err(error(
                StatusCode::BAD_REQUEST,
                "author family or organization name cannot be empty",
            ));
        }
    }
    let mut kinds = std::collections::HashSet::new();
    for identifier in &mut article.identifiers {
        identifier.value = identifier.value.trim().to_owned();
        if identifier.value.is_empty() || !kinds.insert(identifier.kind.as_str()) {
            return Err(error(
                StatusCode::BAD_REQUEST,
                "identifier values must be nonempty and each identifier type may occur only once",
            ));
        }
    }
    Ok(())
}
#[utoipa::path(method(post), path = "/api/v1/bib/articles/manual", tag = "bibliography",
    operation_id = "bib_bib_create_manual_article",
    summary = "Create manual article",
    request_body = Article,
    responses((status = 201, description = "Create manual article", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn create_manual_article(
    State(shared): State<Arc<BibShared>>,
    Json(mut article): Json<Article>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<ApiError>)> {
    validate_edited_article(&mut article)?;
    let article = shared
        .bib
        .create_manual_article_checked(article)
        .await
        .map_err(reliability_error)?;
    Ok((
        StatusCode::CREATED,
        Json(json!({"revision":bib_base::article_revision(&article),"article":article})),
    ))
}

#[utoipa::path(method(put), path = "/api/v1/bib/articles/{id}", tag = "bibliography",
    operation_id = "bib_bib_update_article",
    summary = "Update article",
    params(("id" = String, Path, description = "id")),
    request_body = UpdateArticleRequest,
    responses((status = 200, description = "Update article", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn update_article(
    State(shared): State<Arc<BibShared>>,
    Path(id): Path<String>,
    Json(mut input): Json<UpdateArticleRequest>,
) -> ApiResult {
    validate_edited_article(&mut input.article)?;
    input.article.id = id;
    let article = shared
        .bib
        .update_article_checked(input.article, input.expected_revision)
        .await
        .map_err(reliability_error)?;
    Ok(Json(
        json!({ "revision":bib_base::article_revision(&article), "article": article }),
    ))
}

#[derive(Deserialize, utoipa::IntoParams)]
struct ArticleTrashQuery {
    limit: Option<usize>,
    offset: Option<usize>,
}
#[utoipa::path(method(get), path = "/api/v1/bib/articles/trash", tag = "bibliography",
    operation_id = "bib_bib_list_article_trash",
    summary = "List article trash",
    params(ArticleTrashQuery),
    responses((status = 200, description = "List article trash", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn list_article_trash(
    State(shared): State<Arc<BibShared>>,
    Query(input): Query<ArticleTrashQuery>,
) -> ApiResult {
    let (articles, total) = shared
        .bib
        .list_article_trash(
            input.limit.unwrap_or(50).clamp(1, 500),
            input.offset.unwrap_or(0),
        )
        .await
        .map_err(internal)?;
    Ok(Json(json!({"articles":articles,"total":total})))
}
#[utoipa::path(method(post), path = "/api/v1/bib/articles/{id}/restore", tag = "bibliography",
    operation_id = "bib_bib_restore_article",
    summary = "Restore article",
    params(("id" = String, Path, description = "id")),
    responses((status = 200, description = "Restore article", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn restore_article(
    State(shared): State<Arc<BibShared>>,
    Path(id): Path<String>,
) -> ApiResult {
    let restored = shared
        .bib
        .set_article_trash(&id, false)
        .await
        .map_err(reliability_error)?;
    Ok(Json(json!({"restored":restored,"id":id})))
}
#[utoipa::path(method(delete), path = "/api/v1/bib/articles/{id}", tag = "bibliography",
    operation_id = "bib_bib_delete_article",
    summary = "Delete article",
    params(("id" = String, Path, description = "id")),
    responses((status = 200, description = "Delete article", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn delete_article(State(shared): State<Arc<BibShared>>, Path(id): Path<String>) -> ApiResult {
    let deleted = shared
        .bib
        .set_article_trash(&id, true)
        .await
        .map_err(reliability_error)?;
    Ok(Json(json!({"deleted":deleted,"trashed":true,"id":id})))
}
#[utoipa::path(method(delete), path = "/api/v1/bib/articles/{id}/permanent", tag = "bibliography",
    operation_id = "bib_bib_permanently_delete_article",
    summary = "Permanently delete article",
    params(("id" = String, Path, description = "id")),
    responses((status = 200, description = "Permanently delete article", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn permanently_delete_article(
    State(shared): State<Arc<BibShared>>,
    Path(id): Path<String>,
) -> ApiResult {
    let attachments = shared.bib.zotero_attachments(&id).await.map_err(internal)?;
    let mut files = Vec::new();
    for attachment in &attachments {
        if let Some(fulltext) = shared
            .bib
            .get_attachment_fulltext(&id, &attachment.key)
            .await
            .map_err(internal)?
        {
            files.push((attachment.key.clone(), fulltext));
        }
    }
    let fulltext = shared.bib.get_fulltext(&id).await.map_err(internal)?;
    let removed = shared
        .bib
        .erase_trashed_article(&id)
        .await
        .map_err(reliability_error)?;
    if removed > 0 {
        for (key, file) in files {
            delete_attachment_figures(&shared, &id, &key, &file).await;
        }
        if let Some(ref file) = fulltext {
            delete_article_figures(&shared, file).await;
        }
        let mut paths = std::collections::HashSet::new();
        for attachment in attachments {
            if let Some(path) = attachment.vfs_path {
                paths.insert(path);
            }
        }
        if let Some(file) = fulltext {
            paths.insert(file.file_path);
        }
        for path in paths {
            if let Some(path) = literature_address(&path) {
                if let Err(failure) = delete_stored_file(&shared, &path).await {
                    tracing::warn!(path=%path,error=%failure.1.error,"article removed but stored object remains");
                }
            }
        }
    }
    Ok(Json(
        json!({"deleted":removed>0,"id":id,"rows_removed":removed}),
    ))
}

/// Accepts the path segment as the internal article id OR a stable citekey
/// (agent / wiki links navigate by citekey) and returns the canonical id,
/// so the attachment, fulltext and annotation routes below resolve the
/// same record `get_article` does.
async fn require_active_article(
    shared: &BibShared,
    id: &str,
) -> Result<String, (StatusCode, Json<ApiError>)> {
    let article = match shared.bib.get_article(id).await.map_err(internal)? {
        Some(article) => Some(article),
        None => shared.bib.find_by_citekey(id).await.map_err(internal)?,
    };
    article.map(|article| article.id).ok_or_else(|| {
        error(
            StatusCode::NOT_FOUND,
            "Article is missing or in trash; restore it before accessing attachments.",
        )
    })
}

async fn structure_response(
    shared: &BibShared,
    id: &str,
    key: Option<&str>,
    generate: bool,
) -> ApiResult {
    let id = &require_active_article(shared, id).await?;
    let fulltext = match key {
        Some(key) => shared.bib.get_attachment_fulltext(id, key).await,
        None => shared.bib.get_fulltext(id).await,
    }
    .map_err(internal)?
    .ok_or_else(|| error(StatusCode::NOT_FOUND, "PDF attachment was not found"))?;
    if fulltext.file_format != FileFormat::Pdf {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "Reading Mode requires a PDF attachment",
        ));
    }
    file_storage(shared)?;
    let structure = bib_base::zotero_extract::structured_fulltext(shared, id, key, generate)
        .await
        .map_err(internal)?
        .ok_or_else(|| {
            error(
                StatusCode::NOT_FOUND,
                "Zotero structured text has not been generated yet",
            )
        })?;
    Ok(Json(json!({ "structure": structure })))
}

#[utoipa::path(method(get), path = "/api/v1/bib/articles/{id}/fulltext/structured", tag = "bibliography-attachments",
    operation_id = "bib_bib_get_structured_fulltext",
    summary = "Get structured fulltext",
    params(("id" = String, Path, description = "id")),
    responses((status = 200, description = "Get structured fulltext", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn get_structured_fulltext(
    State(shared): State<Arc<BibShared>>,
    Path(id): Path<String>,
) -> ApiResult {
    structure_response(&shared, &id, None, false).await
}

#[utoipa::path(method(post), path = "/api/v1/bib/articles/{id}/fulltext/structured", tag = "bibliography-attachments",
    operation_id = "bib_bib_generate_structured_fulltext",
    summary = "Generate structured fulltext",
    params(("id" = String, Path, description = "id")),
    responses((status = 200, description = "Generate structured fulltext", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn generate_structured_fulltext(
    State(shared): State<Arc<BibShared>>,
    Path(id): Path<String>,
) -> ApiResult {
    structure_response(&shared, &id, None, true).await
}

#[utoipa::path(method(get), path = "/api/v1/bib/articles/{id}/attachments/{key}/fulltext/structured", tag = "bibliography-attachments",
    operation_id = "bib_bib_get_attachment_structure",
    summary = "Get attachment structure",
    params(("id" = String, Path, description = "id"), ("key" = String, Path, description = "key")),
    responses((status = 200, description = "Get attachment structure", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn get_attachment_structure(
    State(shared): State<Arc<BibShared>>,
    Path((id, key)): Path<(String, String)>,
) -> ApiResult {
    structure_response(&shared, &id, Some(&key), false).await
}

#[utoipa::path(method(post), path = "/api/v1/bib/articles/{id}/attachments/{key}/fulltext/structured", tag = "bibliography-attachments",
    operation_id = "bib_bib_generate_attachment_structure",
    summary = "Generate attachment structure",
    params(("id" = String, Path, description = "id"), ("key" = String, Path, description = "key")),
    responses((status = 200, description = "Generate attachment structure", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn generate_attachment_structure(
    State(shared): State<Arc<BibShared>>,
    Path((id, key)): Path<(String, String)>,
) -> ApiResult {
    structure_response(&shared, &id, Some(&key), true).await
}

#[utoipa::path(method(get), path = "/api/v1/bib/articles/{id}/fulltext", tag = "bibliography-attachments",
    operation_id = "bib_bib_get_fulltext",
    summary = "Get fulltext",
    params(("id" = String, Path, description = "id"), FulltextPageQuery),
    responses((status = 200, description = "Get fulltext", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn get_fulltext(
    State(shared): State<Arc<BibShared>>,
    Path(id): Path<String>,
    Query(page_query): Query<FulltextPageQuery>,
) -> ApiResult {
    let id = require_active_article(&shared, &id).await?;
    let (offset, limit) = page_query.normalized();
    let page = shared
        .bib
        .get_fulltext_page(&id, offset, limit)
        .await
        .map_err(internal)?
        .ok_or_else(|| {
            error(
                StatusCode::NOT_FOUND,
                format!("full text for {id} not found"),
            )
        })?;
    let pagination = json!({
        "offset": page.offset,
        "limit": page.limit,
        "total_chars": page.total_chars,
        "truncated": page.truncated,
        "next_offset": page.next_offset,
    });
    Ok(Json(
        json!({ "fulltext": page.fulltext, "pagination": pagination }),
    ))
}

#[utoipa::path(method(get), path = "/api/v1/bib/articles/{id}/attachments", tag = "bibliography-attachments",
    operation_id = "bib_bib_list_attachments",
    summary = "List attachments",
    params(("id" = String, Path, description = "id")),
    responses((status = 200, description = "List attachments", body = crate::bib_openapi::AttachmentListResponse, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn list_attachments(
    State(shared): State<Arc<BibShared>>,
    Path(id): Path<String>,
) -> ApiResult {
    let id = require_active_article(&shared, &id).await?;
    let attachments = shared.bib.zotero_attachments(&id).await.map_err(internal)?;
    Ok(Json(json!({ "attachments": attachments })))
}

#[derive(Default)]
struct AttachmentUpload {
    filename: Option<String>,
    content_type: Option<String>,
    title: Option<String>,
    preferred: Option<bool>,
    content: Option<axum::body::Bytes>,
}

#[utoipa::path(method(post), path = "/api/v1/bib/articles/{id}/attachments", tag = "bibliography-attachments",
    operation_id = "bib_bib_upload_attachment",
    summary = "Upload attachment",
    params(("id" = String, Path, description = "id")),
    request_body(content = crate::bib_openapi::AttachmentUpload, content_type = "multipart/form-data"),
    responses((status = 201, description = "Upload attachment", body = crate::bib_openapi::AttachmentResponse, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict"), (status = 413, description = "Upload exceeds the 256 MiB request body limit")),
)]
async fn upload_attachment(
    State(shared): State<Arc<BibShared>>,
    Path(id): Path<String>,
    mut multipart: Multipart,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<ApiError>)> {
    let article = shared
        .bib
        .get_article(&id)
        .await
        .map_err(internal)?
        .ok_or_else(|| error(StatusCode::NOT_FOUND, format!("article {id} not found")))?;
    let mut upload = AttachmentUpload::default();

    while let Some(field) = multipart.next_field().await.map_err(multipart_rejection)? {
        match field.name() {
            Some("file") => {
                upload.filename = field
                    .file_name()
                    .map(str::to_owned)
                    .or_else(|| field.content_type().map(str::to_owned));
                upload.content_type = field.content_type().map(str::to_owned);
                let bytes = field.bytes().await.map_err(multipart_rejection)?;
                if bytes.len() > MAX_UPLOAD_BYTES {
                    return Err(error(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        format!("upload exceeds {} byte limit", MAX_UPLOAD_BYTES),
                    ));
                }
                upload.content = Some(bytes);
            }
            Some("title") => {
                upload.title = Some(
                    field
                        .text()
                        .await
                        .map_err(multipart_rejection)?
                        .trim()
                        .to_owned(),
                )
                .filter(|title| !title.is_empty());
            }
            Some("preferred") => {
                let value = field.text().await.map_err(multipart_rejection)?;
                upload.preferred = Some(matches!(
                    value.trim().to_ascii_lowercase().as_str(),
                    "1" | "true" | "yes" | "on"
                ));
            }
            _ => {}
        }
    }

    let Some(content) = upload.content else {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "multipart field 'file' is required",
        ));
    };
    let filename = upload
        .filename
        .unwrap_or_else(|| "attachment.txt".to_owned());
    let extension = filename
        .rsplit_once('.')
        .map(|(_, extension)| extension)
        .unwrap_or("txt");
    let format = FileFormat::from_extension(extension);
    let content_type = match upload.content_type.map(|value| value.to_ascii_lowercase()) {
        // Browsers send a generic type for extensions they do not know;
        // the filename is a better source for those.
        Some(value) if value != "application/octet-stream" && !value.is_empty() => Some(value),
        _ => Some(guess_content_type(&filename).to_owned()),
    };
    // Opaque files (images, spreadsheets, archives, ...) can never be the
    // full text: store them as plain attachments and skip extraction.
    let opaque = matches!(format, FileFormat::Other);
    let make_preferred = !opaque && upload.preferred.unwrap_or(true);
    let previous_preferred = if make_preferred {
        shared.bib.zotero_attachment(&id).await.map_err(internal)?
    } else {
        None
    };

    let input = NewAttachment {
        article_id: article.id.clone(),
        title: upload.title,
        filename: Some(filename.clone()),
        content_type,
        file_format: format,
        link_mode: bib_base::LINK_MODE_IMPORTED_FILE,
        path: None,
        source_url: None,
        vfs_path: None,
        storage_hash: None,
        file_size: Some(content.len() as i64),
    };
    let attachment = shared
        .bib
        .create_zotero_attachment(input, make_preferred)
        .await
        .map_err(internal)?;
    let stored = match stored_attachment(&article.id, &attachment.key, &filename, &content)
        .canonicalized()
        .ok_or_else(|| {
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "stored attachment address is not a literature address",
            )
        }) {
        Ok(stored) => stored,
        Err(failure) => {
            let _ = shared
                .bib
                .delete_zotero_attachment(&id, &attachment.key)
                .await;
            return Err(failure);
        }
    };
    let virtual_path = literature_address(&stored.path)
        .expect("stored attachment address is a literature address");
    if let Err(write_error) = write_stored_file(&shared, &virtual_path, content.to_vec()).await {
        let _ = shared
            .bib
            .delete_zotero_attachment(&id, &attachment.key)
            .await;
        return Err(write_error);
    }
    let attachment = match shared
        .bib
        .set_zotero_attachment_storage(
            &id,
            &attachment.key,
            &stored.path,
            &stored.file_hash,
            content.len() as i64,
        )
        .await
    {
        Ok(Some(attachment)) => attachment,
        Ok(None) => {
            let _ = shared
                .bib
                .delete_zotero_attachment(&id, &attachment.key)
                .await;
            let _ = delete_stored_file(&shared, &virtual_path).await;
            return Err(error(
                StatusCode::NOT_FOUND,
                "attachment disappeared while storing its object",
            ));
        }
        Err(db_error) => {
            let _ = shared
                .bib
                .delete_zotero_attachment(&id, &attachment.key)
                .await;
            let _ = delete_stored_file(&shared, &virtual_path).await;
            return Err(internal(db_error));
        }
    };

    if make_preferred {
        let fulltext = FullText {
            article_id: article.id.clone(),
            attachment_key: Some(attachment.key.clone()),
            file_path: stored.path.clone(),
            file_format: format,
            text_content: None,
            source: FullTextSource::UserUpload,
            file_hash: Some(stored.file_hash.clone()),
            file_size: Some(content.len() as i64),
            uploaded_at: Some(Utc::now()),
            extract_status: Some(ExtractStatus::Pending),
            text_format: None,
            extracted_by: None,
            extract_error: None,
        };
        if let Err(db_error) = shared.bib.upsert_fulltext_pending(&fulltext).await {
            let _ = shared
                .bib
                .delete_zotero_attachment(&id, &attachment.key)
                .await;
            if let Some(previous) = previous_preferred {
                let _ = shared
                    .bib
                    .set_preferred_zotero_attachment(&id, &previous.key)
                    .await;
            }
            let _ = delete_stored_file(&shared, &virtual_path).await;
            return Err(internal(db_error));
        }
        if let Some(previous) = shared.bib.get_fulltext(&id).await.map_err(internal)? {
            delete_article_figures(&shared, &previous).await;
        }
    }
    if !opaque {
        spawn_attachment_extraction(
            shared.as_ref().clone(),
            article.id.clone(),
            attachment.key.clone(),
        );
    }

    Ok((
        StatusCode::CREATED,
        Json(json!({ "attachment": attachment })),
    ))
}

/// MIME type guessed from a file extension, used when the client did not
/// send one (native file dialogs omit it). Unknown extensions fall back to
/// a generic binary type; the stored bytes are never altered.
fn guess_content_type(filename: &str) -> &'static str {
    let extension = filename
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "pdf" => "application/pdf",
        "html" | "htm" => "text/html",
        "txt" | "md" | "markdown" | "log" | "rst" => "text/plain",
        "csv" => "text/csv",
        "tsv" | "tab" => "text/tab-separated-values",
        "json" => "application/json",
        "xml" => "application/xml",
        "yaml" | "yml" => "application/yaml",
        "toml" => "application/toml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "tif" | "tiff" => "image/tiff",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "xls" => "application/vnd.ms-excel",
        "ods" => "application/vnd.oasis.opendocument.spreadsheet",
        "parquet" => "application/vnd.apache.parquet",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "doc" => "application/msword",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "odt" => "application/vnd.oasis.opendocument.text",
        "zip" => "application/zip",
        "tar" => "application/x-tar",
        "7z" => "application/x-7z-compressed",
        "rar" => "application/vnd.rar",
        "gz" => "application/gzip",
        "m4a" => "audio/mp4",
        "mov" => "video/quicktime",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "mp4" => "video/mp4",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        _ => "application/octet-stream",
    }
}

/// `Content-Disposition` for a download, per RFC 6266: an ASCII-only
/// `filename=` fallback plus a percent-encoded UTF-8 `filename*=`.
///
/// A header value must be visible ASCII, so the original name cannot be
/// interpolated raw: a non-ASCII file name used to fail to parse here and
/// take the whole download down with it.
fn attachment_disposition(filename: &str) -> header::HeaderValue {
    let fallback: String = filename
        .chars()
        .map(|c| {
            if matches!(c, '"' | '\\') || (!c.is_ascii_graphic() && c != ' ') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let mut encoded = String::with_capacity(filename.len());
    for &byte in filename.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(byte));
        } else {
            use std::fmt::Write as _;
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    // Assembled from filtered ASCII and hex escapes only; parsing cannot fail.
    format!("attachment; filename=\"{fallback}\"; filename*=UTF-8''{encoded}")
        .parse()
        .expect("content disposition is ASCII")
}

#[utoipa::path(method(get), path = "/api/v1/bib/articles/{id}/attachments/{key}", tag = "bibliography-attachments",
    operation_id = "bib_bib_get_attachment",
    summary = "Get attachment",
    params(("id" = String, Path, description = "id"), ("key" = String, Path, description = "key")),
    responses((status = 200, description = "Get attachment", body = crate::bib_openapi::AttachmentResponse, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn get_attachment(
    State(shared): State<Arc<BibShared>>,
    Path((id, key)): Path<(String, String)>,
) -> ApiResult {
    let id = require_active_article(&shared, &id).await?;
    let attachment = shared
        .bib
        .zotero_attachment_by_key(&id, &key)
        .await
        .map_err(internal)?
        .ok_or_else(|| error(StatusCode::NOT_FOUND, format!("attachment {key} not found")))?;
    Ok(Json(json!({ "attachment": attachment })))
}

#[derive(Default, Deserialize, utoipa::IntoParams)]
struct AttachmentDownloadQuery {
    expected_hash: Option<String>,
}
#[utoipa::path(method(get, head), path = "/api/v1/bib/articles/{id}/attachments/{key}/raw", tag = "bibliography-attachments",
    operation_id = "bib_bib_download_attachment",
    summary = "Download attachment (binary file; supports HTTP Range where applicable)",
    params(("id" = String, Path, description = "id"), ("key" = String, Path, description = "key"), ("Range" = Option<String>, Header), AttachmentDownloadQuery),
    responses((status = 206, description = "Requested byte range"), (status = 416, description = "Invalid byte range"), (status = 200, description = "Download attachment (binary file; supports HTTP Range where applicable)", body = String, content_type = "application/octet-stream"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn download_attachment(
    State(shared): State<Arc<BibShared>>,
    Path((id, key)): Path<(String, String)>,
    Query(query): Query<AttachmentDownloadQuery>,
    method: Method,
    headers: HeaderMap,
) -> Result<Response, (StatusCode, Json<ApiError>)> {
    let id = require_active_article(&shared, &id).await?;
    if let Some(ft) = shared
        .bib
        .get_attachment_fulltext(&id, &key)
        .await
        .map_err(internal)?
    {
        bib_base::managed_fulltext::materialize_legacy(&shared, ft)
            .await
            .map_err(internal)?;
    }
    let attachment = shared
        .bib
        .zotero_attachment_by_key(&id, &key)
        .await
        .map_err(internal)?
        .ok_or_else(|| error(StatusCode::NOT_FOUND, "attachment disappeared"))?;
    if query
        .expected_hash
        .as_ref()
        .is_some_and(|expected| attachment.storage_hash.as_ref() != Some(expected))
    {
        return Err(error(
            StatusCode::CONFLICT,
            "attachment content changed; refresh search results",
        ));
    }
    let virtual_path = literature_address(
        attachment
            .vfs_path
            .as_deref()
            .ok_or_else(|| error(StatusCode::NOT_FOUND, "attachment has no VFS object"))?,
    )
    .ok_or_else(|| error(StatusCode::NOT_FOUND, "invalid attachment VFS URI"))?;
    let storage = file_storage(&shared)?;
    let size = storage
        .content_length(&virtual_path)
        .await
        .map_err(storage_error)?;
    let requested = parse_range_header(&headers, size)?;
    let (start, end) = requested.map_or((0, size), |(start, end)| (start, end + 1));
    let body = if method == Method::HEAD || start == end {
        axum::body::Body::empty()
    } else {
        let stream = storage
            .read_stream(&virtual_path, start..end)
            .await
            .map_err(storage_error)?;
        axum::body::Body::from_stream(stream)
    };
    let filename = attachment.original_filename.clone().unwrap_or(key);
    let content_type = attachment
        .content_type
        .clone()
        .filter(|value| !value.is_empty() && value != "application/octet-stream")
        .unwrap_or_else(|| guess_content_type(&filename).to_owned());

    let mut response = Response::new(body);
    let response_headers = response.headers_mut();
    response_headers.insert(
        header::CONTENT_TYPE,
        content_type.parse().expect("valid content type"),
    );
    response_headers.insert(
        header::CONTENT_DISPOSITION,
        attachment_disposition(&filename),
    );
    response_headers.insert(
        header::CONTENT_LENGTH,
        (end - start).to_string().parse().expect("valid length"),
    );
    response_headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        "nosniff".parse().expect("valid header"),
    );
    response_headers.insert(
        header::CACHE_CONTROL,
        "private, no-store".parse().expect("valid header"),
    );
    response_headers.insert(
        header::ACCEPT_RANGES,
        header::HeaderValue::from_static("bytes"),
    );
    if let Some(hash) = attachment.storage_hash {
        response_headers.insert(
            header::ETAG,
            format!("\"{hash}\"").parse().map_err(internal)?,
        );
    }
    if let Some((start, end)) = requested {
        response_headers.insert(
            header::CONTENT_RANGE,
            format!("bytes {start}-{end}/{size}")
                .parse()
                .expect("valid content range"),
        );
        *response.status_mut() = StatusCode::PARTIAL_CONTENT;
    }
    Ok(response)
}

#[utoipa::path(method(put), path = "/api/v1/bib/articles/{id}/attachments/{key}/preferred", tag = "bibliography-attachments",
    operation_id = "bib_bib_set_preferred_attachment",
    summary = "Set preferred attachment",
    params(("id" = String, Path, description = "id"), ("key" = String, Path, description = "key")),
    responses((status = 200, description = "Set preferred attachment", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn set_preferred_attachment(
    State(shared): State<Arc<BibShared>>,
    Path((id, key)): Path<(String, String)>,
) -> ApiResult {
    let id = require_active_article(&shared, &id).await?;
    let attachment = shared
        .bib
        .zotero_attachment_by_key(&id, &key)
        .await
        .map_err(internal)?
        .ok_or_else(|| error(StatusCode::NOT_FOUND, format!("attachment {key} not found")))?;
    let virtual_path = literature_address(
        attachment
            .vfs_path
            .as_deref()
            .ok_or_else(|| error(StatusCode::BAD_REQUEST, "attachment has no VFS object"))?,
    )
    .ok_or_else(|| error(StatusCode::BAD_REQUEST, "invalid attachment VFS URI"))?;
    let _ = virtual_path;
    let format = FileFormat::from_extension(
        attachment
            .original_filename
            .as_deref()
            .and_then(|filename| filename.rsplit_once('.'))
            .map(|(_, extension)| extension)
            .unwrap_or("txt"),
    );
    if !format.is_document() {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "only PDF, HTML and text attachments can be the full text",
        ));
    }
    if !shared
        .bib
        .set_preferred_zotero_attachment(&id, &key)
        .await
        .map_err(internal)?
    {
        return Err(error(
            StatusCode::NOT_FOUND,
            format!("attachment {key} not found"),
        ));
    }
    let fulltext = FullText {
        article_id: id.clone(),
        attachment_key: Some(key.clone()),
        file_path: attachment.vfs_path.clone().expect("checked above"),
        file_format: format,
        text_content: None,
        source: FullTextSource::UserUpload,
        file_hash: attachment.storage_hash.clone(),
        file_size: attachment.file_size,
        uploaded_at: Some(Utc::now()),
        extract_status: Some(ExtractStatus::Pending),
        text_format: None,
        extracted_by: None,
        extract_error: None,
    };
    shared
        .bib
        .upsert_fulltext_pending(&fulltext)
        .await
        .map_err(internal)?;
    if let Some(previous) = shared.bib.get_fulltext(&id).await.map_err(internal)? {
        delete_article_figures(&shared, &previous).await;
    }
    spawn_attachment_extraction(shared.as_ref().clone(), id.clone(), key.clone());
    Ok(Json(json!({ "attachment": attachment })))
}

#[utoipa::path(method(delete), path = "/api/v1/bib/articles/{id}/attachments/{key}", tag = "bibliography-attachments",
    operation_id = "bib_bib_delete_attachment_by_key",
    summary = "Delete attachment by key",
    params(("id" = String, Path, description = "id"), ("key" = String, Path, description = "key")),
    responses((status = 200, description = "Delete attachment by key", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn delete_attachment_by_key(
    State(shared): State<Arc<BibShared>>,
    Path((id, key)): Path<(String, String)>,
) -> ApiResult {
    let id = require_active_article(&shared, &id).await?;
    let existing_fulltext = shared
        .bib
        .get_attachment_fulltext(&id, &key)
        .await
        .map_err(internal)?;
    let deleted = shared
        .bib
        .delete_zotero_attachment(&id, &key)
        .await
        .map_err(internal)?
        .ok_or_else(|| error(StatusCode::NOT_FOUND, format!("attachment {key} not found")))?;

    if deleted.was_preferred {
        let legacy = shared.bib.get_fulltext(&id).await.map_err(internal)?;
        shared.bib.delete_fulltext(&id).await.map_err(internal)?;
        if let Some(legacy) = legacy {
            delete_article_figures(&shared, &legacy).await;
        }
    }
    if let Some(existing) = existing_fulltext {
        delete_attachment_figures(&shared, &id, &key, &existing).await;
    }
    if let Some(path) = deleted
        .attachment
        .vfs_path
        .as_deref()
        .and_then(literature_address)
    {
        if let Err(cleanup_error) = delete_stored_file(&shared, &path).await {
            tracing::warn!(
                path = %path,
                error = %cleanup_error.1.error,
                "attachment database row was removed but its object remains"
            );
        }
    }
    Ok(Json(json!({
        "deleted": true,
        "attachment": deleted.attachment,
        "was_preferred": deleted.was_preferred,
    })))
}

#[utoipa::path(method(get), path = "/api/v1/bib/articles/{id}/attachments/{key}/fulltext", tag = "bibliography-attachments",
    operation_id = "bib_bib_get_attachment_fulltext",
    summary = "Get attachment fulltext",
    params(("id" = String, Path, description = "id"), ("key" = String, Path, description = "key"), FulltextPageQuery),
    responses((status = 200, description = "Get attachment fulltext", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn get_attachment_fulltext(
    State(shared): State<Arc<BibShared>>,
    Path((id, key)): Path<(String, String)>,
    Query(page_query): Query<FulltextPageQuery>,
) -> ApiResult {
    let id = require_active_article(&shared, &id).await?;
    let (offset, limit) = page_query.normalized();
    let fulltext = shared
        .bib
        .get_attachment_fulltext(&id, &key)
        .await
        .map_err(internal)?
        .ok_or_else(|| error(StatusCode::NOT_FOUND, format!("attachment {key} not found")))?;
    let total_chars = fulltext
        .text_content
        .as_deref()
        .map_or(0, |content| content.chars().count());
    let text = fulltext
        .text_content
        .as_deref()
        .map(|content| content.chars().skip(offset).take(limit).collect::<String>());
    let returned = text.as_deref().map_or(0, |content| content.chars().count());
    let next_offset = (offset + returned < total_chars).then_some(offset + returned);
    let mut fulltext = fulltext;
    fulltext.text_content = text;
    let pagination = json!({
        "offset": offset,
        "limit": limit,
        "total_chars": total_chars,
        "truncated": next_offset.is_some(),
        "next_offset": next_offset,
    });
    Ok(Json(
        json!({ "fulltext": fulltext, "pagination": pagination }),
    ))
}

#[utoipa::path(method(post), path = "/api/v1/bib/articles/{id}/attachments/{key}/fulltext/reextract", tag = "bibliography-attachments",
    operation_id = "bib_bib_reextract_attachment_fulltext",
    summary = "Reextract attachment fulltext",
    params(("id" = String, Path, description = "id"), ("key" = String, Path, description = "key")),
    responses((status = 200, description = "Reextract attachment fulltext", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn reextract_attachment_fulltext(
    State(shared): State<Arc<BibShared>>,
    Path((id, key)): Path<(String, String)>,
) -> ApiResult {
    let id = require_active_article(&shared, &id).await?;
    let attachment = shared
        .bib
        .zotero_attachment_by_key(&id, &key)
        .await
        .map_err(internal)?
        .ok_or_else(|| error(StatusCode::NOT_FOUND, format!("attachment {key} not found")))?;
    if literature_address(attachment.vfs_path.as_deref().unwrap_or_default()).is_none() {
        return Err(error(
            StatusCode::BAD_REQUEST,
            format!("attachment {key} has no VFS-stored original"),
        ));
    }
    let existing = shared
        .bib
        .get_attachment_fulltext(&id, &key)
        .await
        .map_err(internal)?;
    if let Some(existing) = existing {
        delete_attachment_figures(&shared, &id, &key, &existing).await;
    }
    shared
        .bib
        .restart_attachment_extraction(&key)
        .await
        .map_err(internal)?
        .ok_or_else(|| {
            error(
                StatusCode::NOT_FOUND,
                format!("full text for {key} not found"),
            )
        })?;
    spawn_attachment_extraction(shared.as_ref().clone(), id.clone(), key.clone());
    let fulltext = shared
        .bib
        .get_attachment_fulltext(&id, &key)
        .await
        .map_err(internal)?;
    Ok(Json(json!({ "fulltext": fulltext })))
}

#[utoipa::path(method(post), path = "/api/v1/bib/articles/{id}/fulltext", tag = "bibliography-attachments",
    operation_id = "bib_bib_upload_fulltext",
    summary = "Upload fulltext",
    params(("id" = String, Path, description = "id")),
    request_body(content = crate::bib_openapi::FulltextUpload, content_type = "multipart/form-data"),
    responses((status = 200, description = "Upload fulltext", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict"), (status = 413, description = "Upload exceeds the 256 MiB request body limit")),
)]
async fn upload_fulltext(
    State(shared): State<Arc<BibShared>>,
    Path(id): Path<String>,
    mut multipart: Multipart,
) -> ApiResult {
    let article = shared
        .bib
        .get_article(&id)
        .await
        .map_err(internal)?
        .ok_or_else(|| error(StatusCode::NOT_FOUND, format!("article {id} not found")))?;

    let mut filename = None;
    let mut content = None;
    while let Some(field) = multipart.next_field().await.map_err(multipart_rejection)? {
        if field.name() != Some("file") {
            continue;
        }
        filename = field
            .file_name()
            .map(str::to_owned)
            .or_else(|| field.content_type().map(str::to_owned));
        let bytes = field.bytes().await.map_err(|multipart_error| {
            error(StatusCode::BAD_REQUEST, multipart_error.to_string())
        })?;
        if bytes.len() > MAX_UPLOAD_BYTES {
            return Err(error(
                StatusCode::PAYLOAD_TOO_LARGE,
                format!("upload exceeds {} byte limit", MAX_UPLOAD_BYTES),
            ));
        }
        content = Some(bytes);
        break;
    }

    let Some(content) = content else {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "multipart field 'file' is required",
        ));
    };
    let filename = filename.unwrap_or_else(|| "upload.txt".to_owned());
    let extension = filename
        .rsplit_once('.')
        .map(|(_, extension)| extension)
        .unwrap_or("txt");
    let format = FileFormat::from_extension(extension);
    if !format.is_document() {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "only PDF, HTML and text files can be uploaded as the full text; upload other files as attachments",
        ));
    }

    let stored = stored_fulltext(&article.id, &filename, &content)
        .canonicalized()
        .ok_or_else(|| {
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "stored file address is not a literature address",
            )
        })?;
    let path =
        literature_address(&stored.path).expect("stored fulltext address is a literature address");
    write_stored_file(&shared, &path, content.to_vec()).await?;
    let fulltext = FullText {
        article_id: article.id.clone(),
        attachment_key: None,
        file_path: stored.path,
        file_format: format,
        text_content: None,
        source: FullTextSource::UserUpload,
        file_hash: Some(stored.file_hash),
        file_size: Some(content.len() as i64),
        uploaded_at: Some(Utc::now()),
        // Text extraction happens in the background (spawn_extraction
        // below); the upload response returns immediately with a pending
        // status and clients poll until done/failed.
        extract_status: Some(ExtractStatus::Pending),
        text_format: None,
        extracted_by: None,
        extract_error: None,
    };
    let previous = shared
        .bib
        .get_fulltext(&article.id)
        .await
        .map_err(internal)?;
    if let Err(db_error) = shared.bib.upsert_fulltext_pending(&fulltext).await {
        if previous.as_ref().map(|old| old.file_path.clone()) != Some(fulltext.file_path.clone()) {
            if let Err(cleanup_error) = delete_stored_file(&shared, &path).await {
                tracing::warn!(
                    path = %path,
                    error = %cleanup_error.1.error,
                    "failed to remove new full-text object after database rejection"
                );
            }
        }
        return Err(internal(db_error));
    }
    if let Some(previous) = previous {
        if previous.file_path != fulltext.file_path {
            if let Some(path) = literature_address(&previous.file_path) {
                if let Err(cleanup_error) = delete_stored_file(&shared, &path).await {
                    tracing::warn!(
                        path = %path,
                        error = %cleanup_error.1.error,
                        "old full-text object remains after successful database update"
                    );
                }
            }
        }
        // The row just reset to pending, so the old markdown (and any
        // figures only it referenced) is gone regardless of whether the
        // re-extraction succeeds.
        delete_article_figures(&shared, &previous).await;
    }
    // Content-addressed paths guarantee the queued task reads the object
    // just written, even though this handler returns immediately.
    if let Some(preferred) = shared
        .bib
        .zotero_attachment(&article.id)
        .await
        .map_err(internal)?
    {
        spawn_attachment_extraction(shared.as_ref().clone(), article.id.clone(), preferred.key);
    }
    let fulltext = shared
        .bib
        .get_fulltext(&article.id)
        .await
        .map_err(internal)?
        .unwrap_or(fulltext);
    Ok(Json(json!({ "fulltext": fulltext })))
}

/// Queue a re-extraction of an already-stored full text.
///
/// Only VFS-stored originals can be re-read; inline-text sources (e.g.
/// Europe PMC paths) must be re-uploaded instead. The row resets to
/// `pending`, a background task claims it, and the response carries the
/// reset row so clients can poll for the terminal state.
#[utoipa::path(method(post), path = "/api/v1/bib/articles/{id}/fulltext/reextract", tag = "bibliography-attachments",
    operation_id = "bib_bib_reextract_fulltext",
    summary = "Reextract fulltext",
    params(("id" = String, Path, description = "id")),
    responses((status = 200, description = "Reextract fulltext", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn reextract_fulltext(
    State(shared): State<Arc<BibShared>>,
    Path(id): Path<String>,
) -> ApiResult {
    let id = require_active_article(&shared, &id).await?;
    let existing = shared
        .bib
        .get_fulltext(&id)
        .await
        .map_err(internal)?
        .ok_or_else(|| {
            error(
                StatusCode::NOT_FOUND,
                format!("full text for {id} not found"),
            )
        })?;
    if literature_address(&existing.file_path).is_none() {
        return Err(error(
            StatusCode::BAD_REQUEST,
            format!(
                "original file is not VFS-stored ({}); re-upload the file to re-extract",
                existing.file_path
            ),
        ));
    }
    // The restart below clears the old markdown from the row, so this is
    // the last point where the figures it referenced are identifiable.
    let preferred = shared.bib.zotero_attachment(&id).await.map_err(internal)?;
    let Some(preferred) = preferred else {
        return Err(error(
            StatusCode::NOT_FOUND,
            format!("full text for {id} not found"),
        ));
    };
    delete_attachment_figures(&shared, &id, &preferred.key, &existing).await;
    if shared
        .bib
        .restart_attachment_extraction(&preferred.key)
        .await
        .map_err(internal)?
        .is_none()
    {
        return Err(error(
            StatusCode::NOT_FOUND,
            format!("full text for {id} not found"),
        ));
    }
    spawn_attachment_extraction(shared.as_ref().clone(), id.clone(), preferred.key.clone());
    let fulltext = shared.bib.get_fulltext(&id).await.map_err(internal)?;
    Ok(Json(json!({ "fulltext": fulltext })))
}

#[utoipa::path(method(get, head), path = "/api/v1/bib/articles/{id}/fulltext/raw", tag = "bibliography-attachments",
    operation_id = "bib_bib_download_fulltext",
    summary = "Download fulltext (binary file; supports HTTP Range where applicable)",
    params(("Range" = Option<String>, Header), ("If-Range" = Option<String>, Header), ("id" = String, Path, description = "id")),
    responses((status = 206, description = "Requested byte range", body = String, content_type = "application/octet-stream"), (status = 416, description = "Invalid byte range"), (status = 200, description = "Download fulltext (binary file; supports HTTP Range where applicable)", body = String, content_type = "application/octet-stream"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn download_fulltext(
    State(shared): State<Arc<BibShared>>,
    Path(id): Path<String>,
    method: Method,
    headers: HeaderMap,
) -> Result<Response, (StatusCode, Json<ApiError>)> {
    let id = require_active_article(&shared, &id).await?;
    let fulltext = shared
        .bib
        .get_fulltext(&id)
        .await
        .map_err(internal)?
        .ok_or_else(|| {
            error(
                StatusCode::NOT_FOUND,
                format!("full text for {id} not found"),
            )
        })?;
    let fulltext = bib_base::managed_fulltext::materialize_legacy(&shared, fulltext)
        .await
        .map_err(internal)?;
    let path = literature_address(&fulltext.file_path).ok_or_else(|| {
        error(
            StatusCode::NOT_FOUND,
            "original file is not stored in the VFS",
        )
    })?;
    let size = shared
        .file_storage
        .as_ref()
        .ok_or_else(|| {
            error(
                StatusCode::SERVICE_UNAVAILABLE,
                "bibliography VFS storage is not configured",
            )
        })?
        .content_length(&path)
        .await
        .map_err(storage_error)?;

    let etag = fulltext
        .file_hash
        .as_deref()
        .map(|hash| format!("\"{hash}\""));
    let if_range_matches = headers
        .get(header::IF_RANGE)
        .is_none_or(|value| etag.as_deref().is_some_and(|etag| value == etag));
    let requested = if if_range_matches {
        parse_range_header(&headers, size)?
    } else {
        None
    };
    let partial = requested.is_some();
    let (status, start, end) = match requested {
        Some((start, end)) => (StatusCode::PARTIAL_CONTENT, start, end),
        None => (StatusCode::OK, 0, size),
    };

    let filename = path.rsplit('/').next().unwrap_or("fulltext");
    let content_type = match fulltext.file_format {
        FileFormat::Pdf => "application/pdf",
        FileFormat::Html => "application/octet-stream",
        FileFormat::Txt => "text/plain; charset=utf-8",
        FileFormat::Other => "application/octet-stream",
    };
    let body = if method == Method::HEAD {
        axum::body::Body::empty()
    } else {
        let storage = shared.file_storage.clone().ok_or_else(|| {
            error(
                StatusCode::SERVICE_UNAVAILABLE,
                "bibliography VFS storage is not configured",
            )
        })?;
        let storage_end = if partial { end + 1 } else { end };
        let stream = storage
            .read_stream(&path, start..storage_end)
            .await
            .map_err(storage_error)?;
        axum::body::Body::from_stream(stream)
    };
    let mut response = Response::new(body);
    let response_headers = response.headers_mut();
    response_headers.insert(
        header::CONTENT_TYPE,
        content_type.parse().expect("valid content type"),
    );
    response_headers.insert(
        header::CONTENT_DISPOSITION,
        attachment_disposition(filename),
    );
    response_headers.insert(
        header::ACCEPT_RANGES,
        "bytes".parse().expect("static header"),
    );
    response_headers.insert(
        header::CONTENT_LENGTH,
        (end - start).to_string().parse().expect("valid length"),
    );
    if let Some(etag) = etag {
        response_headers.insert(header::ETAG, etag.parse().expect("quoted hash"));
    }
    if status == StatusCode::PARTIAL_CONTENT {
        response_headers.insert(
            header::CONTENT_RANGE,
            format!("bytes {start}-{end}/{size}")
                .parse()
                .expect("valid content range"),
        );
    }
    response_headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        "nosniff".parse().expect("static header"),
    );
    response_headers.insert(
        header::CACHE_CONTROL,
        "private, no-store".parse().expect("static header"),
    );
    *response.status_mut() = status;
    Ok(response)
}

/// Serve one figure image extracted alongside the markdown full text.
///
/// Figures are small (bounded at extraction time), so unlike the raw-file
/// route there is no Range support — the whole object streams inline for
/// `<img>` rendering.
#[utoipa::path(method(get), path = "/api/v1/bib/articles/{id}/fulltext/images/{name}", tag = "bibliography-attachments",
    operation_id = "bib_bib_download_figure",
    summary = "Download figure (binary file; supports HTTP Range where applicable)",
    params(("id" = String, Path, description = "id"), ("name" = String, Path, description = "name")),
    responses((status = 200, description = "Download figure (binary file; supports HTTP Range where applicable)", body = String, content_type = "application/octet-stream"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn download_figure(
    State(shared): State<Arc<BibShared>>,
    Path((id, name)): Path<(String, String)>,
) -> Result<Response, (StatusCode, Json<ApiError>)> {
    let id = require_active_article(&shared, &id).await?;
    let fulltext = shared.bib.get_fulltext(&id).await.map_err(internal)?;
    if fulltext.is_none() {
        return Err(error(
            StatusCode::NOT_FOUND,
            format!("full text for {id} not found"),
        ));
    }
    let name = sanitize_figure_name(&name).ok_or_else(|| {
        error(
            StatusCode::BAD_REQUEST,
            "figure name must be a plain file name ([A-Za-z0-9._-], no leading dot)",
        )
    })?;
    let content_type = match name
        .rsplit('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => {
            return Err(error(
                StatusCode::NOT_FOUND,
                format!("figure {name} has an unsupported file type"),
            ));
        }
    };
    let storage = file_storage(&shared)?;
    let object = match fulltext
        .as_ref()
        .and_then(|fulltext| fulltext.attachment_key.as_deref())
    {
        Some(key) => attachment_figure_object_path(&id, key, &name),
        None => figure_object_path(&id, &name),
    };
    let path = literature_address(&object).expect("figure path is a literature address");
    let length = storage.content_length(&path).await.map_err(|failure| {
        if failure.is_not_found() {
            error(
                StatusCode::NOT_FOUND,
                format!("figure {name} not found for this article"),
            )
        } else {
            storage_error(failure)
        }
    })?;
    // read_range's read lock releases when the call returns, unlike
    // read_stream whose guard lives as long as the response body — figures
    // are capped at extraction time, so buffering them avoids an abandoned
    // download pinning the object against later writers.
    let bytes = storage
        .read_range(&path, 0..length)
        .await
        .map_err(storage_error)?;
    let mut response = Response::new(axum::body::Body::from(bytes.to_vec()));
    let response_headers = response.headers_mut();
    response_headers.insert(
        header::CONTENT_TYPE,
        content_type.parse().expect("valid content type"),
    );
    response_headers.insert(
        header::CONTENT_DISPOSITION,
        format!("inline; filename=\"{name}\"")
            .parse()
            .expect("valid filename"),
    );
    response_headers.insert(
        header::CONTENT_LENGTH,
        length.to_string().parse().expect("valid length"),
    );
    response_headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        "nosniff".parse().expect("static header"),
    );
    response_headers.insert(
        header::CACHE_CONTROL,
        "private, no-store".parse().expect("static header"),
    );
    Ok(response)
}

#[utoipa::path(method(delete), path = "/api/v1/bib/articles/{id}/fulltext", tag = "bibliography-attachments",
    operation_id = "bib_bib_delete_fulltext",
    summary = "Delete fulltext",
    params(("id" = String, Path, description = "id")),
    responses((status = 200, description = "Delete fulltext", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn delete_fulltext(
    State(shared): State<Arc<BibShared>>,
    Path(id): Path<String>,
) -> ApiResult {
    let id = require_active_article(&shared, &id).await?;
    let existing = shared.bib.get_fulltext(&id).await.map_err(internal)?;
    shared.bib.delete_fulltext(&id).await.map_err(internal)?;
    if let Some(existing) = existing {
        if let Some(path) = literature_address(&existing.file_path) {
            if let Err(cleanup_error) = delete_stored_file(&shared, &path).await {
                tracing::warn!(
                    path = %path,
                    error = %cleanup_error.1.error,
                    "full-text database row was removed but its original file remains"
                );
            }
        }
        delete_article_figures(&shared, &existing).await;
    }
    Ok(Json(json!({ "deleted": true, "id": id })))
}

#[utoipa::path(method(get), path = "/api/v1/bib/articles/{id}/annotations", tag = "bibliography-annotations",
    operation_id = "bib_bib_list_annotations",
    summary = "List annotations",
    params(("id" = String, Path, description = "id")),
    responses((status = 200, description = "List annotations", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn list_annotations(
    State(shared): State<Arc<BibShared>>,
    Path(id): Path<String>,
) -> ApiResult {
    let id = require_active_article(&shared, &id).await?;
    let annotations = shared
        .bib
        .list_annotations(&id, None)
        .await
        .map_err(internal)?;
    Ok(Json(json!({ "annotations": annotations })))
}

#[derive(Deserialize, utoipa::ToSchema)]
struct AddAnnotationRequest {
    content: String,
    kind: Option<String>,
    page: Option<u32>,
    color: Option<String>,
    rects: Option<Vec<AnnotationRect>>,
    attachment_key: Option<String>,
}

#[utoipa::path(method(post), path = "/api/v1/bib/articles/{id}/annotations", tag = "bibliography-annotations",
    operation_id = "bib_bib_add_annotation",
    summary = "Add annotation",
    params(("id" = String, Path, description = "id")),
    request_body = AddAnnotationRequest,
    responses((status = 201, description = "Add annotation", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn add_annotation(
    State(shared): State<Arc<BibShared>>,
    Path(id): Path<String>,
    Json(input): Json<AddAnnotationRequest>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<ApiError>)> {
    let id = require_active_article(&shared, &id).await?;
    if input.content.trim().is_empty() {
        return Err(error(StatusCode::BAD_REQUEST, "content is required"));
    }
    let kind = match input.kind.as_deref().map(str::to_ascii_lowercase) {
        Some(ref kind) if kind == "highlight" => AnnotationKind::Highlight,
        _ => AnnotationKind::Comment,
    };
    let annotation = shared
        .bib
        .add_annotation(
            &id,
            kind,
            input.content.trim(),
            input.page,
            input.color,
            input.rects,
            input.attachment_key.as_deref(),
        )
        .await
        .map_err(internal)?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "annotation": annotation })),
    ))
}

#[utoipa::path(method(patch), path = "/api/v1/bib/annotations/{id}", tag = "bibliography-annotations",
    operation_id = "bib_bib_update_annotation",
    summary = "Update annotation",
    params(("id" = String, Path, description = "id")),
    request_body = bib_types::AnnotationUpdate,
    responses((status = 200, description = "Update annotation", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn update_annotation(
    State(shared): State<Arc<BibShared>>,
    Path(id): Path<String>,
    Json(patch): Json<bib_types::AnnotationUpdate>,
) -> ApiResult {
    if patch.comment.is_none() && patch.tags.is_none() && patch.color.is_none() {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "No annotation changes were provided",
        ));
    }
    if patch
        .comment
        .as_ref()
        .is_some_and(|comment| comment.chars().count() > 20_000)
        || patch.tags.as_ref().is_some_and(|tags| {
            tags.len() > 50
                || tags
                    .iter()
                    .any(|tag| tag.trim().is_empty() || tag.chars().count() > 80)
        })
    {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "Annotation comment or tags exceed their limits",
        ));
    }
    if let Some(color) = patch.color.as_deref() {
        let hex = color.strip_prefix('#').is_some_and(|hex| {
            matches!(hex.len(), 3 | 6 | 8) && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
        });
        if !hex
            && ![
                "yellow", "red", "green", "blue", "purple", "magenta", "orange", "gray",
            ]
            .contains(&color)
        {
            return Err(error(StatusCode::BAD_REQUEST, "Invalid annotation color"));
        }
    }
    let annotation = shared
        .bib
        .update_annotation(&id, patch)
        .await
        .map_err(internal)?
        .ok_or_else(|| error(StatusCode::NOT_FOUND, "Annotation not found"))?;
    Ok(Json(json!({ "annotation": annotation })))
}

#[utoipa::path(method(delete), path = "/api/v1/bib/annotations/{id}", tag = "bibliography-annotations",
    operation_id = "bib_bib_delete_annotation",
    summary = "Delete annotation",
    params(("id" = String, Path, description = "id")),
    responses((status = 200, description = "Delete annotation", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn delete_annotation(
    State(shared): State<Arc<BibShared>>,
    Path(id): Path<String>,
) -> ApiResult {
    shared.bib.delete_annotation(&id).await.map_err(internal)?;
    Ok(Json(json!({ "deleted": true, "id": id })))
}

#[utoipa::path(method(get), path = "/api/v1/bib/articles/{id}/attachments/{key}/annotations", tag = "bibliography-attachments",
    operation_id = "bib_bib_list_attachment_annotations",
    summary = "List attachment annotations",
    params(("id" = String, Path, description = "id"), ("key" = String, Path, description = "key")),
    responses((status = 200, description = "List attachment annotations", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn list_attachment_annotations(
    State(shared): State<Arc<BibShared>>,
    Path((id, key)): Path<(String, String)>,
) -> ApiResult {
    let id = require_active_article(&shared, &id).await?;
    shared
        .bib
        .zotero_attachment_by_key(&id, &key)
        .await
        .map_err(internal)?
        .ok_or_else(|| error(StatusCode::NOT_FOUND, format!("attachment {key} not found")))?;
    let annotations = shared
        .bib
        .list_annotations(&id, Some(&key))
        .await
        .map_err(internal)?;
    Ok(Json(json!({ "annotations": annotations })))
}

#[utoipa::path(method(post), path = "/api/v1/bib/articles/{id}/attachments/{key}/annotations", tag = "bibliography-attachments",
    operation_id = "bib_bib_add_attachment_annotation",
    summary = "Add attachment annotation",
    params(("id" = String, Path, description = "id"), ("key" = String, Path, description = "key")),
    request_body = AddAnnotationRequest,
    responses((status = 201, description = "Add attachment annotation", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn add_attachment_annotation(
    State(shared): State<Arc<BibShared>>,
    Path((id, key)): Path<(String, String)>,
    Json(input): Json<AddAnnotationRequest>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<ApiError>)> {
    let id = require_active_article(&shared, &id).await?;
    shared
        .bib
        .zotero_attachment_by_key(&id, &key)
        .await
        .map_err(internal)?
        .ok_or_else(|| error(StatusCode::NOT_FOUND, format!("attachment {key} not found")))?;
    if input.content.trim().is_empty() {
        return Err(error(StatusCode::BAD_REQUEST, "content is required"));
    }
    let kind = match input.kind.as_deref().map(str::to_ascii_lowercase) {
        Some(ref kind) if kind == "highlight" => AnnotationKind::Highlight,
        _ => AnnotationKind::Comment,
    };
    let annotation = shared
        .bib
        .add_annotation(
            &id,
            kind,
            input.content.trim(),
            input.page,
            input.color,
            input.rects,
            Some(&key),
        )
        .await
        .map_err(internal)?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "annotation": annotation })),
    ))
}

fn collection_error(e: bib_base::error::Error) -> (StatusCode, Json<ApiError>) {
    use bib_base::error::Error;
    let status = match &e {
        Error::NotFound(_) => StatusCode::NOT_FOUND,
        Error::InvalidCollection(_) | Error::InvalidSearchQuery(_) => StatusCode::BAD_REQUEST,
        Error::CollectionConflict(_) => StatusCode::CONFLICT,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    error(status, e.to_string())
}

fn bool_param(
    params: &HashMap<String, String>,
    key: &str,
) -> Result<bool, (StatusCode, Json<ApiError>)> {
    match params.get(key).map(String::as_str) {
        None | Some("false") | Some("0") => Ok(false),
        Some("true") | Some("1") => Ok(true),
        _ => Err(error(
            StatusCode::BAD_REQUEST,
            format!("{key} must be a boolean"),
        )),
    }
}

#[utoipa::path(method(get), path = "/api/v1/bib/collections", tag = "bibliography-collections",
    operation_id = "bib_bib_list_collections",
    summary = "List collections",
    params(("include_deleted" = Option<bool>, Query), ("view" = Option<String>, Query)),
    responses((status = 200, description = "List collections", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn list_collections(
    State(shared): State<Arc<BibShared>>,
    Query(params): Query<HashMap<String, String>>,
) -> ApiResult {
    let include_deleted = bool_param(&params, "include_deleted")?;
    if params.get("view").is_some_and(|s| s == "summary") {
        let collections = shared
            .bib
            .list_collection_summaries(include_deleted)
            .await
            .map_err(collection_error)?;
        return Ok(Json(json!({"collections":collections})));
    }
    let collections = shared
        .bib
        .list_collections_including_deleted(None, include_deleted)
        .await
        .map_err(collection_error)?;
    Ok(Json(json!({"collections":collections})))
}

#[utoipa::path(method(get), path = "/api/v1/bib/collections/changes", tag = "bibliography-collections",
    operation_id = "bib_bib_collection_changes",
    summary = "Collection changes",
    params(("since" = Option<u64>, Query, description = "Last observed collection revision; waits up to 25 seconds for a change")),
    responses((status = 200, description = "Collection changes", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn collection_changes(
    State(shared): State<Arc<BibShared>>,
    Query(params): Query<HashMap<String, String>>,
) -> ApiResult {
    let mut receiver = shared.bib.subscribe_collection_changes();
    let since = params
        .get("since")
        .map(|value| {
            value
                .parse::<u64>()
                .map_err(|_| error(StatusCode::BAD_REQUEST, "since must be a revision number"))
        })
        .transpose()?;
    if since == Some(*receiver.borrow_and_update()) {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(25), receiver.changed()).await;
    }
    let revision = *receiver.borrow_and_update();
    Ok(Json(json!({"revision":revision})))
}

#[utoipa::path(method(get), path = "/api/v1/bib/collections/top", tag = "bibliography-collections",
    operation_id = "bib_bib_list_top_collections",
    summary = "List top collections",
    responses((status = 200, description = "List top collections", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn list_top_collections(State(shared): State<Arc<BibShared>>) -> ApiResult {
    let collections = shared
        .bib
        .list_collections(None)
        .await
        .map_err(collection_error)?;
    Ok(Json(
        json!({"collections":collections.into_iter().filter(|c|c.parent_id.is_none()).collect::<Vec<_>>()}),
    ))
}
#[utoipa::path(method(get), path = "/api/v1/bib/collections/{id}/collections", tag = "bibliography-collections",
    operation_id = "bib_bib_list_child_collections",
    summary = "List child collections",
    params(("id" = String, Path, description = "id")),
    responses((status = 200, description = "List child collections", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn list_child_collections(
    State(shared): State<Arc<BibShared>>,
    Path(id): Path<String>,
) -> ApiResult {
    shared
        .bib
        .get_collection(&id)
        .await
        .map_err(collection_error)?
        .ok_or_else(|| error(StatusCode::NOT_FOUND, "collection not found"))?;
    let collections = shared
        .bib
        .list_collections(None)
        .await
        .map_err(collection_error)?;
    Ok(Json(
        json!({"collections":collections.into_iter().filter(|c|c.parent_id.as_deref()==Some(id.as_str())).collect::<Vec<_>>()}),
    ))
}
#[utoipa::path(method(get), path = "/api/v1/bib/collections/trash", tag = "bibliography-collections",
    operation_id = "bib_bib_list_trashed_collections",
    summary = "List trashed collections",
    responses((status = 200, description = "List trashed collections", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn list_trashed_collections(State(shared): State<Arc<BibShared>>) -> ApiResult {
    let collections = shared
        .bib
        .list_collections_including_deleted(None, true)
        .await
        .map_err(collection_error)?;
    Ok(Json(
        json!({"collections":collections.into_iter().filter(|c|c.deleted).collect::<Vec<_>>()}),
    ))
}
#[utoipa::path(method(patch), path = "/api/v1/bib/collections/{id}", tag = "bibliography-collections",
    operation_id = "bib_bib_update_collection",
    summary = "Update collection",
    params(("id" = String, Path, description = "id")),
    request_body = crate::bib_openapi::CollectionPatch,
    responses((status = 200, description = "Update collection", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn update_collection(
    State(shared): State<Arc<BibShared>>,
    Path(id): Path<String>,
    Json(input): Json<Value>,
) -> ApiResult {
    let object = input
        .as_object()
        .ok_or_else(|| error(StatusCode::BAD_REQUEST, "expected an object"))?;
    let name = object
        .get("name")
        .map(|v| {
            v.as_str()
                .map(str::to_owned)
                .ok_or_else(|| error(StatusCode::BAD_REQUEST, "name must be a string"))
        })
        .transpose()?;
    let parent_id = object
        .get("parent_id")
        .map(|v| {
            if v.is_null() {
                Ok(None)
            } else {
                v.as_str().map(|s| Some(s.to_owned())).ok_or_else(|| {
                    error(
                        StatusCode::BAD_REQUEST,
                        "parent_id must be a string or null",
                    )
                })
            }
        })
        .transpose()?;
    shared
        .bib
        .change_collection(&id, CollectionChange::Update { name, parent_id })
        .await
        .map_err(collection_error)?;
    get_collection(State(shared), Path(id)).await
}
#[utoipa::path(method(post), path = "/api/v1/bib/collections/{id}/restore", tag = "bibliography-collections",
    operation_id = "bib_bib_restore_collection",
    summary = "Restore collection",
    params(("id" = String, Path, description = "id")),
    responses((status = 200, description = "Restore collection", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn restore_collection(
    State(shared): State<Arc<BibShared>>,
    Path(id): Path<String>,
) -> ApiResult {
    let restored_ids = shared
        .bib
        .change_collection(&id, CollectionChange::Restore)
        .await
        .map_err(collection_error)?;
    Ok(Json(json!({"restored_ids":restored_ids})))
}

#[derive(Deserialize, utoipa::ToSchema)]
struct CreateCollectionRequest {
    name: String,
    parent_id: Option<String>,
    description: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
}

#[utoipa::path(method(post), path = "/api/v1/bib/collections", tag = "bibliography-collections",
    operation_id = "bib_bib_create_collection",
    summary = "Create collection",
    request_body = CreateCollectionRequest,
    responses((status = 201, description = "Create collection", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn create_collection(
    State(shared): State<Arc<BibShared>>,
    Json(input): Json<CreateCollectionRequest>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<ApiError>)> {
    if input.name.trim().is_empty() {
        return Err(error(StatusCode::BAD_REQUEST, "name is required"));
    }
    let id = format!("col-{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let mut collection = Collection::new(&id, input.name.trim());
    collection.description = clean_optional(input.description);
    collection.tags = input.tags;
    collection.parent_id = input.parent_id;
    shared
        .bib
        .upsert_collection(&collection)
        .await
        .map_err(collection_error)?;
    let collection = shared
        .bib
        .get_collection(&id)
        .await
        .map_err(collection_error)?
        .ok_or_else(|| error(StatusCode::NOT_FOUND, "collection not found"))?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "collection": collection })),
    ))
}

#[utoipa::path(method(get), path = "/api/v1/bib/collections/{id}", tag = "bibliography-collections",
    operation_id = "bib_bib_get_collection",
    summary = "Get collection",
    params(("id" = String, Path, description = "id")),
    responses((status = 200, description = "Get collection", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn get_collection(State(shared): State<Arc<BibShared>>, Path(id): Path<String>) -> ApiResult {
    let collection = shared
        .bib
        .get_collection(&id)
        .await
        .map_err(internal)?
        .ok_or_else(|| error(StatusCode::NOT_FOUND, format!("collection {id} not found")))?;
    Ok(Json(json!({ "collection": collection })))
}

#[utoipa::path(method(delete), path = "/api/v1/bib/collections/{id}", tag = "bibliography-collections",
    operation_id = "bib_bib_delete_collection",
    summary = "Delete collection",
    params(("id" = String, Path, description = "id"), ("permanent" = Option<bool>, Query)),
    responses((status = 200, description = "Delete collection", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn delete_collection(
    State(shared): State<Arc<BibShared>>,
    Path(id): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> ApiResult {
    let permanent = bool_param(&params, "permanent")?;
    if permanent {
        let col = shared
            .bib
            .list_collections_including_deleted(None, true)
            .await
            .map_err(collection_error)?
            .into_iter()
            .find(|c| c.id == id)
            .ok_or_else(|| error(StatusCode::NOT_FOUND, "collection not found"))?;
        if !col.deleted {
            return Err(error(
                StatusCode::CONFLICT,
                "move collection to trash before permanently erasing it",
            ));
        }
    }
    let ids = shared
        .bib
        .change_collection(
            &id,
            if permanent {
                CollectionChange::Erase
            } else {
                CollectionChange::Trash
            },
        )
        .await
        .map_err(collection_error)?;
    Ok(Json(
        json!({"deleted":true,"id":id,"deleted_ids":ids,"permanent":permanent}),
    ))
}

#[utoipa::path(method(get), path = "/api/v1/bib/collections/{id}/articles", tag = "bibliography-collections",
    operation_id = "bib_bib_list_collection_articles",
    summary = "List collection articles",
    params(("id" = String, Path, description = "id"), ("include_descendants" = Option<bool>, Query), ("limit" = Option<usize>, Query), ("offset" = Option<usize>, Query), ("query" = Option<String>, Query)),
    responses((status = 200, description = "List collection articles", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn list_collection_articles(
    State(shared): State<Arc<BibShared>>,
    Path(id): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> ApiResult {
    let limit = parse_limit(params.get("limit").map(String::as_str), 500)?;
    let offset = parse_offset(params.get("offset").map(String::as_str))?;
    let page = shared
        .bib
        .query_collection_articles(CollectionQuery {
            collection_id: Some(id),
            include_descendants: bool_param(&params, "include_descendants")?,
            unfiled: false,
            query: params.get("query").cloned().unwrap_or_default(),
            limit,
            offset,
        })
        .await
        .map_err(collection_error)?;
    let attachment_summaries = attachment_summary_map(&shared, &page.articles).await?;
    Ok(Json(
        json!({"total":page.total,"articles":page.articles,"associations":page.associations,"attachment_summaries":attachment_summaries}),
    ))
}

#[derive(Deserialize, utoipa::ToSchema)]
struct AddToCollectionRequest {
    article_id: String,
    role: Option<String>,
    note: Option<String>,
}

#[utoipa::path(method(post), path = "/api/v1/bib/collections/{id}/articles", tag = "bibliography-collections",
    operation_id = "bib_bib_add_to_collection",
    summary = "Add to collection",
    params(("id" = String, Path, description = "id")),
    request_body = AddToCollectionRequest,
    responses((status = 200, description = "Add to collection", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn add_to_collection(
    State(shared): State<Arc<BibShared>>,
    Path(collection_id): Path<String>,
    Json(input): Json<AddToCollectionRequest>,
) -> ApiResult {
    shared
        .bib
        .get_collection(&collection_id)
        .await
        .map_err(collection_error)?
        .ok_or_else(|| {
            error(
                StatusCode::NOT_FOUND,
                format!("collection {collection_id} not found"),
            )
        })?;
    shared
        .bib
        .get_article(&input.article_id)
        .await
        .map_err(collection_error)?
        .ok_or_else(|| {
            error(
                StatusCode::NOT_FOUND,
                format!("article {} not found", input.article_id),
            )
        })?;

    let role = parse_article_role(input.role.as_deref());
    let outcome = if input.role.is_none() && input.note.is_none() {
        shared
            .bib
            .ensure_collection_membership(&collection_id, &input.article_id)
            .await
    } else {
        shared
            .bib
            .add_to_collection(
                &collection_id,
                &input.article_id,
                role,
                AddedBy::User,
                input.note.as_deref(),
            )
            .await
    }
    .map_err(collection_error)?;
    let inserted = outcome.was_inserted();
    Ok(Json(json!({
        "collection_id": collection_id,
        "article_id": input.article_id,
        "inserted": inserted,
    })))
}

fn parse_article_role(role: Option<&str>) -> ArticleRole {
    match role.map(str::to_ascii_lowercase).as_deref() {
        Some("requested") => ArticleRole::Requested,
        Some("cited") => ArticleRole::Cited,
        Some("background") => ArticleRole::Background,
        _ => ArticleRole::Referenced,
    }
}

#[utoipa::path(method(delete), path = "/api/v1/bib/collections/{id}/articles/{article_id}", tag = "bibliography-collections",
    operation_id = "bib_bib_remove_from_collection",
    summary = "Remove from collection",
    params(("id" = String, Path, description = "id"), ("article_id" = String, Path, description = "article id")),
    responses((status = 200, description = "Remove from collection", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn remove_from_collection(
    State(shared): State<Arc<BibShared>>,
    Path((collection_id, article_id)): Path<(String, String)>,
) -> ApiResult {
    shared
        .bib
        .remove_from_collection(&collection_id, &article_id)
        .await
        .map_err(collection_error)?;
    Ok(Json(json!({
        "removed": true,
        "collection_id": collection_id,
        "article_id": article_id,
    })))
}

#[derive(Deserialize, utoipa::ToSchema)]
struct UpdateCollectionStatusRequest {
    status: String,
}

#[utoipa::path(method(put), path = "/api/v1/bib/collections/{id}/status", tag = "bibliography-collections",
    operation_id = "bib_bib_update_collection_status",
    summary = "Update collection status",
    params(("id" = String, Path, description = "id")),
    request_body = UpdateCollectionStatusRequest,
    responses((status = 200, description = "Update collection status", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn update_collection_status(
    State(shared): State<Arc<BibShared>>,
    Path(id): Path<String>,
    Json(input): Json<UpdateCollectionStatusRequest>,
) -> ApiResult {
    let status = match input.status.as_str() {
        "active" => CollectionStatus::Active,
        "completed" => CollectionStatus::Completed,
        "archived" => CollectionStatus::Archived,
        other => {
            return Err(error(
                StatusCode::BAD_REQUEST,
                format!("unknown collection status '{other}'"),
            ));
        }
    };
    shared
        .bib
        .update_collection_status(&id, status)
        .await
        .map_err(collection_error)?;
    Ok(Json(json!({ "id": id, "status": input.status })))
}

#[utoipa::path(method(get), path = "/api/v1/bib/requests", tag = "bibliography",
    operation_id = "bib_bib_list_requests",
    summary = "List requests",
    params(("collection_id" = Option<String>, Query)),
    responses((status = 200, description = "List requests", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn list_requests(
    State(shared): State<Arc<BibShared>>,
    Query(params): Query<HashMap<String, String>>,
) -> ApiResult {
    let collection_id = params.get("collection_id").map(String::as_str);
    let requests = shared
        .bib
        .list_fulltext_requests(collection_id)
        .await
        .map_err(internal)?;
    Ok(Json(json!({ "requests": requests })))
}

#[utoipa::path(method(get), path = "/api/v1/bib/export", tag = "bibliography",
    operation_id = "bib_bib_export",
    summary = "Export",
    params(("collection_id" = Option<String>, Query), ("format" = Option<String>, Query), ("ids" = Option<String>, Query), ("include_descendants" = Option<bool>, Query), ("limit" = Option<usize>, Query), ("query" = Option<String>, Query), ("unfiled" = Option<bool>, Query)),
    responses((status = 200, description = "Export", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn export(
    State(shared): State<Arc<BibShared>>,
    Query(params): Query<HashMap<String, String>>,
) -> ApiResult {
    let format = match params
        .get("format")
        .map(String::as_str)
        .unwrap_or("bibtex")
        .to_ascii_lowercase()
        .as_str()
    {
        "ris" => ExportFormat::Ris,
        "markdown" | "md" => ExportFormat::Markdown,
        "csl_json" | "csljson" | "json" => ExportFormat::CslJson,
        _ => ExportFormat::Bibtex,
    };
    let limit = if params.contains_key("limit") {
        parse_limit(params.get("limit").map(String::as_str), 500)?
    } else {
        i64::MAX as usize
    };

    let articles = if let Some(collection_id) = params.get("collection_id") {
        shared
            .bib
            .query_collection_articles(CollectionQuery {
                collection_id: Some(collection_id.clone()),
                include_descendants: bool_param(&params, "include_descendants")?,
                unfiled: false,
                query: params.get("query").cloned().unwrap_or_default(),
                limit,
                offset: 0,
            })
            .await
            .map_err(collection_error)?
            .articles
    } else if let Some(ids) = params.get("ids") {
        // Export exactly the requested records, in the order given (the
        // selection order in the UI). Unknown ids are skipped; `limit` does
        // not apply because the caller chose the set explicitly.
        let mut articles = Vec::new();
        for id in ids.split(',').map(str::trim).filter(|id| !id.is_empty()) {
            if let Some(article) = shared.bib.get_article(id).await.map_err(internal)? {
                articles.push(article);
            }
        }
        articles
    } else {
        shared
            .bib
            .query_collection_articles(CollectionQuery {
                collection_id: None,
                include_descendants: false,
                unfiled: bool_param(&params, "unfiled")?,
                query: params.get("query").cloned().unwrap_or_default(),
                limit,
                offset: 0,
            })
            .await
            .map_err(collection_error)?
            .articles
    };

    let rendered = bib_base::render_all(&articles, format);
    Ok(Json(json!({
        "format": format.extension(),
        "count": articles.len(),
        "export": rendered,
    })))
}

#[utoipa::path(method(get), path = "/api/v1/bib/search/external", tag = "bibliography-search",
    operation_id = "bib_bib_search_external",
    summary = "Search external",
    params(("limit" = Option<usize>, Query), ("query" = Option<String>, Query), ("sources" = Option<String>, Query)),
    responses((status = 200, description = "Search external", body = Value, content_type = "application/json"), (status = 400, description = "Invalid input"), (status = 401, description = "Authentication required when AUTONOMICS_HTTP_API_TOKEN is set"), (status = 404, description = "Record, attachment, collection or session not found"), (status = 409, description = "Revision, fingerprint or identity conflict")),
)]
async fn search_external(
    State(shared): State<Arc<BibShared>>,
    Query(params): Query<HashMap<String, String>>,
) -> ApiResult {
    let query = params
        .get("query")
        .map(|query| query.trim())
        .filter(|query| !query.is_empty())
        .ok_or_else(|| error(StatusCode::BAD_REQUEST, "query is required"))?
        .to_owned();
    let limit = parse_limit(params.get("limit").map(String::as_str), 20)?;
    let sources = params.get("sources").map(|value| {
        value
            .split(',')
            .map(str::trim)
            .filter(|source| !source.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>()
    });
    let search = StructuredSearch {
        keywords: Some(vec![query]),
        ..Default::default()
    };
    let batches = shared
        .gateway
        .search_named(sources.as_deref(), &search, limit)
        .await;
    Ok(Json(json!({ "batches": batches })))
}

fn parse_range_header(
    headers: &HeaderMap,
    size: u64,
) -> Result<Option<(u64, u64)>, (StatusCode, Json<ApiError>)> {
    let Some(range) = headers.get(header::RANGE) else {
        return Ok(None);
    };
    let range = range
        .to_str()
        .map_err(|_| error(StatusCode::BAD_REQUEST, "invalid Range header"))?;
    if size == 0 {
        return Err(error(
            StatusCode::RANGE_NOT_SATISFIABLE,
            "cannot read a byte range from an empty file",
        ));
    }
    let specification = range
        .strip_prefix("bytes=")
        .ok_or_else(|| error(StatusCode::BAD_REQUEST, "Range header must use bytes units"))?;
    if specification.contains(',') {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "multi-part Range requests are not supported",
        ));
    }

    let (start, end) = if let Some(suffix) = specification.strip_prefix('-') {
        let suffix: u64 = suffix
            .parse()
            .map_err(|_| error(StatusCode::BAD_REQUEST, "invalid Range suffix length"))?;
        if suffix == 0 {
            return Err(error(
                StatusCode::RANGE_NOT_SATISFIABLE,
                "empty Range suffix",
            ));
        }
        let suffix = suffix.min(size);
        (size - suffix, size - 1)
    } else {
        let (start, end) = specification
            .split_once('-')
            .ok_or_else(|| error(StatusCode::BAD_REQUEST, "Range header must contain '-'"))?;
        let start: u64 = start
            .parse()
            .map_err(|_| error(StatusCode::BAD_REQUEST, "invalid Range start"))?;
        if start >= size {
            return Err(error(
                StatusCode::RANGE_NOT_SATISFIABLE,
                "Range start is past the end of the file",
            ));
        }
        let end = if end.is_empty() {
            size - 1
        } else {
            end.parse::<u64>()
                .map_err(|_| error(StatusCode::BAD_REQUEST, "invalid Range end"))?
                .min(size - 1)
        };
        if end < start {
            return Err(error(StatusCode::BAD_REQUEST, "Range end precedes start"));
        }
        (start, end)
    };
    Ok(Some((start, end)))
}

fn file_storage(shared: &BibShared) -> Result<&Arc<LiteratureFiles>, (StatusCode, Json<ApiError>)> {
    shared.file_storage.as_ref().ok_or_else(|| {
        error(
            StatusCode::SERVICE_UNAVAILABLE,
            "bibliography VFS storage is not configured",
        )
    })
}

fn storage_error(failure: LocalFsError) -> (StatusCode, Json<ApiError>) {
    error(StatusCode::INTERNAL_SERVER_ERROR, failure.to_string())
}

async fn write_stored_file(
    shared: &BibShared,
    path: &str,
    content: Vec<u8>,
) -> Result<(), (StatusCode, Json<ApiError>)> {
    let storage = file_storage(shared)?;
    storage
        .write_bytes(path, content)
        .await
        .map_err(storage_error)?;
    Ok(())
}

async fn delete_stored_file(
    shared: &BibShared,
    path: &str,
) -> Result<(), (StatusCode, Json<ApiError>)> {
    let storage = file_storage(shared)?;
    storage.delete(path).await.map_err(storage_error)?;
    Ok(())
}

/// Best-effort removal of every markdown-derived artifact of an article:
/// the extracted-text object (`extracted/fulltext.{md|txt}`) and the
/// figure images its markdown references.
///
/// Called wherever the markdown that justifies those objects goes away:
/// upload-replace, delete, and re-extract (a fresh run rewrites the
/// figure set it needs; extractor figure names are stable, so that is an
/// overwrite and clearing first never loses anything a successful re-run
/// would reuse). Entirely advisory — a failed delete only leaves an
/// orphan behind.
async fn delete_article_figures(shared: &BibShared, fulltext: &FullText) {
    let Some(storage) = shared.file_storage.as_ref() else {
        return;
    };

    let object = bib_base::stored_files::structured_object_path(
        &fulltext.article_id,
        fulltext.attachment_key.as_deref(),
    );
    let structure_refs = read_structure_figure_refs(storage, &object).await;
    if let Some(path) = literature_address(&object) {
        if let Err(failure) = storage.delete(&path).await {
            tracing::warn!(path = %path, error = %failure, "failed to remove Zotero structure");
        }
    }

    // The canonical extracted-text object goes away with its markdown,
    // whatever produced the row.
    if let Some(format) = fulltext.text_format {
        let extracted = extracted_object_path(&fulltext.article_id, format);
        if let Some(path) = literature_address(&extracted) {
            if let Err(failure) = storage.delete(&path).await {
                tracing::warn!(path = %path, error = %failure, "failed to remove extracted text object");
            }
        }
    }

    // Figures are discoverable from two sources: markdown references
    // (legacy markdown rows) and the SDT sidecar's imageRef nodes (Zotero
    // rows). The sidecar
    // is gone by now, so its refs were collected above.
    let mut names = structure_refs;
    if fulltext.text_format == Some(TextFormat::Markdown) {
        // Scan the markdown for figure references: the canonical file is the
        // source of truth, with the row's inline copy as the fallback for
        // legacy rows the startup backfill has not materialized yet.
        let markdown = match literature_address(&extracted_object_path(
            &fulltext.article_id,
            TextFormat::Markdown,
        )) {
            Some(path) => match read_full(storage, &path).await {
                Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
                Err(_) => fulltext.text_content.clone().unwrap_or_default(),
            },
            None => fulltext.text_content.clone().unwrap_or_default(),
        };
        for name in scan_image_refs(&markdown) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    for name in names {
        let Some(path) = literature_address(&figure_object_path(&fulltext.article_id, &name))
        else {
            continue;
        };
        if let Err(failure) = storage.delete(&path).await {
            tracing::warn!(path = %path, error = %failure, "failed to remove figure object");
        }
    }
}

/// Collect the figure names an SDT sidecar references, before it is deleted.
/// Legacy markdown rows keep naming their figures after the sidecar is gone;
/// the Zotero structure is the only place `z-*.png` objects are named from.
async fn read_structure_figure_refs(
    storage: &LiteratureFiles,
    structure_object: &str,
) -> Vec<String> {
    let Some(path) = literature_address(structure_object) else {
        return Vec::new();
    };
    let bytes = match read_full(storage, &path).await {
        Ok(bytes) => bytes,
        Err(_) => return Vec::new(),
    };
    let cache = match serde_json::from_slice::<serde_json::Value>(&bytes) {
        Ok(cache) => cache,
        Err(error) => {
            tracing::warn!(path = %path, error = %error, "ignoring unparsable Zotero structure");
            return Vec::new();
        }
    };
    cache
        .pointer("/structure")
        .map(bib_base::zotero_extract::scan_structure_image_refs)
        .unwrap_or_default()
}

/// Best-effort cleanup of one attachment's derived text and figures.
async fn delete_attachment_figures(
    shared: &BibShared,
    article_id: &str,
    attachment_key: &str,
    fulltext: &FullText,
) {
    let Some(storage) = shared.file_storage.as_ref() else {
        return;
    };
    let object = bib_base::stored_files::structured_object_path(article_id, Some(attachment_key));
    let structure_refs = read_structure_figure_refs(storage, &object).await;
    if let Some(path) = literature_address(&object) {
        if let Err(failure) = storage.delete(&path).await {
            tracing::warn!(path = %path, error = %failure, "failed to remove attachment Zotero structure");
        }
    }
    let format = fulltext.text_format.unwrap_or_default();
    let extracted = extracted_attachment_object_path(article_id, attachment_key, format);
    if let Some(path) = literature_address(&extracted) {
        if let Err(failure) = storage.delete(&path).await {
            tracing::warn!(path = %path, error = %failure, "failed to remove attachment extracted text");
        }
    }
    let mut names = structure_refs;
    if fulltext.text_format == Some(TextFormat::Markdown) {
        for name in scan_image_refs(fulltext.text_content.as_deref().unwrap_or_default()) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    for name in names {
        let object = attachment_figure_object_path(article_id, attachment_key, &name);
        let Some(path) = literature_address(&object) else {
            continue;
        };
        if let Err(failure) = storage.delete(&path).await {
            tracing::warn!(path = %path, error = %failure, "failed to remove attachment figure");
        }
    }
}

#[cfg(test)]
mod search_cancellation_tests {
    use super::*;
    #[tokio::test]
    async fn cancelled_request_drops_its_pending_reply_future() {
        use std::sync::atomic::{AtomicBool, Ordering};
        struct Dropped(Arc<AtomicBool>);
        impl Drop for Dropped {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let shared = Arc::new(BibShared::open_in_memory().await.unwrap());
        let registry = shared.search_cancellations.clone();
        let dropped = Arc::new(AtomicBool::new(false));
        let observe = dropped.clone();
        let (started, ready) = tokio::sync::oneshot::channel();
        let job = tokio::spawn(async move {
            let mut headers = HeaderMap::new();
            headers.insert("x-search-request-id", "waiting".parse().unwrap());
            cancellable_search(&shared, &headers, async move {
                let _drop = Dropped(dropped);
                let _ = started.send(());
                std::future::pending::<bib_base::Result<()>>().await
            })
            .await
        });
        ready.await.unwrap();
        registry.cancel("waiting").unwrap();
        assert!(matches!(
            tokio::time::timeout(std::time::Duration::from_secs(1), job)
                .await
                .unwrap()
                .unwrap(),
            Err(bib_base::Error::SearchCancelled)
        ));
        assert!(observe.load(Ordering::SeqCst));
        assert!(registry.register("waiting").is_ok());
    }
}

#[cfg(test)]
mod attachment_disposition_tests {
    use super::attachment_disposition;

    #[test]
    fn plain_ascii_name_is_carried_verbatim() {
        let value = attachment_disposition("paper.v2_final.pdf");
        assert_eq!(
            value.to_str().unwrap(),
            "attachment; filename=\"paper.v2_final.pdf\"; filename*=UTF-8''paper.v2_final.pdf"
        );
    }

    #[test]
    fn non_ascii_name_is_percent_encoded_with_an_ascii_fallback() {
        let value = attachment_disposition("临床流行病学（人卫第6版）.pdf");
        let text = value.to_str().expect("a header value is ASCII");
        assert!(text.is_ascii(), "{text}");
        assert!(text.contains("filename*=UTF-8''%E4%B8%B4%E5%BA%8A"));
        assert!(
            !text.contains('（'),
            "the raw name must not reach the header: {text}"
        );
        let fallback = text
            .split("filename=\"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .unwrap();
        assert!(fallback.ends_with(".pdf"), "{fallback}");
    }

    #[test]
    fn quotes_backslashes_and_spaces_are_made_safe() {
        let value = attachment_disposition("a \"quoted\" \\ name.pdf");
        assert_eq!(
            value.to_str().unwrap(),
            "attachment; filename=\"a _quoted_ _ name.pdf\"; \
             filename*=UTF-8''a%20%22quoted%22%20%5C%20name.pdf"
        );
    }
}
