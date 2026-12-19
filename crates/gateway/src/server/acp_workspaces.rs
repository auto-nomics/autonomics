//! ACP workspace REST API (`/api/v1/acp/workspaces/*`).
//!
//! A workspace is the directory a harness session runs in. These routes
//! list and change workspaces, and give a file panel what it needs inside
//! one: listings, previews, downloads, and the light writes the workspace
//! allows. Every path goes through the workspace's sandbox: nothing outside
//! its directory is reachable, and its protected paths refuse changes.

use axum::Json;
use axum::Router;
use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use axum::routing::{get, post};
use futures::{StreamExt, TryStreamExt};
use local_fs::LocalFsError;
use serde::{Deserialize, Serialize};

use super::acp::map_err as acp_err;
use super::error::{GatewayError, GatewayResult};
use super::state::GatewayState;

/// The cap on one uploaded file. The workspace enforces it too; this only
/// lets the body past axum's default limit so the caller gets the typed error.
const MAX_UPLOAD_BYTES: usize = 256 * 1024 * 1024;
const MAX_TEXT_BYTES: usize = 1024 * 1024;
// Workspace stores are instantiated per request. Serialize conditional edits
// across requests, including when two workspaces point at the same root.
static FILE_EDIT_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(super) fn routes() -> Router<GatewayState> {
    Router::new()
        .route(
            "/acp/workspaces",
            get(list_workspaces).post(create_workspace),
        )
        .route(
            "/acp/workspaces/{id}",
            get(get_workspace)
                .patch(update_workspace)
                .delete(delete_workspace),
        )
        .route("/acp/workspaces/{id}/worktrees", post(create_worktree))
        .route("/acp/workspaces/{id}/clean", post(clean_work))
        .route("/acp/workspaces/{id}/outputs", get(list_outputs))
        .route("/acp/workspaces/{id}/git", get(get_git))
        .route("/acp/workspaces/{id}/git/diff", get(get_git_diff))
        .route("/acp/workspaces/{id}/git/history", get(get_git_history))
        .route(
            "/acp/workspaces/{id}/files",
            get(list_files).delete(delete_file),
        )
        .route(
            "/acp/workspaces/{id}/files/upload",
            post(upload_file).layer(DefaultBodyLimit::max(MAX_UPLOAD_BYTES)),
        )
        .route("/acp/workspaces/{id}/files/rename", post(rename_file))
        .route("/acp/workspaces/{id}/dirs", post(create_dir))
        .route(
            "/acp/workspaces/{id}/file",
            get(get_file)
                .put(save_text_file)
                .layer(DefaultBodyLimit::max(12 * MAX_TEXT_BYTES + 1024)),
        )
        .route("/acp/host-directories", get(list_host_directories))
}

/// A workspace with how many sessions were opened in it.
#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub(crate) struct WorkspaceView {
    #[serde(flatten)]
    pub workspace: acp::Workspace,
    pub session_count: usize,
}

