//! Git routes of a workspace (`/api/v1/acp/workspaces/{id}/git/*`).
//!
//! They give the source control view everything it shows and everything it
//! can do: the index and working tree, references, the stash, commit
//! details, and the operations that change any of them. Every operation
//! reloads the workspace's file panels afterwards, since the files changed.

use axum::Json;
use axum::Router;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::StatusCode;
use axum::routing::{delete, get, patch, post};
use serde::{Deserialize, Serialize};

use super::acp::map_err as acp_err;
use super::error::GatewayResult;
use super::state::GatewayState;

type GitResult<T> = GatewayResult<Json<T>>;

pub(super) fn routes() -> Router<GatewayState> {
    Router::new()
        .route("/acp/workspaces/{id}/git/refs", get(list_refs))
        .route("/acp/workspaces/{id}/git/stash", get(list_stash))
        .route("/acp/workspaces/{id}/git/commit", get(get_commit))
        .route("/acp/workspaces/{id}/git/commit/diff", get(get_commit_diff))
        .route("/acp/workspaces/{id}/git/changes/{action}", post(change))
        .route("/acp/workspaces/{id}/git/ignore", post(ignore))
        .route("/acp/workspaces/{id}/git/commit", post(commit))
        .route("/acp/workspaces/{id}/git/undo-commit", post(undo_commit))
        .route("/acp/workspaces/{id}/git/push", post(push))
        .route("/acp/workspaces/{id}/git/publish", post(publish))
        .route("/acp/workspaces/{id}/git/pull", post(pull))
        .route("/acp/workspaces/{id}/git/fetch", post(fetch))
        .route("/acp/workspaces/{id}/git/sync", post(sync))
        .route("/acp/workspaces/{id}/git/checkout", post(checkout))
        .route(
            "/acp/workspaces/{id}/git/branches",
            post(create_branch)
                .patch(rename_branch)
                .delete(delete_branch),
        )
        .route(
            "/acp/workspaces/{id}/git/tags",
            post(create_tag).delete(delete_tag),
        )
        .route("/acp/workspaces/{id}/git/merge", post(merge))
        .route("/acp/workspaces/{id}/git/rebase", post(rebase))
        .route("/acp/workspaces/{id}/git/cherry-pick", post(cherry_pick))
        .route("/acp/workspaces/{id}/git/progress", post(progress))
        .route(
            "/acp/workspaces/{id}/git/stash",
            post(stash_push).delete(stash_drop),
        )
        .route("/acp/workspaces/{id}/git/stash/apply", post(stash_apply))
        .route("/acp/workspaces/{id}/git/init", post(init))
        .route(
            "/acp/workspaces/{id}/git/remotes",
            post(add_remote).delete(remove_remote),
        )
}

/// The root of the workspace `id`, or the error of a workspace that is gone.
async fn root(
    state: &GatewayState,
    id: &str,
) -> Result<std::path::PathBuf, super::error::GatewayError> {
    let workspace = state.acp.workspaces().get(id).await.map_err(acp_err)?;
    Ok(std::path::PathBuf::from(&workspace.root_path))
}

/// Announces that the workspace's files changed, after an operation.
async fn files_changed(state: &GatewayState, id: &str) {
    if let Ok(workspace) = state.acp.workspaces().get(id).await {
        state.acp.workspaces().announce_files_changed(&workspace);
    }
}

fn ok<T>(value: T) -> GatewayResult<Json<T>> {
    Ok(Json(value))
}

/// What `git` printed after a merge, rebase or cherry-pick.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct GitOutput {
    pub output: String,
}

#[derive(Debug, Default, Deserialize, utoipa::ToSchema)]
pub(crate) struct ChangeRequest {
    /// Paths relative to the working tree. Empty means every path.
    #[serde(default)]
    pub paths: Vec<String>,
}

#[derive(Debug, Default, Deserialize, utoipa::ToSchema)]
pub(crate) struct ReferenceRequest {
    pub reference: String,
}

#[derive(Debug, Default, Deserialize, utoipa::ToSchema)]
pub(crate) struct SyncRequest {
    /// Rebase instead of merging when pulling.
    #[serde(default)]
    pub rebase: bool,
}

