//! Bibliography-owned source editor API.
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, patch, post, put},
};
use base64::Engine as _;
use bib_base::BibShared;
use manuscript_core::{CompileSnapshot, Error, ProjectPatch};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};

type Shared = State<Arc<BibShared>>;
type ApiResult = Result<Json<Value>, ApiError>;
struct ApiError(Error);
impl From<Error> for ApiError {
    fn from(e: Error) -> Self {
        Self(e)
    }
}
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = match self.0 {
            Error::NotFound => StatusCode::NOT_FOUND,
            Error::Conflict => StatusCode::CONFLICT,
            Error::Invalid(_) => StatusCode::BAD_REQUEST,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        (status, Json(json!({"error":self.0.to_string()}))).into_response()
    }
}
fn value(v: impl serde::Serialize) -> ApiResult {
    Ok(Json(serde_json::to_value(v).map_err(Error::from)?))
}
pub fn router() -> Router<Arc<BibShared>> {
    Router::new()
        .route("/manuscripts", get(list).post(create))
        .route("/manuscripts/{id}", get(detail).patch(update))
        .route("/manuscripts/{id}/files", put(save).delete(remove))
        .route(
            "/manuscripts/{id}/assets",
            put(save_asset).delete(delete_asset).get(asset_bytes),
        )
        .route("/manuscripts/{id}/history", get(history))
        .route("/manuscripts/{id}/history/git", get(git_log))
        .route("/manuscripts/{id}/history/git/{commit}", get(git_show))
        .route(
            "/manuscripts/{id}/history/git/{commit}/restore",
            post(git_restore),
        )
        .route("/manuscripts/{id}/restore", post(restore))
        .route("/manuscripts/citekeys/search", get(search_citekeys))
        .route("/manuscripts/citekeys/resolve", get(resolve_citekeys))
        .route("/manuscripts/{id}/compile", post(compile))
        .route("/manuscripts/{id}/export", get(export))
        .route("/manuscripts/{id}/builds/latest", get(latest_build))
        .route("/manuscripts/{id}/builds/{build}/pdf", get(pdf))
        .route("/manuscripts/{id}/builds/{build}/synctex", get(synctex))
        .layer(DefaultBodyLimit::max(24 * 1024 * 1024))
}
async fn list(State(s): Shared) -> ApiResult {
    let projects = s.manuscripts.list_projects().await?;
    let library = bib_base::manuscript_citations::library_citekeys(&s.bib).await?;
    let mut listed = Vec::with_capacity(projects.len());
    for project in &projects {
        let count =
            bib_base::manuscript_citations::cited_count(&s.manuscripts, project, &library).await;
        let mut item = serde_json::to_value(project).map_err(Error::from)?;
        item["cited_count"] = json!(count);
        listed.push(item);
    }
    value(listed)
}
#[derive(Deserialize)]
struct Create {
    title: String,
}
async fn create(State(s): Shared, Json(b): Json<Create>) -> ApiResult {
    value(s.manuscripts.create_project(&b.title).await?)
}
async fn detail(State(s): Shared, Path(id): Path<String>) -> ApiResult {
    let detail = s.manuscripts.detail(&id).await?;
    let library = bib_base::manuscript_citations::library_citekeys(&s.bib).await?;
    let count =
        bib_base::manuscript_citations::cited_count(&s.manuscripts, &detail.project, &library)
            .await;
    let mut item = serde_json::to_value(detail).map_err(Error::from)?;
    item["cited_count"] = json!(count);
    // The snapshot the caller loaded; restoring a whole project hands it back.
    item["snapshot"] = json!(s.manuscripts.head_snapshot(&id).await?);
    item["git"] = json!(s.manuscripts.has_git_history(&id).await?);
    value(item)
}
async fn update(
    State(s): Shared,
    Path(id): Path<String>,
    Json(b): Json<ProjectPatch>,
) -> ApiResult {
    value(s.manuscripts.update_project(&id, b).await?)
}
#[derive(Deserialize)]
struct Save {
    path: String,
    content: String,
    expected_revision: u64,
}
async fn save(State(s): Shared, Path(id): Path<String>, Json(b): Json<Save>) -> ApiResult {
    value(
        s.manuscripts
            .save_file(
                &id,
                &b.path,
                &b.content,
                b.expected_revision,
                "human",
                "Edit source",
            )
            .await?,
    )
}
#[derive(Deserialize)]
struct Remove {
    path: String,
    expected_revision: u64,
}
async fn remove(State(s): Shared, Path(id): Path<String>, Json(b): Json<Remove>) -> ApiResult {
    s.manuscripts
        .delete_file(&id, &b.path, b.expected_revision)
        .await?;
    value(json!({"deleted":true}))
}
#[derive(Deserialize)]
struct History {
    path: Option<String>,
}
async fn history(State(s): Shared, Path(id): Path<String>, Query(b): Query<History>) -> ApiResult {
    value(s.manuscripts.history(&id, b.path.as_deref()).await?)
}
/// The project's commits, newest first.
#[derive(Deserialize)]
struct GitLog {
    #[serde(default)]
    limit: Option<usize>,
}
async fn git_log(State(s): Shared, Path(id): Path<String>, Query(b): Query<GitLog>) -> ApiResult {
    value(s.manuscripts.git_log(&id, b.limit.unwrap_or(50)).await?)
}
async fn git_show(State(s): Shared, Path((id, commit)): Path<(String, String)>) -> ApiResult {
    value(s.manuscripts.git_show(&id, &commit).await?)
}
#[derive(Deserialize)]
struct GitRestore {
    expected_snapshot: String,
}
async fn git_restore(
    State(s): Shared,
    Path((id, commit)): Path<(String, String)>,
    Json(b): Json<GitRestore>,
) -> ApiResult {
    let detail = s
        .manuscripts
        .git_restore(&id, &commit, &b.expected_snapshot)
        .await?;
    let library = bib_base::manuscript_citations::library_citekeys(&s.bib).await?;
    let count =
        bib_base::manuscript_citations::cited_count(&s.manuscripts, &detail.project, &library)
            .await;
    let mut item = serde_json::to_value(detail).map_err(Error::from)?;
    item["cited_count"] = json!(count);
    item["snapshot"] = json!(s.manuscripts.head_snapshot(&id).await?);
    item["git"] = json!(true);
    value(item)
}
#[derive(Deserialize)]
struct Restore {
    path: String,
    revision: u64,
    expected_revision: u64,
}
async fn restore(State(s): Shared, Path(id): Path<String>, Json(b): Json<Restore>) -> ApiResult {
    value(
        s.manuscripts
            .restore(&id, &b.path, b.revision, b.expected_revision)
            .await?,
    )
}
/// Citation completion for the manuscript editor: light records only.
#[derive(Deserialize)]
struct CitekeySearch {
    q: String,
    limit: Option<usize>,
}
async fn search_citekeys(State(s): Shared, Query(b): Query<CitekeySearch>) -> ApiResult {
    let limit = b.limit.unwrap_or(20).min(50);
    let articles =
        bib_base::manuscript_citations::search_citekeys(&s.bib, b.q.trim(), limit).await?;
    let items: Vec<Value> = articles
        .iter()
        .map(|article| {
            json!({
                "citekey": article.citekey,
                "id": article.id,
                "title": article.title,
                "year": article.year,
                "authors": article.authors.iter().map(|a| &a.last_name).take(3).collect::<Vec<_>>(),
            })
        })
        .collect();
    value(items)
}
/// Which cited keys the library knows; the rest are flagged before a compile.
#[derive(Deserialize)]
struct CitekeyResolve {
    keys: String,
}
async fn resolve_citekeys(State(s): Shared, Query(b): Query<CitekeyResolve>) -> ApiResult {
    let keys: Vec<String> = b
        .keys
        .split(',')
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .take(1000)
        .map(str::to_owned)
        .collect();
    let found = bib_base::manuscript_citations::known_citekeys(&s.bib, &keys).await?;
    value(json!({ "found": found }))
}
static COMPILE_PERMITS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
/// A live preview compiles the editor's unsaved text. The result goes back in
/// the response and is never stored: it must not replace the project's build.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CompileRequest {
    #[serde(default)]
    draft: std::collections::BTreeMap<String, String>,
}
async fn compile(
    State(s): Shared,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> Result<Json<Value>, Response> {
    let _permit = COMPILE_PERMITS.try_acquire().map_err(|_| {
        (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({"error":"Compiler busy; retry shortly"})),
        )
            .into_response()
    })?;
    // The body is optional: an absent, blank or `null` one compiles the saved files.
    let text = std::str::from_utf8(&body)
        .map_err(|e| ApiError(Error::Invalid(e.to_string())).into_response())?;
    let request: Option<CompileRequest> = if text.trim().is_empty() || text.trim() == "null" {
        None
    } else {
        Some(serde_json::from_str(text).map_err(|e| {
            ApiError(Error::Invalid(format!("invalid compile request: {e}"))).into_response()
        })?)
    };
    // Only a body that names files is a draft; `{}` is a plain compile.
    let draft = request.filter(|request| !request.draft.is_empty());
    let (snapshot, citations) = bib_base::manuscript_citations::compile_snapshot_with_draft(
        &s.manuscripts,
        &s.bib,
        &id,
        draft.as_ref().map(|request| &request.draft),
    )
    .await
    .map_err(|e| ApiError(e).into_response())?;
    // Cited keys nobody defines are a hard error: do not spend a compile on them.
    if let Some(build) = snapshot.unresolved_build(&citations) {
        if draft.is_none() {
            s.manuscripts
                .save_build(&id, &build, None)
                .await
                .map_err(|e| ApiError(e).into_response())?;
        }
        return compile_response(build, None, None, draft.is_some())
            .map_err(IntoResponse::into_response);
    }
    let notes = CompileSnapshot::bibliography_diagnostics(&citations);
    let revisions = snapshot.source_revisions;
    let result = manuscript_engine::EngineConfig::from_env()
        .compile(snapshot.files, &snapshot.main_file)
        .await;
    let (success, pdf, synctex, log, diagnostics) = match result {
        Ok(output) => (
            output.success,
            output.pdf,
            output.synctex.filter(|_| output.success),
            output.log,
            notes
                .into_iter()
                .chain(
                    output
                        .diagnostics
                        .into_iter()
                        .map(|d| serde_json::to_value(d).unwrap_or(Value::Null)),
                )
                .collect(),
        ),
        Err(error) => (
            false,
            None,
            None,
            error.to_string(),
            notes
                .into_iter()
                .chain([
                    json!({"severity":"error","message":error.to_string(),"file":null,"line":null}),
                ])
                .collect(),
        ),
    };
    let build = manuscript_core::Build {
        main_file: snapshot.main_file,
        id: uuid::Uuid::new_v4().to_string(),
        status: if success { "succeeded" } else { "failed" }.into(),
        log,
        diagnostics,
        source_revisions: revisions,
        created_at: chrono::Utc::now().to_rfc3339(),
        synctex: synctex.is_some(),
    };
    if draft.is_some() {
        return compile_response(build, pdf, synctex, true).map_err(IntoResponse::into_response);
    }
    s.manuscripts
        .save_build_with_synctex(&id, &build, pdf.clone(), synctex.as_deref())
        .await
        .map_err(|e| ApiError(e).into_response())?;
    compile_response(build, None, synctex, false).map_err(IntoResponse::into_response)
}
/// A build record plus its gzipped SyncTeX map; a draft also carries its PDF,
/// because neither is written to the project.
fn compile_response(
    build: manuscript_core::Build,
    pdf: Option<Vec<u8>>,
    synctex: Option<Vec<u8>>,
    draft: bool,
) -> ApiResult {
    let mut item = serde_json::to_value(&build).map_err(Error::from)?;
    let encode = |bytes: Option<Vec<u8>>| {
        bytes
            .map(|bytes| Value::String(base64::engine::general_purpose::STANDARD.encode(bytes)))
            .unwrap_or(Value::Null)
    };
    if draft {
        item["draft"] = json!(true);
        item["pdf_base64"] = encode(pdf);
    }
    item["synctex_base64"] = encode(synctex);
    value(item)
}
/// The gzipped SyncTeX map of a stored build, for aligning the PDF with the
/// source editor. `404` when the build has none.
async fn synctex(
    State(s): Shared,
    Path((id, build)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let bytes = s.manuscripts.build_synctex(&id, &build).await?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/gzip"),
            (header::CACHE_CONTROL, "private, no-store"),
        ],
        bytes,
    )
        .into_response())
}
async fn latest_build(State(s): Shared, Path(id): Path<String>) -> ApiResult {
    let build = s.manuscripts.latest_build(&id).await?;
    // The map travels with the record so the editor can align the PDF with the
    // source as soon as a project opens; desktop builds cannot fetch binaries.
    let synctex = if build.synctex {
        s.manuscripts.build_synctex(&id, &build.id).await.ok()
    } else {
        None
    };
    compile_response(build, None, synctex, false)
}
async fn pdf(
    State(s): Shared,
    Path((id, build)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let bytes = s.manuscripts.build_pdf(&id, &build).await?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/pdf"),
            (
                header::CONTENT_DISPOSITION,
                "inline; filename=manuscript.pdf",
            ),
            (header::CACHE_CONTROL, "private, no-store"),
        ],
        bytes,
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::{Body, to_bytes},
        http::Request,
    };
    use tower::ServiceExt;
    async fn call(app: &Router, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }
    #[tokio::test]
    async fn http_rejects_stale_saves_and_cannot_forge_agent_actor() {
        let shared = Arc::new(BibShared::open_in_memory().await.unwrap());
        let project = shared
            .manuscripts
            .create_project("HTTP paper")
            .await
            .unwrap();
        let app = router().with_state(shared.clone());
        let path = format!("/manuscripts/{}/files", project.id);
        let (status,_) = call(&app,"PUT",&path,json!({"path":"main.tex","content":"Human source","expected_revision":1,"actor":"agent:forged"})).await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = call(
            &app,
            "PUT",
            &path,
            json!({"path":"main.tex","content":"Stale source","expected_revision":1}),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(
            shared
                .manuscripts
                .history(&project.id, Some("main.tex"))
                .await
                .unwrap()[0]
                .actor,
            "human"
        );
        let (status, _) = call(
            &app,
            "PUT",
            &path,
            json!({"path":"../escape.tex","content":"unsafe","expected_revision":0}),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
    /// Insert the project's `\maketitle` citation to `paper-1`; returns its citekey.
    async fn cite_library_article(shared: &Arc<BibShared>, id: &str) -> String {
        let title = if shared.bib.get_article("paper-1").await.unwrap().is_some() {
            "Corrected title"
        } else {
            "Original title"
        };
        shared
            .bib
            .upsert_article(&bib_types::Article::new("paper-1", title))
            .await
            .unwrap();
        let key = shared
            .bib
            .get_article("paper-1")
            .await
            .unwrap()
            .unwrap()
            .citekey
            .expect("the library assigns a citekey");
        let stored = shared.manuscripts.detail(id).await.unwrap();
        let main = stored.files.iter().find(|f| f.path == "main.tex").unwrap();
        let source = main
            .content
            .replace("\\maketitle", &format!("\\maketitle\\cite{{{key}}}"));
        assert!(source.contains(&key), "template lost \\maketitle");
        shared
            .manuscripts
            .save_file(id, "main.tex", &source, main.revision, "human", "cite")
            .await
            .unwrap();
        key
    }
    #[tokio::test]
    async fn bibliography_is_derived_from_the_library_at_compile_time() {
        let shared = Arc::new(BibShared::open_in_memory().await.unwrap());
        let p = shared
            .manuscripts
            .create_project("Citations")
            .await
            .unwrap();
        let key = cite_library_article(&shared, &p.id).await;
        // Metadata corrections in the library reach the next compile on their own.
        cite_library_article(&shared, &p.id).await;
        let app = router().with_state(shared.clone());
        let (status, listed) = call(&app, "GET", "/manuscripts", Value::Null).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(listed[0]["cited_count"], 1);
        let (snapshot, report) = bib_base::manuscript_citations::compile_snapshot(
            &shared.manuscripts,
            &shared.bib,
            &p.id,
        )
        .await
        .unwrap();
        assert_eq!(report, manuscript_core::BibReport::default());
        let references = String::from_utf8(snapshot.files["references.bib"].clone()).unwrap();
        assert!(
            references.contains(&format!("@article{{{key},")),
            "{references}"
        );
        assert!(references.contains("Corrected title"), "{references}");
        // The project keeps no copy of the entry.
        let stored = shared.manuscripts.detail(&p.id).await.unwrap();
        assert!(!stored.files[1].content.contains("@article"));
        assert!(stored.project.article_ids.is_empty());
        let (status, _) = call(
            &app,
            "POST",
            &format!("/manuscripts/{}/compile", p.id),
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    }
    #[tokio::test]
    async fn a_draft_compile_is_answered_but_never_stored() {
        let shared = Arc::new(BibShared::open_in_memory().await.unwrap());
        let p = shared.manuscripts.create_project("Draft").await.unwrap();
        let app = router().with_state(shared.clone());
        let (status, build) = call(
            &app,
            "POST",
            &format!("/manuscripts/{}/compile", p.id),
            json!({"draft":{"main.tex":"\\cite{only-in-the-draft}"}}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(build["draft"], true);
        // The draft's own citation was checked, and its failure is not persisted.
        assert!(build["log"].as_str().unwrap().contains("only-in-the-draft"));
        assert!(shared.manuscripts.latest_build(&p.id).await.is_err());
        // The stored source is untouched.
        assert!(
            !shared.manuscripts.detail(&p.id).await.unwrap().files[0]
                .content
                .contains("only-in-the-draft")
        );
        let (status, _) = call(
            &app,
            "POST",
            &format!("/manuscripts/{}/compile", p.id),
            json!({"draft":{"../escape.tex":"x"}}),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (status, _) = call(
            &app,
            "POST",
            &format!("/manuscripts/{}/compile", p.id),
            json!({"unexpected":1}),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        // An empty object is how the editor compiles the saved project: stored.
        assert!(matches!(
            call(
                &app,
                "POST",
                &format!("/manuscripts/{}/compile", p.id),
                json!({})
            )
            .await
            .1
            .get("draft"),
            None
        ));
    }
    #[tokio::test]
    async fn project_history_is_served_from_git() {
        let shared = Arc::new(BibShared::open_in_memory().await.unwrap());
        let p = shared.manuscripts.create_project("History").await.unwrap();
        let app = router().with_state(shared.clone());
        let (status, detail) =
            call(&app, "GET", &format!("/manuscripts/{}", p.id), Value::Null).await;
        assert_eq!(status, StatusCode::OK, "{detail}");
        assert_eq!(detail["git"], true);
        let snapshot = detail["snapshot"].as_str().unwrap().to_owned();
        let original = shared.manuscripts.detail(&p.id).await.unwrap().files[0]
            .content
            .clone();
        shared
            .manuscripts
            .save_file(&p.id, "main.tex", "Rewritten", 1, "/root/writer", "Rewrite")
            .await
            .unwrap();
        let (status, log) = call(
            &app,
            "GET",
            &format!("/manuscripts/{}/history/git", p.id),
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(log.as_array().unwrap().len(), 2, "{log}");
        assert_eq!(log[0]["message"], "Rewrite");
        assert_eq!(log[0]["author"], "/root/writer");
        let first = log[1]["id"].as_str().unwrap();
        let (status, shown) = call(
            &app,
            "GET",
            &format!("/manuscripts/{}/history/git/{first}", p.id),
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(shown["changes"][0]["path"], "main.tex");
        assert!(
            shown["changes"][0]["patch"]
                .as_str()
                .unwrap()
                .contains("+++ b/main.tex")
        );
        // A stale snapshot is refused; the current one restores the project.
        let path = format!("/manuscripts/{}/history/git/{first}/restore", p.id);
        let (status, _) = call(&app, "POST", &path, json!({"expected_snapshot": "stale"})).await;
        assert_eq!(status, StatusCode::CONFLICT);
        // Reloading gives the snapshot to hand back.
        let (_, current) = call(&app, "GET", &format!("/manuscripts/{}", p.id), Value::Null).await;
        let snapshot = current["snapshot"].as_str().unwrap();
        let (status, restored) =
            call(&app, "POST", &path, json!({"expected_snapshot": snapshot})).await;
        assert_eq!(status, StatusCode::OK, "{restored}");
        let file = restored["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["path"] == "main.tex")
            .unwrap();
        assert_eq!(file["content"], original);
        assert_eq!(file["revision"], 3);
        // The restore moved the project on: reusing that snapshot is now stale.
        let (status, _) = call(&app, "POST", &path, json!({"expected_snapshot": snapshot})).await;
        assert_eq!(status, StatusCode::CONFLICT);
    }
    #[tokio::test]
    async fn citekey_lookup_endpoints_serve_the_editor() {
        let shared = Arc::new(BibShared::open_in_memory().await.unwrap());
        let p = shared.manuscripts.create_project("Editor").await.unwrap();
        let key = cite_library_article(&shared, &p.id).await;
        let app = router().with_state(shared.clone());
        let (status, hits) = call(
            &app,
            "GET",
            &format!("/manuscripts/citekeys/search?q={}", &key[..5]),
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(hits.as_array().unwrap().len(), 1);
        assert_eq!(hits[0]["citekey"], key);
        assert_eq!(hits[0]["title"], "Original title");
        let (status, found) = call(
            &app,
            "GET",
            &format!("/manuscripts/citekeys/resolve?keys={key},%20absent,"),
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(found, json!({"found":[key]}));
    }
    #[tokio::test]
    async fn unknown_citation_key_fails_the_build_before_compiling() {
        let shared = Arc::new(BibShared::open_in_memory().await.unwrap());
        let p = shared.manuscripts.create_project("Broken").await.unwrap();
        shared
            .manuscripts
            .save_file(&p.id, "main.tex", "\\cite{nowhere}", 1, "human", "typo")
            .await
            .unwrap();
        let app = router().with_state(shared.clone());
        let (status, build) = call(
            &app,
            "POST",
            &format!("/manuscripts/{}/compile", p.id),
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(build["status"], "failed");
        assert!(build["log"].as_str().unwrap().contains("nowhere"));
        assert_eq!(build["diagnostics"][0]["severity"], "error");
        let (status, listed) = call(&app, "GET", "/manuscripts", Value::Null).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(listed[0]["cited_count"], 0);
    }
    /// Requires the actual worker via AUTONOMICS_MANUSCRIPT_WORKER and a provisioned TeX cache.
    #[tokio::test]
    #[ignore = "requires real embedded Tectonic worker and TeX bundle resources"]
    async fn real_http_compile_persists_pdf_with_source_and_asset_revisions() {
        let shared = Arc::new(BibShared::open_in_memory().await.unwrap());
        shared
            .bib
            .upsert_article(&bib_types::Article::new(
                "integration-reference",
                "A real bibliography reference",
            ))
            .await
            .unwrap();
        let app = router().with_state(shared.clone());
        let (status, project) = call(
            &app,
            "POST",
            "/manuscripts",
            json!({"title":"HTTP compilation integration"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let id = project["id"].as_str().unwrap();
        let key = shared
            .bib
            .get_article("integration-reference")
            .await
            .unwrap()
            .unwrap()
            .citekey
            .expect("the library assigns a citekey");
        let source = format!(
            r"\documentclass{{article}}\usepackage{{graphicx}}\begin{{document}}\input{{sections/introduction}}\cite{{{key}}}\includegraphics{{figures/figure.png}}\bibliographystyle{{plain}}\bibliography{{references}}\end{{document}}"
        );
        let (status, _) = call(
            &app,
            "PUT",
            &format!("/manuscripts/{id}/files"),
            json!({"path":"main.tex","content":source,"expected_revision":1}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let(status,_) = call(&app,"PUT",&format!("/manuscripts/{id}/files"),json!({"path":"sections/introduction.tex","content":"Compiled through the real HTTP snapshot and kernel.\n","expected_revision":0})).await;
        assert_eq!(status, StatusCode::OK);
        let png = include_bytes!("../../manuscript-engine/tests/fixtures/figure.png");
        let(status,_) = call(&app,"PUT",&format!("/manuscripts/{id}/assets"),json!({"path":"figures/figure.png","data_base64":base64::engine::general_purpose::STANDARD.encode(png),"expected_revision":0})).await;
        assert_eq!(status, StatusCode::OK);
        let (status, build) = call(
            &app,
            "POST",
            &format!("/manuscripts/{id}/compile"),
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{}", build);
        assert_eq!(build["status"], "succeeded", "{}", build["log"]);
        assert_eq!(build["main_file"], "main.tex");
        // The build keeps the map that links source lines to PDF positions.
        assert_eq!(build["synctex"], true, "engine produced no SyncTeX map");
        let response = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri(format!(
                        "/manuscripts/{id}/builds/{}/synctex",
                        build["id"].as_str().unwrap()
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let map = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        assert_eq!(&map[..2], &[0x1f, 0x8b]);
        assert!(
            map.len() > 100,
            "SyncTeX map is implausibly small: {} bytes",
            map.len()
        );
        assert_eq!(
            build["source_revisions"],
            json!({"main.tex":2,"references.bib":1,"sections/introduction.tex":1,"figures/figure.png":1})
        );
        let build_id = build["id"].as_str().unwrap();
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/manuscripts/{id}/builds/{build_id}/pdf"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_TYPE], "application/pdf");
        let bytes = to_bytes(response.into_body(), 16 * 1024 * 1024)
            .await
            .unwrap();
        assert!(bytes.starts_with(b"%PDF-"));
        assert_eq!(
            bytes.as_ref(),
            shared.manuscripts.build_pdf(id, build_id).await.unwrap()
        );
        let (status, latest) = call(
            &app,
            "GET",
            &format!("/manuscripts/{id}/builds/latest"),
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(latest, build);
    }
    #[tokio::test]
    async fn source_export_contains_latex_and_binary_assets() {
        use std::io::Read;
        let shared = Arc::new(BibShared::open_in_memory().await.unwrap());
        let p = shared.manuscripts.create_project("Export").await.unwrap();
        shared
            .manuscripts
            .save_asset(&p.id, "figures/chart.png", vec![0, 137, 255], 0)
            .await
            .unwrap();
        let app = router().with_state(shared);
        let (status, body) = call(
            &app,
            "GET",
            &format!("/manuscripts/{}/export", p.id),
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(body["data_base64"].as_str().unwrap())
            .unwrap();
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        assert!(zip.by_name("main.tex").is_ok());
        assert!(zip.by_name("references.bib").is_ok());
        let mut image = vec![];
        zip.by_name("figures/chart.png")
            .unwrap()
            .read_to_end(&mut image)
            .unwrap();
        assert_eq!(image, vec![0, 137, 255]);
    }
    #[tokio::test]
    async fn build_artifact_is_raw_pdf_and_scoped_to_project() {
        let shared = Arc::new(BibShared::open_in_memory().await.unwrap());
        let p = shared
            .manuscripts
            .create_project("PDF project")
            .await
            .unwrap();
        let build = manuscript_core::Build {
            main_file: "main.tex".into(),
            id: "build-1".into(),
            status: "succeeded".into(),
            log: "compiled".into(),
            diagnostics: vec![],
            source_revisions: BTreeMap::from([("main.tex".into(), 1)]),
            created_at: chrono::Utc::now().to_rfc3339(),
            synctex: false,
        };
        shared
            .manuscripts
            .save_build(&p.id, &build, Some(b"%PDF-1.7\n".to_vec()))
            .await
            .unwrap();
        let app = router().with_state(shared);
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/manuscripts/{}/builds/build-1/pdf", p.id))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_TYPE], "application/pdf");
        assert_eq!(
            to_bytes(response.into_body(), 1024).await.unwrap().as_ref(),
            b"%PDF-1.7\n"
        );
        let (status, _) = call(
            &app,
            "GET",
            "/manuscripts/wrong-project/builds/build-1/pdf",
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, body) = call(
            &app,
            "GET",
            &format!("/manuscripts/{}/builds/latest", p.id),
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["source_revisions"]["main.tex"], 1);
    }
}

#[derive(Deserialize)]
struct AssetUpload {
    path: String,
    data_base64: String,
    expected_revision: u64,
}
async fn save_asset(
    State(s): Shared,
    Path(id): Path<String>,
    Json(b): Json<AssetUpload>,
) -> ApiResult {
    if b.data_base64.len() > 24 * 1024 * 1024 {
        return Err(Error::Invalid("asset exceeds 16 MiB".into()).into());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(&b.data_base64)
        .map_err(|_| Error::Invalid("invalid base64 asset".into()))?;
    value(
        s.manuscripts
            .save_asset(&id, &b.path, bytes, b.expected_revision)
            .await?,
    )
}
async fn delete_asset(
    State(s): Shared,
    Path(id): Path<String>,
    Json(b): Json<Remove>,
) -> ApiResult {
    s.manuscripts
        .delete_asset(&id, &b.path, b.expected_revision)
        .await?;
    value(json!({"deleted":true}))
}
#[derive(Deserialize)]
struct AssetPath {
    path: String,
}
async fn asset_bytes(
    State(s): Shared,
    Path(id): Path<String>,
    Query(b): Query<AssetPath>,
) -> Result<Response, ApiError> {
    let bytes = s.manuscripts.asset_bytes(&id, &b.path).await?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream"),
            (header::CONTENT_DISPOSITION, "attachment"),
            (header::CACHE_CONTROL, "private, no-store"),
        ],
        bytes,
    )
        .into_response())
}

async fn export(State(s): Shared, Path(id): Path<String>) -> ApiResult {
    let (snapshot, _) =
        bib_base::manuscript_citations::compile_snapshot(&s.manuscripts, &s.bib, &id).await?;
    let data = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, String> {
        use std::io::Write;
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (path, bytes) in snapshot.files {
            zip.start_file(path, options).map_err(|e| e.to_string())?;
            zip.write_all(&bytes).map_err(|e| e.to_string())?;
        }
        Ok(zip.finish().map_err(|e| e.to_string())?.into_inner())
    })
    .await
    .map_err(|e| Error::Invalid(e.to_string()))?
    .map_err(Error::Invalid)?;
    value(
        json!({"filename":"manuscript-source.zip","data_base64":base64::engine::general_purpose::STANDARD.encode(data)}),
    )
}