/// One entry of a workspace directory listing.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub(crate) struct WorkspaceFileEntry {
    /// Path relative to the workspace root, without a leading slash.
    pub path: String,
    pub is_dir: bool,
    /// `0` for a directory.
    pub len: u64,
    /// How many entries a directory holds; `None` for a file.
    pub children: Option<usize>,
    /// Modification time in milliseconds since the Unix epoch.
    pub modified_at: Option<i64>,
    /// Whether the file panel may rename, delete or write through this entry.
    /// A protected path is listed but not writable.
    pub writable: bool,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct ListWorkspacesQuery {
    #[serde(default)]
    pub include_archived: bool,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct PathQuery {
    /// Path relative to the workspace root; the root when left out.
    #[serde(default)]
    pub path: Option<String>,
    /// Scan this directory and its descendants for matching file paths.
    pub search: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct DeleteFileQuery {
    #[serde(default)]
    pub path: Option<String>,
    /// Remove a directory that still has entries.
    #[serde(default)]
    pub recursive: bool,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct UploadQuery {
    /// The file to write. Missing parent directories are created.
    #[serde(default)]
    pub path: Option<String>,
    /// Replace the file when one is there.
    #[serde(default)]
    pub overwrite: bool,
}

#[derive(Debug, Default, Deserialize, utoipa::ToSchema)]
pub(crate) struct RenameFileRequest {
    pub from: String,
    pub to: String,
    /// Replace the file at `to`, or remove an empty directory there.
    #[serde(default)]
    pub overwrite: bool,
}

#[derive(Debug, Default, Deserialize, utoipa::ToSchema)]
pub(crate) struct CreateDirRequest {
    pub path: String,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct DeleteWorkspaceQuery {
    /// Remove a managed workspace's directory. A local workspace's directory
    /// is never removed.
    #[serde(default)]
    pub delete_files: bool,
    /// Remove a worktree although it has uncommitted changes.
    #[serde(default)]
    pub force: bool,
    /// Also delete a worktree's branch.
    #[serde(default)]
    pub delete_branch: bool,
}

/// A workspace file operation's failure, with the status a client acts on.
fn fs_err(error: LocalFsError) -> GatewayError {
    let (status, code) = match &error {
        LocalFsError::Protected(_) => (StatusCode::FORBIDDEN, "protected_path"),
        LocalFsError::NotFound(_) => (StatusCode::NOT_FOUND, "not_found"),
        LocalFsError::AlreadyExists(_) => (StatusCode::CONFLICT, "already_exists"),
        LocalFsError::NotEmpty(_) => (StatusCode::CONFLICT, "not_empty"),
        LocalFsError::IsDirectory(_) | LocalFsError::NotDirectory(_) => {
            (StatusCode::CONFLICT, "wrong_kind")
        }
        LocalFsError::TooLarge { .. } => (StatusCode::PAYLOAD_TOO_LARGE, "too_large"),
        LocalFsError::InvalidPath(..) => (StatusCode::BAD_REQUEST, "invalid_path"),
        LocalFsError::PermissionDenied(_) => (StatusCode::FORBIDDEN, "permission_denied"),
        LocalFsError::Upload(..) | LocalFsError::Io(_) => {
            (StatusCode::INTERNAL_SERVER_ERROR, "io_error")
        }
    };
    GatewayError::Coded(status, code, error.to_string())
}

fn path_of(query: &Option<String>) -> String {
    query
        .as_deref()
        .map(str::trim)
        .unwrap_or_default()
        .to_owned()
}

fn to_millis(time: Option<std::time::SystemTime>) -> Option<i64> {
    time?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_millis() as i64)
}

/// The content type of a file by its extension; `application/octet-stream`
/// for anything unknown.
fn content_type_of(path: &str) -> &'static str {
    match path
        .rsplit('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "txt" | "log" | "md" | "csv" | "tsv" | "json" | "yaml" | "yml" | "toml" | "rs" | "py"
        | "r" | "sh" | "js" | "ts" | "tsx" | "html" | "xml" => "text/plain; charset=utf-8",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" | "oga" => "audio/ogg",
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        "flac" => "audio/flac",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/acp/workspaces",
    tag = "acp",
    params(("include_archived" = Option<bool>, Query, description = "Also return archived workspaces")),
    responses((status = 200, body = Vec<WorkspaceView>))
)]
pub(crate) async fn list_workspaces(
    State(state): State<GatewayState>,
    Query(query): Query<ListWorkspacesQuery>,
) -> GatewayResult<Json<Vec<WorkspaceView>>> {
    let service = state.acp.workspaces();
    let (workspaces, counts) = tokio::try_join!(
        service.list(query.include_archived),
        service.session_counts()
    )
    .map_err(acp_err)?;
    Ok(Json(
        workspaces
            .into_iter()
            .map(|workspace| WorkspaceView {
                session_count: counts.get(&workspace.id).copied().unwrap_or(0),
                workspace,
            })
            .collect(),
    ))
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/workspaces",
    tag = "acp",
    request_body = acp::CreateWorkspaceInput,
    responses((status = 201, body = acp::Workspace))
)]
pub(crate) async fn create_workspace(
    State(state): State<GatewayState>,
    Json(req): Json<acp::CreateWorkspaceInput>,
) -> GatewayResult<(StatusCode, Json<acp::Workspace>)> {
    let workspace = state.acp.workspaces().create(&req).await.map_err(acp_err)?;
    Ok((StatusCode::CREATED, Json(workspace)))
}

#[utoipa::path(
    get,
    path = "/api/v1/acp/workspaces/{id}",
    tag = "acp",
    params(("id" = String, Path, description = "Workspace ID")),
    responses((status = 200, body = acp::Workspace))
)]
pub(crate) async fn get_workspace(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
) -> GatewayResult<Json<acp::Workspace>> {
    Ok(Json(
        state.acp.workspaces().get(&id).await.map_err(acp_err)?,
    ))
}