#[derive(Debug, Default, Deserialize, utoipa::ToSchema)]
pub(crate) struct PublishRequest {
    /// The remote to publish to; the first one when missing.
    #[serde(default)]
    pub remote: Option<String>,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub(crate) struct ProgressRequest {
    pub action: acp::ProgressAction,
}

#[derive(Debug, Default, Deserialize, utoipa::ToSchema)]
pub(crate) struct StashApplyRequest {
    /// The entry to apply; the most recent one when missing.
    #[serde(default)]
    pub index: Option<usize>,
    /// Remove the entry afterwards ("Pop Stash").
    #[serde(default)]
    pub drop: bool,
}

#[derive(Debug, Default, Deserialize, utoipa::ToSchema)]
pub(crate) struct StashDropQuery {
    #[serde(default)]
    pub index: Option<usize>,
}

#[derive(Debug, Default, Deserialize, utoipa::ToSchema)]
pub(crate) struct InitRequest {
    /// The name of the first branch; `main` when missing.
    #[serde(default)]
    pub branch: Option<String>,
}

#[derive(Debug, Default, Deserialize, utoipa::ToSchema)]
pub(crate) struct RemoteRequest {
    pub name: String,
    pub url: String,
}

#[derive(Debug, Default, Deserialize, utoipa::ToSchema)]
pub(crate) struct RenameRequest {
    /// The branch to rename.
    pub name: String,
    pub new_name: String,
}

#[derive(Debug, Default, Deserialize, utoipa::ToSchema)]
pub(crate) struct CommitDiffQuery {
    /// A commit, tag or branch.
    pub reference: String,
    /// The file to diff.
    #[serde(default)]
    pub path: String,
}

#[utoipa::path(
    get,
    path = "/api/v1/acp/workspaces/{id}/git/refs",
    tag = "acp",
    params(("id" = String, Path, description = "Workspace ID")),
    responses((status = 200, body = acp::GitRefs))
)]
async fn list_refs(
    State(state): State<GatewayState>,
    AxumPath(id): AxumPath<String>,
) -> GitResult<acp::GitRefs> {
    let root = root(&state, &id).await?;
    ok(acp::workspace::git_ops::list_refs(&root)
        .await
        .map_err(acp_err)?)
}

#[utoipa::path(
    get,
    path = "/api/v1/acp/workspaces/{id}/git/stash",
    tag = "acp",
    params(("id" = String, Path, description = "Workspace ID")),
    responses((status = 200, body = Vec<acp::GitStashEntry>))
)]
async fn list_stash(
    State(state): State<GatewayState>,
    AxumPath(id): AxumPath<String>,
) -> GitResult<Vec<acp::GitStashEntry>> {
    let root = root(&state, &id).await?;
    ok(acp::workspace::git_ops::list_stash(&root)
        .await
        .map_err(acp_err)?)
}

#[utoipa::path(
    get,
    path = "/api/v1/acp/workspaces/{id}/git/commit",
    tag = "acp",
    params(
        ("id" = String, Path, description = "Workspace ID"),
        ("reference" = String, Query, description = "A commit, tag or branch"),
    ),
    responses((status = 200, body = acp::GitCommitDetail))
)]
async fn get_commit(
    State(state): State<GatewayState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<CommitDiffQuery>,
) -> GitResult<acp::GitCommitDetail> {
    let root = root(&state, &id).await?;
    ok(
        acp::workspace::git_ops::commit_detail(&root, &query.reference)
            .await
            .map_err(acp_err)?,
    )
}