#[utoipa::path(
    patch,
    path = "/api/v1/acp/workspaces/{id}",
    tag = "acp",
    params(("id" = String, Path, description = "Workspace ID")),
    request_body = acp::UpdateWorkspaceInput,
    responses((status = 200, body = acp::Workspace))
)]
pub(crate) async fn update_workspace(
    Path(id): Path<String>,
    State(state): State<GatewayState>,
    Json(req): Json<acp::UpdateWorkspaceInput>,
) -> GatewayResult<Json<acp::Workspace>> {
    Ok(Json(
        state
            .acp
            .workspaces()
            .update(&id, &req)
            .await
            .map_err(acp_err)?,
    ))
}

#[utoipa::path(
    delete,
    path = "/api/v1/acp/workspaces/{id}",
    tag = "acp",
    params(
        ("id" = String, Path, description = "Workspace ID"),
        ("delete_files" = Option<bool>, Query, description = "Remove a managed workspace's directory"),
        ("force" = Option<bool>, Query, description = "Discard uncommitted changes in a worktree"),
        ("delete_branch" = Option<bool>, Query, description = "Also delete a worktree's branch"),
    ),
    responses((status = 204, description = "Workspace deleted"))
)]
pub(crate) async fn delete_workspace(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
    Query(query): Query<DeleteWorkspaceQuery>,
) -> GatewayResult<StatusCode> {
    state
        .acp
        .delete_workspace(
            &id,
            &acp::DeleteWorkspaceOptions {
                delete_files: query.delete_files,
                force: query.force,
                delete_branch: query.delete_branch,
            },
        )
        .await
        .map_err(acp_err)?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/workspaces/{id}/worktrees",
    tag = "acp",
    params(("id" = String, Path, description = "The workspace in a Git repository")),
    request_body = acp::CreateWorktreeInput,
    responses((status = 201, body = acp::Workspace))
)]
pub(crate) async fn create_worktree(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
    Json(req): Json<acp::CreateWorktreeInput>,
) -> GatewayResult<(StatusCode, Json<acp::Workspace>)> {
    let workspace = state
        .acp
        .workspaces()
        .create_worktree(&id, &req)
        .await
        .map_err(acp_err)?;
    Ok((StatusCode::CREATED, Json(workspace)))
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/workspaces/{id}/clean",
    tag = "acp",
    params(("id" = String, Path, description = "Managed workspace ID")),
    responses((status = 204, description = "The work directory is empty"))
)]
pub(crate) async fn clean_work(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
) -> GatewayResult<StatusCode> {
    state
        .acp
        .workspaces()
        .clean_work(&id)
        .await
        .map_err(acp_err)?;
    state
        .acp
        .workspaces()
        .announce_files_changed(&state.acp.workspaces().get(&id).await.map_err(acp_err)?);
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    get,
    path = "/api/v1/acp/workspaces/{id}/outputs",
    tag = "acp",
    params(("id" = String, Path, description = "Managed workspace ID")),
    responses((status = 200, body = acp::WorkspaceOutput))
)]
pub(crate) async fn list_outputs(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
) -> GatewayResult<Json<acp::WorkspaceOutput>> {
    Ok(Json(
        state.acp.workspaces().outputs(&id).await.map_err(acp_err)?,
    ))
}

#[utoipa::path(
    get,
    path = "/api/v1/acp/workspaces/{id}/git",
    tag = "acp",
    params(("id" = String, Path, description = "Workspace ID")),
    responses((status = 200, body = Option<acp::GitInfo>))
)]
pub(crate) async fn get_git(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
) -> GatewayResult<Json<Option<acp::GitInfo>>> {
    Ok(Json(
        state
            .acp
            .workspaces()
            .git_info(&id)
            .await
            .map_err(acp_err)?,
    ))
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct DiffQuery {
    /// One file's diff instead of the list of changed files.
    #[serde(default)]
    pub path: Option<String>,
    /// Which two versions of the file to compare; `all` when missing.
    #[serde(default)]
    pub side: Option<acp::GitDiffSide>,
}

/// The changed files of a working tree, or one file's unified diff.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct GitDiffResponse {
    #[serde(flatten)]
    pub summary: acp::GitDiffSummary,
    /// The unified diff of `path` when one was asked for and the file is tracked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff: Option<String>,
}

#[utoipa::path(
    get,
    path = "/api/v1/acp/workspaces/{id}/git/diff",
    tag = "acp",
    params(
        ("id" = String, Path, description = "Workspace ID"),
        ("path" = Option<String>, Query, description = "One file's unified diff"),
        ("side" = Option<acp::GitDiffSide>, Query, description = "Which two versions of the file to compare"),
    ),
    responses((status = 200, body = Option<GitDiffResponse>))
)]
pub(crate) async fn get_git_diff(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
    Query(query): Query<DiffQuery>,
) -> GatewayResult<Json<Option<GitDiffResponse>>> {
    let workspace = state.acp.workspaces().get(&id).await.map_err(acp_err)?;
    let root = std::path::Path::new(&workspace.root_path);
    let summary = match acp::workspace::git::git_diff_summary(root)
        .await
        .map_err(acp_err)?
    {
        Some(summary) => summary,
        None => return Ok(Json(None)),
    };
    let diff = match path_of(&query.path) {
        path if path.is_empty() => None,
        path => {
            acp::workspace::git::git_file_diff(
                root,
                &path,
                query.side.unwrap_or(acp::GitDiffSide::All),
            )
        }
        .await
        .map_err(acp_err)?,
    };
    Ok(Json(Some(GitDiffResponse { summary, diff })))
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct HistoryQuery {
    /// How many commits to return, clamped by the backend.
    #[serde(default)]
    pub limit: Option<usize>,
}

#[utoipa::path(
    get,
    path = "/api/v1/acp/workspaces/{id}/git/history",
    tag = "acp",
    params(
        ("id" = String, Path, description = "Workspace ID"),
        ("limit" = Option<usize>, Query, description = "Maximum number of commits"),
    ),
    responses((status = 200, body = Option<acp::GitHistory>))
)]
pub(crate) async fn get_git_history(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
    Query(query): Query<HistoryQuery>,
) -> GatewayResult<Json<Option<acp::GitHistory>>> {
    let workspace = state.acp.workspaces().get(&id).await.map_err(acp_err)?;
    let root = std::path::Path::new(&workspace.root_path);
    Ok(Json(
        acp::workspace::git::git_history(root, query.limit)
            .await
            .map_err(acp_err)?,
    ))
}

#[utoipa::path(
    get,
    path = "/api/v1/acp/workspaces/{id}/files",
    tag = "acp",
    params(
        ("id" = String, Path, description = "Workspace ID"),
        ("path" = Option<String>, Query, description = "Directory relative to the workspace root"),
        ("search" = Option<String>, Query, description = "Case-insensitive substring of a file path, up to 40 recursive matches"),
    ),
    responses((status = 200, body = Vec<WorkspaceFileEntry>))
)]
pub(crate) async fn list_files(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
    Query(query): Query<PathQuery>,
) -> GatewayResult<Json<Vec<WorkspaceFileEntry>>> {
    let workspace = state.acp.workspaces().get(&id).await.map_err(acp_err)?;
    let files = state.acp.workspaces().files(&workspace).map_err(acp_err)?;
    let dir = path_of(&query.path);
    if let Some(search) = query.search {
        let search = search.to_lowercase();
        let mut pending = std::collections::VecDeque::from([dir]);
        let mut matches = Vec::new();
        // Visit shallow paths first and bound the work for broad queries.
        for scanned in 0..2048 {
            let Some(dir) = pending.pop_front() else {
                break;
            };
            let entries = match files.list(&dir).await {
                Ok(entries) => entries,
                Err(error) if scanned == 0 => return Err(fs_err(error)),
                Err(_) => continue,
            };
            for entry in entries {
                if entry.path.split('/').any(|part| part == ".git") {
                    continue;
                }
                if entry.is_dir {
                    pending.push_back(entry.path);
                } else if entry.path.to_lowercase().contains(&search) {
                    matches.push(WorkspaceFileEntry {
                        writable: files.check_writable(&entry.path).is_ok(),
                        path: entry.path,
                        is_dir: false,
                        len: entry.len,
                        children: None,
                        modified_at: to_millis(entry.modified),
                    });
                    if matches.len() == 40 {
                        return Ok(Json(matches));
                    }
                }
            }
        }
        return Ok(Json(matches));
    }
    let entries = files.list(&dir).await.map_err(fs_err)?;
    let mut out = Vec::with_capacity(entries.len());
    for entry in entries {
        let writable = files.check_writable(&entry.path).is_ok();
        // A folder shows how many items it holds where a file shows its size.
        // A folder that cannot be read is still listed, without a count.
        let children = if entry.is_dir {
            files
                .list(&entry.path)
                .await
                .ok()
                .map(|inside| inside.len())
        } else {
            None
        };
        out.push(WorkspaceFileEntry {
            writable,
            path: entry.path,
            is_dir: entry.is_dir,
            len: entry.len,
            children,
            modified_at: to_millis(entry.modified),
        });
    }
    Ok(Json(out))
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct FileQuery {
    /// The file to read, relative to the workspace root.
    #[serde(default)]
    pub path: Option<String>,
}

#[utoipa::path(
    get,
    path = "/api/v1/acp/workspaces/{id}/file",
    tag = "acp",
    params(
        ("id" = String, Path, description = "Workspace ID"),
        ("path" = String, Query, description = "File relative to the workspace root"),
    ),
    responses((status = 200, description = "The file's bytes"))
)]
pub(crate) async fn get_file(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
    Query(query): Query<FileQuery>,
) -> GatewayResult<Response> {
    let workspace = state.acp.workspaces().get(&id).await.map_err(acp_err)?;
    let files = state.acp.workspaces().files(&workspace).map_err(acp_err)?;
    let path = path_of(&query.path);
    let (len, stream) = files
        .store()
        .read_full_stream(&path)
        .await
        .map_err(fs_err)?;
    let mut response = Response::builder()
        .header(header::CONTENT_TYPE, content_type_of(&path))
        .header(header::CONTENT_LENGTH, len);
    // A name outside ASCII cannot go in this header without encoding; the
    // client already has the path.
    if let Some(name) = path.rsplit('/').next()
        && name.is_ascii()
    {
        response = response.header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{}\"", name.replace('"', "")),
        );
    }
    let body = Body::from_stream(stream.map_err(|error| std::io::Error::other(error.to_string())));
    response
        .body(body)
        .map_err(|error| GatewayError::Message(format!("build response: {error}")))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct SaveTextFile {
    /// The exact UTF-8 content read when opening the editor.
    original: String,
    text: String,
}