#[utoipa::path(
    get,
    path = "/api/v1/acp/workspaces/{id}/git/commit/diff",
    tag = "acp",
    params(
        ("id" = String, Path, description = "Workspace ID"),
        ("reference" = String, Query, description = "A commit, tag or branch"),
        ("path" = String, Query, description = "The file to diff"),
    ),
    responses((status = 200, body = Option<String>))
)]
async fn get_commit_diff(
    State(state): State<GatewayState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<CommitDiffQuery>,
) -> GitResult<Option<String>> {
    let root = root(&state, &id).await?;
    ok(
        acp::workspace::git_ops::commit_diff(&root, &query.reference, &query.path)
            .await
            .map_err(acp_err)?,
    )
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/workspaces/{id}/git/changes/{action}",
    tag = "acp",
    params(
        ("id" = String, Path, description = "Workspace ID"),
        ("action" = acp::ChangeAction, Path, description = "stage, unstage or discard"),
    ),
    request_body = ChangeRequest,
    responses((status = 204, description = "The paths changed"))
)]
async fn change(
    State(state): State<GatewayState>,
    AxumPath((id, action)): AxumPath<(String, acp::ChangeAction)>,
    request: Option<Json<ChangeRequest>>,
) -> GatewayResult<StatusCode> {
    let root = root(&state, &id).await?;
    let paths = request
        .map(|Json(request)| request.paths)
        .unwrap_or_default();
    acp::workspace::git_ops::change(&root, action, &paths)
        .await
        .map_err(acp_err)?;
    files_changed(&state, &id).await;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/workspaces/{id}/git/ignore",
    tag = "acp",
    params(("id" = String, Path, description = "Workspace ID")),
    request_body = ChangeRequest,
    responses((status = 204, description = "The paths are ignored"))
)]
async fn ignore(
    State(state): State<GatewayState>,
    AxumPath(id): AxumPath<String>,
    Json(request): Json<ChangeRequest>,
) -> GatewayResult<StatusCode> {
    let root = root(&state, &id).await?;
    acp::workspace::git_ops::ignore(&root, &request.paths)
        .await
        .map_err(acp_err)?;
    files_changed(&state, &id).await;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/workspaces/{id}/git/commit",
    tag = "acp",
    params(("id" = String, Path, description = "Workspace ID")),
    request_body = acp::CommitInput,
    responses((status = 200, body = GitCommitCreated))
)]
async fn commit(
    State(state): State<GatewayState>,
    AxumPath(id): AxumPath<String>,
    Json(input): Json<acp::CommitInput>,
) -> GitResult<GitCommitCreated> {
    let root = root(&state, &id).await?;
    let hash = acp::workspace::git_ops::commit(&root, &input)
        .await
        .map_err(acp_err)?;
    files_changed(&state, &id).await;
    ok(GitCommitCreated { hash })
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct GitCommitCreated {
    /// The short hash of the new commit.
    pub hash: String,
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/workspaces/{id}/git/undo-commit",
    tag = "acp",
    params(("id" = String, Path, description = "Workspace ID")),
    responses((status = 204, description = "The last commit is staged again"))
)]
async fn undo_commit(
    State(state): State<GatewayState>,
    AxumPath(id): AxumPath<String>,
) -> GatewayResult<StatusCode> {
    let root = root(&state, &id).await?;
    acp::workspace::git_ops::undo_commit(&root)
        .await
        .map_err(acp_err)?;
    files_changed(&state, &id).await;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/workspaces/{id}/git/push",
    tag = "acp",
    params(("id" = String, Path, description = "Workspace ID")),
    request_body = acp::PushInput,
    responses((status = 204, description = "The branch is on the remote"))
)]
async fn push(
    State(state): State<GatewayState>,
    AxumPath(id): AxumPath<String>,
    input: Option<Json<acp::PushInput>>,
) -> GatewayResult<StatusCode> {
    let root = root(&state, &id).await?;
    let input = input.map(|Json(input)| input).unwrap_or_default();
    acp::workspace::git_ops::push(&root, &input)
        .await
        .map_err(acp_err)?;
    files_changed(&state, &id).await;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/workspaces/{id}/git/publish",
    tag = "acp",
    params(("id" = String, Path, description = "Workspace ID")),
    request_body = PublishRequest,
    responses((status = 204, description = "The branch is on the remote, as the upstream"))
)]
async fn publish(
    State(state): State<GatewayState>,
    AxumPath(id): AxumPath<String>,
    input: Option<Json<PublishRequest>>,
) -> GatewayResult<StatusCode> {
    let root = root(&state, &id).await?;
    let remote = input.and_then(|Json(input)| input.remote);
    acp::workspace::git_ops::publish(&root, remote)
        .await
        .map_err(acp_err)?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/workspaces/{id}/git/pull",
    tag = "acp",
    params(("id" = String, Path, description = "Workspace ID")),
    request_body = acp::PullInput,
    responses((status = 204, description = "The upstream is merged in"))
)]
async fn pull(
    State(state): State<GatewayState>,
    AxumPath(id): AxumPath<String>,
    input: Option<Json<acp::PullInput>>,
) -> GatewayResult<StatusCode> {
    let root = root(&state, &id).await?;
    let input = input.map(|Json(input)| input).unwrap_or_default();
    acp::workspace::git_ops::pull(&root, &input)
        .await
        .map_err(acp_err)?;
    files_changed(&state, &id).await;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/workspaces/{id}/git/fetch",
    tag = "acp",
    params(("id" = String, Path, description = "Workspace ID")),
    request_body = acp::FetchInput,
    responses((status = 204, description = "The remote references are up to date"))
)]
async fn fetch(
    State(state): State<GatewayState>,
    AxumPath(id): AxumPath<String>,
    input: Option<Json<acp::FetchInput>>,
) -> GatewayResult<StatusCode> {
    let root = root(&state, &id).await?;
    let input = input.map(|Json(input)| input).unwrap_or_default();
    acp::workspace::git_ops::fetch(&root, &input)
        .await
        .map_err(acp_err)?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/workspaces/{id}/git/sync",
    tag = "acp",
    params(("id" = String, Path, description = "Workspace ID")),
    request_body = SyncRequest,
    responses((status = 204, description = "Pulled, then pushed"))
)]
async fn sync(
    State(state): State<GatewayState>,
    AxumPath(id): AxumPath<String>,
    input: Option<Json<SyncRequest>>,
) -> GatewayResult<StatusCode> {
    let root = root(&state, &id).await?;
    let rebase = input.map(|Json(input)| input.rebase).unwrap_or(false);
    acp::workspace::git_ops::sync(&root, rebase)
        .await
        .map_err(acp_err)?;
    files_changed(&state, &id).await;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/workspaces/{id}/git/checkout",
    tag = "acp",
    params(("id" = String, Path, description = "Workspace ID")),
    request_body = acp::CheckoutInput,
    responses((status = 204, description = "The working tree is on another branch or commit"))
)]
async fn checkout(
    State(state): State<GatewayState>,
    AxumPath(id): AxumPath<String>,
    Json(input): Json<acp::CheckoutInput>,
) -> GatewayResult<StatusCode> {
    let root = root(&state, &id).await?;
    acp::workspace::git_ops::checkout(&root, &input)
        .await
        .map_err(acp_err)?;
    files_changed(&state, &id).await;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/workspaces/{id}/git/branches",
    tag = "acp",
    params(("id" = String, Path, description = "Workspace ID")),
    request_body = acp::CreateBranchInput,
    responses((status = 204, description = "The branch exists"))
)]
async fn create_branch(
    State(state): State<GatewayState>,
    AxumPath(id): AxumPath<String>,
    Json(input): Json<acp::CreateBranchInput>,
) -> GatewayResult<StatusCode> {
    let root = root(&state, &id).await?;
    acp::workspace::git_ops::create_branch(&root, &input)
        .await
        .map_err(acp_err)?;
    files_changed(&state, &id).await;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    patch,
    path = "/api/v1/acp/workspaces/{id}/git/branches",
    tag = "acp",
    params(("id" = String, Path, description = "Workspace ID")),
    request_body = RenameRequest,
    responses((status = 204, description = "The branch has a new name"))
)]
async fn rename_branch(
    State(state): State<GatewayState>,
    AxumPath(id): AxumPath<String>,
    Json(request): Json<RenameRequest>,
) -> GatewayResult<StatusCode> {
    let root = root(&state, &id).await?;
    acp::workspace::git_ops::rename_branch(&root, &request.name, &request.new_name)
        .await
        .map_err(acp_err)?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    delete,
    path = "/api/v1/acp/workspaces/{id}/git/branches",
    tag = "acp",
    params(
        ("id" = String, Path, description = "Workspace ID"),
    ),
    request_body = acp::DeleteRefInput,
    responses((status = 204, description = "The branch is gone"))
)]
async fn delete_branch(
    State(state): State<GatewayState>,
    AxumPath(id): AxumPath<String>,
    Json(input): Json<acp::DeleteRefInput>,
) -> GatewayResult<StatusCode> {
    let root = root(&state, &id).await?;
    acp::workspace::git_ops::delete_branch(&root, &input)
        .await
        .map_err(acp_err)?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/workspaces/{id}/git/tags",
    tag = "acp",
    params(("id" = String, Path, description = "Workspace ID")),
    request_body = acp::CreateTagInput,
    responses((status = 204, description = "The tag exists"))
)]
async fn create_tag(
    State(state): State<GatewayState>,
    AxumPath(id): AxumPath<String>,
    Json(input): Json<acp::CreateTagInput>,
) -> GatewayResult<StatusCode> {
    let root = root(&state, &id).await?;
    acp::workspace::git_ops::create_tag(&root, &input)
        .await
        .map_err(acp_err)?;
    files_changed(&state, &id).await;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    delete,
    path = "/api/v1/acp/workspaces/{id}/git/tags",
    tag = "acp",
    params(("id" = String, Path, description = "Workspace ID")),
    request_body = acp::DeleteRefInput,
    responses((status = 204, description = "The tag is gone"))
)]
async fn delete_tag(
    State(state): State<GatewayState>,
    AxumPath(id): AxumPath<String>,
    Json(input): Json<acp::DeleteRefInput>,
) -> GatewayResult<StatusCode> {
    let root = root(&state, &id).await?;
    acp::workspace::git_ops::delete_tag(&root, &input)
        .await
        .map_err(acp_err)?;
    files_changed(&state, &id).await;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/workspaces/{id}/git/merge",
    tag = "acp",
    params(("id" = String, Path, description = "Workspace ID")),
    request_body = ReferenceRequest,
    responses((status = 200, body = GitOutput))
)]
async fn merge(
    State(state): State<GatewayState>,
    AxumPath(id): AxumPath<String>,
    Json(request): Json<ReferenceRequest>,
) -> GitResult<GitOutput> {
    let root = root(&state, &id).await?;
    let output = acp::workspace::git_ops::merge(&root, &request.reference)
        .await
        .map_err(acp_err)?;
    files_changed(&state, &id).await;
    ok(GitOutput { output })
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/workspaces/{id}/git/rebase",
    tag = "acp",
    params(("id" = String, Path, description = "Workspace ID")),
    request_body = ReferenceRequest,
    responses((status = 200, body = GitOutput))
)]
async fn rebase(
    State(state): State<GatewayState>,
    AxumPath(id): AxumPath<String>,
    Json(request): Json<ReferenceRequest>,
) -> GitResult<GitOutput> {
    let root = root(&state, &id).await?;
    let output = acp::workspace::git_ops::rebase(&root, &request.reference)
        .await
        .map_err(acp_err)?;
    files_changed(&state, &id).await;
    ok(GitOutput { output })
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/workspaces/{id}/git/cherry-pick",
    tag = "acp",
    params(("id" = String, Path, description = "Workspace ID")),
    request_body = ReferenceRequest,
    responses((status = 200, body = GitOutput))
)]
async fn cherry_pick(
    State(state): State<GatewayState>,
    AxumPath(id): AxumPath<String>,
    Json(request): Json<ReferenceRequest>,
) -> GitResult<GitOutput> {
    let root = root(&state, &id).await?;
    let output = acp::workspace::git_ops::cherry_pick(&root, &request.reference)
        .await
        .map_err(acp_err)?;
    files_changed(&state, &id).await;
    ok(GitOutput { output })
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/workspaces/{id}/git/progress",
    tag = "acp",
    params(("id" = String, Path, description = "Workspace ID")),
    request_body = ProgressRequest,
    responses((status = 204, description = "The merge, rebase or cherry-pick is finished or gone"))
)]
async fn progress(
    State(state): State<GatewayState>,
    AxumPath(id): AxumPath<String>,
    Json(request): Json<ProgressRequest>,
) -> GatewayResult<StatusCode> {
    let root = root(&state, &id).await?;
    acp::workspace::git_ops::progress(&root, request.action)
        .await
        .map_err(acp_err)?;
    files_changed(&state, &id).await;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/workspaces/{id}/git/stash",
    tag = "acp",
    params(("id" = String, Path, description = "Workspace ID")),
    request_body = acp::StashInput,
    responses((status = 204, description = "The changes are on the stash"))
)]
async fn stash_push(
    State(state): State<GatewayState>,
    AxumPath(id): AxumPath<String>,
    input: Option<Json<acp::StashInput>>,
) -> GatewayResult<StatusCode> {
    let root = root(&state, &id).await?;
    let input = input.map(|Json(input)| input).unwrap_or_default();
    acp::workspace::git_ops::stash_push(&root, &input)
        .await
        .map_err(acp_err)?;
    files_changed(&state, &id).await;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/workspaces/{id}/git/stash/apply",
    tag = "acp",
    params(("id" = String, Path, description = "Workspace ID")),
    request_body = StashApplyRequest,
    responses((status = 204, description = "The stash is back in the working tree"))
)]
async fn stash_apply(
    State(state): State<GatewayState>,
    AxumPath(id): AxumPath<String>,
    input: Option<Json<StashApplyRequest>>,
) -> GatewayResult<StatusCode> {
    let root = root(&state, &id).await?;
    let input = input.map(|Json(input)| input).unwrap_or_default();
    acp::workspace::git_ops::stash_apply(&root, input.index, input.drop)
        .await
        .map_err(acp_err)?;
    files_changed(&state, &id).await;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    delete,
    path = "/api/v1/acp/workspaces/{id}/git/stash",
    tag = "acp",
    params(
        ("id" = String, Path, description = "Workspace ID"),
        ("index" = Option<usize>, Query, description = "The entry to drop; the most recent one when missing"),
    ),
    responses((status = 204, description = "The stash entry is gone"))
)]
async fn stash_drop(
    State(state): State<GatewayState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<StashDropQuery>,
) -> GatewayResult<StatusCode> {
    let root = root(&state, &id).await?;
    acp::workspace::git_ops::stash_drop(&root, query.index)
        .await
        .map_err(acp_err)?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/workspaces/{id}/git/init",
    tag = "acp",
    params(("id" = String, Path, description = "Workspace ID")),
    request_body = InitRequest,
    responses((status = 204, description = "The directory is a repository"))
)]
async fn init(
    State(state): State<GatewayState>,
    AxumPath(id): AxumPath<String>,
    input: Option<Json<InitRequest>>,
) -> GatewayResult<StatusCode> {
    let root = root(&state, &id).await?;
    let branch = input.and_then(|Json(input)| input.branch);
    acp::workspace::git_ops::init(&root, branch.as_deref())
        .await
        .map_err(acp_err)?;
    files_changed(&state, &id).await;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/workspaces/{id}/git/remotes",
    tag = "acp",
    params(("id" = String, Path, description = "Workspace ID")),
    request_body = RemoteRequest,
    responses((status = 204, description = "The remote exists"))
)]
async fn add_remote(
    State(state): State<GatewayState>,
    AxumPath(id): AxumPath<String>,
    Json(request): Json<RemoteRequest>,
) -> GatewayResult<StatusCode> {
    let root = root(&state, &id).await?;
    acp::workspace::git_ops::add_remote(&root, &request.name, &request.url)
        .await
        .map_err(acp_err)?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    delete,
    path = "/api/v1/acp/workspaces/{id}/git/remotes/{name}",
    tag = "acp",
    params(
        ("id" = String, Path, description = "Workspace ID"),
        ("name" = String, Path, description = "The remote to remove"),
    ),
    responses((status = 204, description = "The remote is gone"))
)]
async fn remove_remote(
    State(state): State<GatewayState>,
    AxumPath((id, name)): AxumPath<(String, String)>,
) -> GatewayResult<StatusCode> {
    let root = root(&state, &id).await?;
    acp::workspace::git_ops::remove_remote(&root, &name)
        .await
        .map_err(acp_err)?;
    Ok(StatusCode::NO_CONTENT)
}