#[utoipa::path(
    put,
    path = "/api/v1/acp/workspaces/{id}/file",
    tag = "acp",
    params(
        ("id" = String, Path, description = "Workspace ID"),
        ("path" = String, Query, description = "File relative to the workspace root"),
    ),
    request_body = SaveTextFile,
    responses(
        (status = 204, description = "Text saved"),
        (status = 412, description = "The file changed or was removed"),
        (status = 413, description = "The file exceeds the edit size limit"),
    )
)]
pub(crate) async fn save_text_file(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
    Query(query): Query<FileQuery>,
    Json(edit): Json<SaveTextFile>,
) -> GatewayResult<StatusCode> {
    let path = path_of(&query.path);
    if edit.original.len().max(edit.text.len()) > MAX_TEXT_BYTES {
        return Err(fs_err(LocalFsError::TooLarge {
            path,
            limit: MAX_TEXT_BYTES as u64,
        }));
    }
    if edit.original.contains('\0') || edit.text.contains('\0') {
        return Err(GatewayError::Coded(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_text",
            "A text file cannot contain null bytes".to_owned(),
        ));
    }
    let _guard = FILE_EDIT_LOCK.lock().await;
    let workspace = state.acp.workspaces().get(&id).await.map_err(acp_err)?;
    let files = state.acp.workspaces().files(&workspace).map_err(acp_err)?;
    files.check_writable(&path).map_err(fs_err)?;
    let saved = files
        .store()
        .compare_exchange_bytes(
            &path,
            Some(edit.original.as_bytes()),
            edit.text.into_bytes(),
        )
        .await
        .map_err(fs_err)?;
    if !saved {
        return Err(GatewayError::Coded(
            StatusCode::PRECONDITION_FAILED,
            "file_changed",
            "The file changed or was removed after it was opened".to_owned(),
        ));
    }
    state.acp.workspaces().announce_files_changed(&workspace);
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/workspaces/{id}/files/upload",
    tag = "acp",
    params(
        ("id" = String, Path, description = "Workspace ID"),
        ("path" = String, Query, description = "The file to write; missing parents are created"),
        ("overwrite" = Option<bool>, Query, description = "Replace an existing file"),
    ),
    request_body(content = Vec<u8>, description = "The file's bytes"),
    responses((status = 201, body = WorkspaceFileEntry))
)]
pub(crate) async fn upload_file(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
    Query(query): Query<UploadQuery>,
    body: Body,
) -> GatewayResult<(StatusCode, Json<WorkspaceFileEntry>)> {
    let workspace = state.acp.workspaces().get(&id).await.map_err(acp_err)?;
    let files = state.acp.workspaces().files(&workspace).map_err(acp_err)?;
    let path = path_of(&query.path);
    if path.is_empty() {
        return Err(GatewayError::Coded(
            StatusCode::BAD_REQUEST,
            "invalid_path",
            "`path` names the file to write".to_owned(),
        ));
    }
    let entry = files
        .upload(&path, body.into_data_stream(), query.overwrite)
        .await
        .map_err(fs_err)?;
    state.acp.workspaces().announce_files_changed(&workspace);
    Ok((
        StatusCode::CREATED,
        Json(WorkspaceFileEntry {
            writable: true,
            path: entry.path,
            is_dir: entry.is_dir,
            len: entry.len,
            children: None,
            modified_at: to_millis(entry.modified),
        }),
    ))
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/workspaces/{id}/files/rename",
    tag = "acp",
    params(("id" = String, Path, description = "Workspace ID")),
    request_body = RenameFileRequest,
    responses((status = 204, description = "The entry was moved"))
)]
pub(crate) async fn rename_file(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
    Json(req): Json<RenameFileRequest>,
) -> GatewayResult<StatusCode> {
    let workspace = state.acp.workspaces().get(&id).await.map_err(acp_err)?;
    let files = state.acp.workspaces().files(&workspace).map_err(acp_err)?;
    // The rename is a directory operation on the blocking pool, off the
    // async workers.
    tokio::task::spawn_blocking(move || {
        files.rename(req.from.trim(), req.to.trim(), req.overwrite)
    })
    .await
    .map_err(|error| GatewayError::Message(format!("rename task: {error}")))?
    .map_err(fs_err)?;
    state.acp.workspaces().announce_files_changed(&workspace);
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    delete,
    path = "/api/v1/acp/workspaces/{id}/files",
    tag = "acp",
    params(
        ("id" = String, Path, description = "Workspace ID"),
        ("path" = String, Query, description = "The file or directory to remove"),
        ("recursive" = Option<bool>, Query, description = "Remove a directory that still has entries"),
    ),
    responses((status = 204, description = "The entry was removed, or was not there"))
)]
pub(crate) async fn delete_file(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
    Query(query): Query<DeleteFileQuery>,
) -> GatewayResult<StatusCode> {
    let workspace = state.acp.workspaces().get(&id).await.map_err(acp_err)?;
    let files = state.acp.workspaces().files(&workspace).map_err(acp_err)?;
    let path = path_of(&query.path);
    if path.is_empty() {
        return Err(GatewayError::Coded(
            StatusCode::BAD_REQUEST,
            "invalid_path",
            "`path` names the entry to remove".to_owned(),
        ));
    }
    files.delete(&path, query.recursive).await.map_err(fs_err)?;
    state.acp.workspaces().announce_files_changed(&workspace);
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/workspaces/{id}/dirs",
    tag = "acp",
    params(("id" = String, Path, description = "Workspace ID")),
    request_body = CreateDirRequest,
    responses((status = 204, description = "The directory exists"))
)]
pub(crate) async fn create_dir(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
    Json(req): Json<CreateDirRequest>,
) -> GatewayResult<StatusCode> {
    let workspace = state.acp.workspaces().get(&id).await.map_err(acp_err)?;
    let files = state.acp.workspaces().files(&workspace).map_err(acp_err)?;
    let path = req.path.trim().to_owned();
    if path.is_empty() {
        return Err(GatewayError::Status(
            StatusCode::BAD_REQUEST,
            "`path` names the directory to create".to_owned(),
        ));
    }
    tokio::task::spawn_blocking(move || files.create_dir(&path))
        .await
        .map_err(|error| GatewayError::Message(format!("mkdir task: {error}")))?
        .map_err(fs_err)?;
    state.acp.workspaces().announce_files_changed(&workspace);
    Ok(StatusCode::NO_CONTENT)
}

/// One entry inside a host directory, as a path picker lists it.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub(crate) struct HostDirectoryEntry {
    /// Absolute path.
    pub path: String,
    pub name: String,
    pub is_dir: bool,
    /// The entry exists but cannot be opened by this process.
    pub readable: bool,
}

/// One host directory, for choosing a local file or folder.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct HostDirectory {
    /// The directory asked for, with symlinks resolved when it exists.
    pub path: String,
    /// `None` at the filesystem root.
    pub parent: Option<String>,
    /// Entries, by name, hidden ones only when asked for.
    pub entries: Vec<HostDirectoryEntry>,
    /// The signed-in user's home directory.
    pub home: String,
    /// Whether more entries exist than are listed.
    pub truncated: bool,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct HostDirectoryQuery {
    /// The directory to list; the home directory when left out.
    #[serde(default)]
    pub path: Option<String>,
    /// Also list entries whose name starts with a dot.
    #[serde(default)]
    pub hidden: bool,
    /// Also list files, not just subfolders.
    #[serde(default)]
    pub files: bool,
    /// At most this many entries (default 500, at most 5000).
    #[serde(default)]
    pub limit: Option<usize>,
}

fn list_directory(query: HostDirectoryQuery, home: String) -> std::io::Result<HostDirectory> {
    // `~` and `~/rest` name the home directory; anything else is a plain path.
    let raw = query.path.unwrap_or_default();
    let raw = raw.trim();
    let path = match raw.strip_prefix('~') {
        Some("") | None if raw.is_empty() || raw == "~" => std::path::PathBuf::from(&home),
        Some(rest) => std::path::PathBuf::from(&home).join(rest.strip_prefix('/').unwrap_or(rest)),
        None => std::path::PathBuf::from(raw),
    };
    let path = path.canonicalize()?;
    let limit = query.limit.unwrap_or(500).min(5000);
    let mut entries: Vec<std::fs::DirEntry> = std::fs::read_dir(&path)?
        .flatten()
        .filter(|entry| query.hidden || !entry.file_name().to_string_lossy().starts_with('.'))
        .collect();
    // One sort by name serves both the listing and the cut-off count.
    entries.sort_by_key(|entry| entry.file_name());
    let matching = entries
        .iter()
        .filter(|entry| query.files || entry.path().is_dir())
        .collect::<Vec<_>>();
    let total = matching.len();
    let entries = matching
        .into_iter()
        .take(limit)
        .map(|entry| {
            let is_dir = entry.path().is_dir();
            let readable = if is_dir {
                std::fs::read_dir(entry.path()).is_ok()
            } else {
                std::fs::File::open(entry.path()).is_ok()
            };
            HostDirectoryEntry {
                readable,
                is_dir,
                name: entry.file_name().to_string_lossy().into_owned(),
                path: entry.path().display().to_string(),
            }
        })
        .collect();
    Ok(HostDirectory {
        path: path.display().to_string(),
        parent: path.parent().map(|parent| parent.display().to_string()),
        entries,
        home,
        truncated: total > limit,
    })
}

#[utoipa::path(
    get,
    path = "/api/v1/acp/host-directories",
    tag = "acp",
    params(
        ("path" = Option<String>, Query, description = "Directory to list; the home directory when left out"),
        ("hidden" = Option<bool>, Query, description = "Also list dot-entries"),
        ("files" = Option<bool>, Query, description = "Also list files, not just subfolders"),
        ("limit" = Option<usize>, Query, description = "At most this many entries (default 500, at most 5000)"),
    ),
    responses(
        (status = 200, body = HostDirectory),
        (status = 404, description = "No such directory"),
        (status = 403, description = "The directory cannot be read by this process"),
    )
)]
/// List the entries of a host directory, so a file or folder can be chosen in a
/// browser. Names only: nothing is read from files or folders themselves.
pub(crate) async fn list_host_directories(
    Query(query): Query<HostDirectoryQuery>,
) -> GatewayResult<Json<HostDirectory>> {
    let home = std::env::var("HOME").unwrap_or_default();
    let directory = tokio::task::spawn_blocking(move || list_directory(query, home))
        .await
        .map_err(|error| GatewayError::Message(format!("list directory: {error}")))?;
    match directory {
        Ok(directory) => Ok(Json(directory)),
        Err(error) => {
            let status = match error.kind() {
                std::io::ErrorKind::NotFound => StatusCode::NOT_FOUND,
                std::io::ErrorKind::PermissionDenied => StatusCode::FORBIDDEN,
                _ => StatusCode::INTERNAL_SERVER_ERROR,
            };
            Err(GatewayError::Status(
                status,
                format!("list directory: {error}"),
            ))
        }
    }
}
