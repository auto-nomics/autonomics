//! The operations of the source control view, through the `git` command line.
//!
//! Every call runs in the working tree of the workspace, which may be a
//! subdirectory of its repository, so paths are relative to that tree.
//! References, names and paths from the caller are passed as separate
//! arguments and are never allowed to start with a dash. The operations on
//! one repository run one at a time, and a `git` failure comes back as
//! [`AcpError::Conflict`] carrying what `git` printed.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::error::{AcpError, Result};

use super::git::{GIT_DEADLINE, GIT_REMOTE_DEADLINE, failure, progress_of, run_git};

/// The empty tree, the parent of a root commit.
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

static REPO_LOCKS: LazyLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// The working tree of the workspace at `path` and the root of its
/// repository.
async fn open_repo(path: &Path) -> Result<(PathBuf, PathBuf)> {
    let Some(info) = super::git::inspect_git(path).await? else {
        return Err(AcpError::NotFound(format!(
            "{} is not in a git repository",
            path.display()
        )));
    };
    let tree = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    Ok((tree, PathBuf::from(info.repo_root)))
}

async fn repo_lock(root: &Path) -> Arc<Mutex<()>> {
    REPO_LOCKS
        .lock()
        .await
        .entry(root.to_path_buf())
        .or_default()
        .clone()
}

/// Opens the repository at `path` and takes its lock, so that operations on
/// one repository never interleave. Hold the guard for the whole operation.
async fn enter(path: &Path) -> Result<(PathBuf, tokio::sync::OwnedMutexGuard<()>)> {
    let (tree, root) = open_repo(path).await?;
    let guard = repo_lock(&root).await.lock_owned().await;
    Ok((tree, guard))
}

/// A reference, name or path that must not be read as an option.
fn safe<'a>(value: &'a str, what: &str) -> Result<&'a str> {
    if value.is_empty() || value.starts_with('-') || value.contains('\0') {
        return Err(AcpError::InvalidConfig(format!(
            "{what} is not valid: {value:?}"
        )));
    }
    Ok(value)
}

/// A path inside the working tree: relative and without `..`.
fn safe_path(value: &str) -> Result<&str> {
    let value = safe(value, "path")?;
    if value.starts_with('/') || value.split(['/', '\\']).any(|part| part == "..") {
        return Err(AcpError::InvalidConfig(format!(
            "path must be inside the working tree: {value:?}"
        )));
    }
    Ok(value)
}

/// Paths relative to the working tree, with forward slashes.
fn paths_of(paths: &[String]) -> Result<Vec<String>> {
    paths
        .iter()
        .map(|path| safe_path(path).map(|path| path.replace('\\', "/")))
        .collect()
}

/// `base`, followed by `--` and the paths when there are any.
fn with_paths(base: &[&str], paths: &[String]) -> Vec<String> {
    let mut args: Vec<String> = base.iter().map(|arg| (*arg).to_owned()).collect();
    if !paths.is_empty() {
        args.push("--".to_owned());
        args.extend(paths.iter().cloned());
    }
    args
}

/// What a failed call printed, as the error the user reads.
/// What `git` printed, stdout then stderr, without the blank parts.
fn printed(stdout: &str, stderr: &str) -> String {
    [stdout.trim(), stderr.trim()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// What a failed call printed, as the error the user reads.
fn reported(stdout: &str, stderr: &str) -> AcpError {
    failure(printed(stdout, stderr))
}

async fn strict(tree: &Path, args: &[String], deadline: Duration) -> Result<String> {
    let args = args.iter().map(String::as_str).collect::<Vec<_>>();
    let (ok, stdout, stderr) = run_git(tree, &args, deadline).await?;
    if ok {
        Ok(stdout)
    } else {
        Err(reported(&stdout, &stderr))
    }
}

async fn run(tree: &Path, args: &[String]) -> Result<String> {
    strict(tree, args, GIT_DEADLINE).await
}

async fn run_remote(tree: &Path, args: &[String]) -> Result<String> {
    strict(tree, args, GIT_REMOTE_DEADLINE).await
}

async fn current_branch(tree: &Path) -> Option<String> {
    let (ok, out, _) = run_git(
        tree,
        &["symbolic-ref", "--short", "-q", "HEAD"],
        GIT_DEADLINE,
    )
    .await
    .ok()?;
    let name = out.trim();
    (ok && !name.is_empty()).then(|| name.to_owned())
}

async fn upstream_of(tree: &Path) -> Option<String> {
    let (ok, out, _) = run_git(
        tree,
        &[
            "rev-parse",
            "--abbrev-ref",
            "--symbolic-full-name",
            "@{upstream}",
        ],
        GIT_DEADLINE,
    )
    .await
    .ok()?;
    let name = out.trim().to_owned();
    (ok && !name.is_empty()).then_some(name)
}

async fn remotes_of(tree: &Path) -> Vec<String> {
    run_git(tree, &["remote"], GIT_DEADLINE)
        .await
        .map(|(_, out, _)| {
            out.lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// Take the branch to the remote when the call asks for a remote and the
/// branch has none yet: the first remote, recorded as the upstream.
async fn publish_input(tree: &Path, input: &PushInput) -> Result<PushInput> {
    if input.remote.is_some() {
        return Ok(input.clone());
    }
    if upstream_of(tree).await.is_some() {
        return Ok(input.clone());
    }
    let remote = remotes_of(tree)
        .await
        .first()
        .cloned()
        .ok_or_else(|| failure("this repository has no remote; add one before publishing"))?;
    Ok(PushInput {
        remote: Some(remote),
        set_upstream: true,
        ..input.clone()
    })
}

// ---------------------------------------------------------------- changes

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ChangeAction {
    /// Copy the working tree into the index.
    Stage,
    /// Copy `HEAD` into the index, keeping the working tree.
    Unstage,
    /// Throw the working tree's changes away.
    Discard,
}

/// Apply a [`ChangeAction`] to paths of the working tree at `path`. An
/// empty list means every path.
pub async fn change(path: &Path, action: ChangeAction, paths: &[String]) -> Result<()> {
    let (tree, _guard) = enter(path).await?;
    let paths = paths_of(paths)?;
    match action {
        ChangeAction::Stage => {
            run(&tree, &with_paths(&["add", "-A"], &paths)).await?;
        }
        ChangeAction::Unstage => {
            // A repository without a commit has no `HEAD` to reset to.
            if run(&tree, &with_paths(&["reset", "-q", "HEAD"], &paths))
                .await
                .is_err()
            {
                run(
                    &tree,
                    &with_paths(&["rm", "--cached", "-q", "-r", "--ignore-unmatch"], &paths),
                )
                .await?;
            }
        }
        ChangeAction::Discard => discard(&tree, &paths).await?,
    }
    Ok(())
}

async fn discard(tree: &Path, paths: &[String]) -> Result<()> {
    if paths.is_empty() {
        // What "Discard All Changes" does: back to `HEAD`, untracked removed.
        run(tree, &["reset".into(), "-q".into(), "--hard".into()]).await?;
        return run(tree, &["clean".into(), "-fdq".into()])
            .await
            .map(|_| ());
    }
    let (_, others, _) = run_git(
        tree,
        &["ls-files", "--others", "--exclude-standard", "-z"],
        GIT_DEADLINE,
    )
    .await?;
    let others: Vec<String> = others
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect();
    let (mut tracked, mut untracked) = (Vec::new(), Vec::new());
    for path in paths {
        if others.iter().any(|other| other == path) {
            untracked.push(path.clone());
        } else {
            tracked.push(path.clone());
        }
    }
    if !tracked.is_empty() {
        // From the index, so that staged changes stay staged; a file the
        // index no longer holds (a staged deletion) comes back from `HEAD`.
        if run(tree, &with_paths(&["checkout", "-q"], &tracked))
            .await
            .is_err()
        {
            run(tree, &with_paths(&["reset", "-q", "HEAD"], &tracked)).await?;
            run(tree, &with_paths(&["checkout", "-q"], &tracked)).await?;
        }
    }
    if !untracked.is_empty() {
        run(tree, &with_paths(&["clean", "-fdq"], &untracked)).await?;
    }
    Ok(())
}

/// Add paths of the working tree to its `.gitignore`.
pub async fn ignore(path: &Path, paths: &[String]) -> Result<()> {
    let (tree, _guard) = enter(path).await?;
    let paths = paths_of(paths)?;
    if paths.is_empty() {
        return Err(AcpError::InvalidConfig(
            "`paths` names what to ignore".to_owned(),
        ));
    }
    use std::io::Write;
    let target = tree.join(".gitignore");
    let existing = std::fs::read_to_string(&target).unwrap_or_default();
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&target)
        .map_err(|e| AcpError::Storage(format!("open .gitignore: {e}")))?;
    if !existing.is_empty() && !existing.ends_with('\n') {
        file.write_all(b"\n")
            .map_err(|e| AcpError::Storage(format!("write .gitignore: {e}")))?;
    }
    for path in &paths {
        let line = if tree.join(path).is_dir() {
            format!("{path}/\n")
        } else {
            format!("{path}\n")
        };
        file.write_all(line.as_bytes())
            .map_err(|e| AcpError::Storage(format!("write .gitignore: {e}")))?;
    }
    Ok(())
}

// ---------------------------------------------------------------- commit

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum CommitAfter {
    /// Stay on the branch.
    #[default]
    None,
    Push,
    /// Pull, then push.
    Sync,
    /// Pull with a rebase, then push.
    PullRebasePush,
}

/// One commit, and what follows it.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct CommitInput {
    /// The commit message.
    #[serde(default)]
    pub message: String,
    /// Replace the last commit. An empty message then keeps the old one.
    #[serde(default)]
    pub amend: bool,
    /// Stage every tracked change before committing.
    #[serde(default)]
    pub all: bool,
    /// Add a `Signed-off-by` line.
    #[serde(default)]
    pub signoff: bool,
    /// Skip the pre-commit and commit-msg hooks.
    #[serde(default)]
    pub no_verify: bool,
    /// What to do once the commit exists.
    #[serde(default)]
    pub after: CommitAfter,
}

/// Record changes as a commit, returning its short hash.
pub async fn commit(path: &Path, input: &CommitInput) -> Result<String> {
    let (tree, _guard) = enter(path).await?;
    let message = input.message.trim();
    if message.is_empty() && !input.amend {
        return Err(failure("no commit message: write one before committing"));
    }
    let mut args = vec!["commit".to_owned(), "-q".to_owned()];
    if !message.is_empty() {
        args.extend(["-m".to_owned(), message.to_owned()]);
    }
    if input.all {
        args.push("-a".to_owned());
    }
    if input.amend {
        args.push("--amend".to_owned());
    }
    if input.signoff {
        args.push("--signoff".to_owned());
    }
    if input.no_verify {
        args.push("--no-verify".to_owned());
    }
    run(&tree, &args).await?;
    let hash = run(
        &tree,
        &[
            "rev-parse".to_owned(),
            "--short".to_owned(),
            "HEAD".to_owned(),
        ],
    )
    .await?;
    match input.after {
        CommitAfter::None => {}
        CommitAfter::Push => {
            push_locked(&tree, &publish_input(&tree, &PushInput::default()).await?).await?
        }
        CommitAfter::Sync => sync_locked(&tree, false).await?,
        CommitAfter::PullRebasePush => sync_locked(&tree, true).await?,
    }
    Ok(hash.trim().to_owned())
}

/// Move the last commit's changes back into the index.
pub async fn undo_commit(path: &Path) -> Result<()> {
    let (tree, _guard) = enter(path).await?;
    // `--soft` keeps the index and the working tree, so the commit's changes
    // show up as staged.
    run(
        &tree,
        &["reset".to_owned(), "--soft".to_owned(), "HEAD~1".to_owned()],
    )
    .await?;
    Ok(())
}

// ---------------------------------------------------------------- remotes

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum GitTagsMode {
    #[default]
    None,
    /// Annotated tags reachable from the branch.
    Follow,
    All,
}

/// Where a push sends the branch.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct PushInput {
    /// The remote. Missing means the branch's upstream.
    #[serde(default)]
    pub remote: Option<String>,
    /// The branch on the remote. Missing means the current branch.
    #[serde(default)]
    pub branch: Option<String>,
    /// Overwrite the remote branch when the local copy still knows what it
    /// moved from (`--force-with-lease`).
    #[serde(default)]
    pub force: bool,
    /// Record the target as the branch's upstream.
    #[serde(default)]
    pub set_upstream: bool,
    /// Whether to push tags along.
    #[serde(default)]
    pub tags: GitTagsMode,
}

async fn push_locked(tree: &Path, input: &PushInput) -> Result<()> {
    let mut args = vec!["push".to_owned()];
    if let Some(remote) = &input.remote {
        let remote = safe(remote.trim(), "remote")?;
        let local = current_branch(tree)
            .await
            .unwrap_or_else(|| "HEAD".to_owned());
        let branch = input
            .branch
            .clone()
            .unwrap_or_else(|| local.strip_prefix("HEAD").unwrap_or(&local).to_owned());
        let refspec = format!("{local}:{}", safe(branch.trim(), "branch")?);
        if input.set_upstream {
            args.push("--set-upstream".to_owned());
        }
        // Options first, then the remote and its refspec.
        args.push(remote.to_owned());
        args.push(refspec);
    } else if upstream_of(tree).await.is_none() {
        return Err(failure(
            "the current branch has no upstream branch; publish it to push it",
        ));
    }
    if input.force {
        args.push("--force-with-lease".to_owned());
    }
    match input.tags {
        GitTagsMode::None => {}
        GitTagsMode::Follow => args.push("--follow-tags".to_owned()),
        GitTagsMode::All => args.push("--tags".to_owned()),
    }
    run_remote(tree, &args).await.map(|_| ())
}

/// Push the current branch to its upstream, or to a named remote branch.
pub async fn push(path: &Path, input: &PushInput) -> Result<()> {
    let (tree, _guard) = enter(path).await?;
    push_locked(&tree, input).await
}

/// Push the current branch to a remote and record that as its upstream.
pub async fn publish(path: &Path, remote: Option<String>) -> Result<()> {
    let (tree, _guard) = enter(path).await?;
    let input = match remote {
        Some(remote) => PushInput {
            remote: Some(remote),
            set_upstream: true,
            ..PushInput::default()
        },
        None => publish_input(&tree, &PushInput::default()).await?,
    };
    push_locked(&tree, &input).await
}

/// Where a pull takes the branch from.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct PullInput {
    #[serde(default)]
    pub remote: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    /// Rebase the local commits onto the fetched ones instead of merging.
    #[serde(default)]
    pub rebase: bool,
}

async fn pull_locked(tree: &Path, input: &PullInput) -> Result<()> {
    let mut args = vec!["pull".to_owned()];
    if input.rebase {
        args.push("--rebase".to_owned());
    }
    if let Some(remote) = &input.remote {
        args.push(safe(remote.trim(), "remote")?.to_owned());
        if let Some(branch) = &input.branch {
            args.push(safe(branch.trim(), "branch")?.to_owned());
        }
    } else if upstream_of(tree).await.is_none() {
        return Err(failure(
            "the current branch has no upstream branch to pull from",
        ));
    }
    run_remote(tree, &args).await.map(|_| ())
}

/// Fetch and integrate the upstream of the current branch.
pub async fn pull(path: &Path, input: &PullInput) -> Result<()> {
    let (tree, _guard) = enter(path).await?;
    pull_locked(&tree, input).await
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct FetchInput {
    /// One remote; missing means the default remote.
    #[serde(default)]
    pub remote: Option<String>,
    /// Remove remote-tracking references that no longer exist.
    #[serde(default)]
    pub prune: bool,
    /// Every remote.
    #[serde(default)]
    pub all: bool,
}

async fn fetch_locked(tree: &Path, input: &FetchInput) -> Result<()> {
    let mut args = vec!["fetch".to_owned()];
    if input.prune {
        args.push("--prune".to_owned());
    }
    if input.all {
        args.push("--all".to_owned());
    } else if let Some(remote) = &input.remote {
        args.push(safe(remote.trim(), "remote")?.to_owned());
    }
    run_remote(tree, &args).await.map(|_| ())
}

/// Fetch from a remote.
pub async fn fetch(path: &Path, input: &FetchInput) -> Result<()> {
    let (tree, _guard) = enter(path).await?;
    fetch_locked(&tree, input).await
}

async fn sync_locked(tree: &Path, rebase: bool) -> Result<()> {
    if upstream_of(tree).await.is_some() {
        pull_locked(
            tree,
            &PullInput {
                rebase,
                ..PullInput::default()
            },
        )
        .await?;
    }
    push_locked(tree, &publish_input(tree, &PushInput::default()).await?).await
}

/// Pull then push, as VS Code's Sync does. A branch without an upstream is
/// published instead of pulled.
pub async fn sync(path: &Path, rebase: bool) -> Result<()> {
    let (tree, _guard) = enter(path).await?;
    sync_locked(&tree, rebase).await
}

/// Add a remote to the repository.
pub async fn add_remote(path: &Path, name: &str, url: &str) -> Result<()> {
    let (tree, _guard) = enter(path).await?;
    run(
        &tree,
        &[
            "remote".to_owned(),
            "add".to_owned(),
            safe(name.trim(), "name")?.to_owned(),
            safe(url.trim(), "url")?.to_owned(),
        ],
    )
    .await
    .map(|_| ())
}

/// Remove a remote from the repository.
pub async fn remove_remote(path: &Path, name: &str) -> Result<()> {
    let (tree, _guard) = enter(path).await?;
    run(
        &tree,
        &[
            "remote".to_owned(),
            "remove".to_owned(),
            safe(name.trim(), "name")?.to_owned(),
        ],
    )
    .await
    .map(|_| ())
}

// ---------------------------------------------------------------- refs

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct CheckoutInput {
    /// A branch, tag, remote branch or commit.
    pub reference: String,
    /// Leave the branch and point `HEAD` at the commit.
    #[serde(default)]
    pub detached: bool,
}

/// Switch the working tree to another branch or commit.
pub async fn checkout(path: &Path, input: &CheckoutInput) -> Result<()> {
    let (tree, _guard) = enter(path).await?;
    let reference = safe(input.reference.trim(), "reference")?;
    let mut args = vec!["checkout".to_owned(), "-q".to_owned()];
    if input.detached {
        args.push("--detach".to_owned());
    }
    args.push(reference.to_owned());
    run(&tree, &args).await.map(|_| ())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct GitBranch {
    /// `main`, or `origin/main` for a remote branch.
    pub name: String,
    /// The remote a remote branch belongs to; `None` for a local branch.
    pub remote: Option<String>,
    /// The upstream of a local branch.
    pub upstream: Option<String>,
    pub current: bool,
    /// Checked out in another worktree of the repository.
    pub in_worktree: bool,
    pub commit: String,
    /// Committer time in milliseconds since the Unix epoch.
    pub timestamp: i64,
    pub subject: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct GitTag {
    pub name: String,
    pub commit: String,
    /// Committer time in milliseconds since the Unix epoch.
    pub timestamp: i64,
    pub subject: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct GitRemote {
    pub name: String,
    pub fetch_url: String,
    pub push_url: String,
}

/// The branches, remote branches, tags and remotes of a repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct GitRefs {
    /// The current branch, `None` on a detached head.
    pub current: Option<String>,
    /// The upstream of the current branch, when it has one.
    pub upstream: Option<String>,
    pub branches: Vec<GitBranch>,
    pub tags: Vec<GitTag>,
    pub remotes: Vec<GitRemote>,
}

const REF_FIELDS: &str = "%(refname)%00%(upstream:short)%00%(HEAD)%00%(worktreepath)%00%(objectname:short)%00%(committerdate:unix)%00%(subject)";

/// Reads one line of `for-each-ref` output in the [`REF_FIELDS`] format.
fn ref_fields(line: &str) -> Option<[&str; 7]> {
    let mut fields = line.splitn(7, '\0');
    let mut out = [""; 7];
    for slot in &mut out {
        *slot = fields.next()?;
    }
    Some(out)
}

/// Reads a local or remote branch out of `for-each-ref` output. `remote` is
/// `Some` for the branches under `refs/remotes/`.
fn branch_from_ref(line: &str, remote: bool) -> Option<GitBranch> {
    let [full, upstream, head, worktree, commit, date, subject] = ref_fields(line)?;
    let name = full.strip_prefix(if remote {
        "refs/remotes/"
    } else {
        "refs/heads/"
    })?;
    let timestamp = date.trim().parse::<i64>().ok()?;
    Some(GitBranch {
        name: name.to_owned(),
        remote: remote.then(|| name.split('/').next().unwrap_or(name).to_owned()),
        upstream: (!remote && !upstream.is_empty()).then(|| upstream.to_owned()),
        current: head.trim() == "*",
        in_worktree: head.trim() != "*" && !worktree.is_empty(),
        commit: commit.to_owned(),
        timestamp: timestamp * 1000,
        subject: subject.to_owned(),
    })
}

fn tag_from_ref(line: &str) -> Option<GitTag> {
    let [full, _, _, _, commit, date, subject] = ref_fields(line)?;
    Some(GitTag {
        name: full.strip_prefix("refs/tags/")?.to_owned(),
        commit: commit.to_owned(),
        timestamp: date.trim().parse::<i64>().ok()? * 1000,
        subject: subject.to_owned(),
    })
}

/// List the branches, remote branches, tags and remotes of the repository.
pub async fn list_refs(path: &Path) -> Result<GitRefs> {
    let (tree, _guard) = enter(path).await?;
    list_refs_locked(&tree).await
}

async fn list_refs_locked(tree: &Path) -> Result<GitRefs> {
    let out = run(
        tree,
        &[
            "for-each-ref".to_owned(),
            format!("--format={REF_FIELDS}"),
            "--sort=-committerdate".to_owned(),
            "refs/heads".to_owned(),
            "refs/remotes".to_owned(),
        ],
    )
    .await?;
    let mut branches = Vec::new();
    for line in out.lines().filter(|line| !line.trim().is_empty()) {
        if let Some(branch) = branch_from_ref(line, line.starts_with("refs/remotes/")) {
            branches.push(branch);
        }
    }
    // `HEAD` on a remote-tracking ref never says `*`; keep that honest.
    let out = run(
        tree,
        &[
            "for-each-ref".to_owned(),
            format!("--format={REF_FIELDS}"),
            "--sort=-committerdate".to_owned(),
            "refs/tags".to_owned(),
        ],
    )
    .await?;
    let tags = out
        .lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(tag_from_ref)
        .collect();
    let mut remotes = Vec::new();
    for name in remotes_of(tree).await {
        let fetch_url = run(
            tree,
            &["remote".to_owned(), "get-url".to_owned(), name.clone()],
        )
        .await
        .unwrap_or_default()
        .trim()
        .to_owned();
        let push_url = run(
            tree,
            &[
                "remote".to_owned(),
                "get-url".to_owned(),
                "--push".to_owned(),
                name.clone(),
            ],
        )
        .await
        .unwrap_or_default()
        .trim()
        .to_owned();
        remotes.push(GitRemote {
            name,
            fetch_url: fetch_url.clone(),
            push_url: if push_url.is_empty() {
                fetch_url
            } else {
                push_url
            },
        });
    }
    let current = current_branch(tree).await;
    Ok(GitRefs {
        upstream: upstream_of(tree).await,
        branches,
        tags,
        remotes,
        current,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct CreateBranchInput {
    pub name: String,
    /// The branch, tag or commit to start from; `HEAD` when missing.
    #[serde(default)]
    pub from: Option<String>,
    /// Switch to the new branch.
    #[serde(default)]
    pub checkout: bool,
}

/// Create a branch, optionally switching to it.
pub async fn create_branch(path: &Path, input: &CreateBranchInput) -> Result<()> {
    let (tree, _guard) = enter(path).await?;
    let name = safe(input.name.trim(), "branch name")?;
    let mut args = if input.checkout {
        vec![
            "checkout".to_owned(),
            "-q".to_owned(),
            "-b".to_owned(),
            name.to_owned(),
        ]
    } else {
        vec!["branch".to_owned(), name.to_owned()]
    };
    if let Some(from) = input.from.as_deref().filter(|from| !from.trim().is_empty()) {
        args.push(safe(from.trim(), "start point")?.to_owned());
    }
    run(&tree, &args).await.map(|_| ())
}

/// Rename a local branch.
pub async fn rename_branch(path: &Path, name: &str, new_name: &str) -> Result<()> {
    let (tree, _guard) = enter(path).await?;
    run(
        &tree,
        &[
            "branch".to_owned(),
            "--move".to_owned(),
            safe(name.trim(), "branch")?.to_owned(),
            safe(new_name.trim(), "branch name")?.to_owned(),
        ],
    )
    .await
    .map(|_| ())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct DeleteRefInput {
    pub name: String,
    /// Delete a remote branch or tag instead of a local one.
    #[serde(default)]
    pub remote: Option<String>,
    /// Delete a branch that is not merged yet.
    #[serde(default)]
    pub force: bool,
}

fn remote_parts(name: &str, remote: &str) -> Result<(String, String)> {
    let remote = safe(remote.trim(), "remote")?;
    let branch = name
        .trim()
        .strip_prefix(&format!("{remote}/"))
        .unwrap_or(name.trim());
    Ok((remote.to_owned(), safe(branch, "branch")?.to_owned()))
}

/// Delete a local or remote branch.
pub async fn delete_branch(path: &Path, input: &DeleteRefInput) -> Result<()> {
    let (tree, _guard) = enter(path).await?;
    if let Some(remote) = &input.remote {
        let (remote, branch) = remote_parts(&input.name, remote)?;
        return run_remote(
            &tree,
            &["push".to_owned(), remote, "--delete".to_owned(), branch],
        )
        .await
        .map(|_| ());
    }
    run(
        &tree,
        &[
            "branch".to_owned(),
            if input.force { "-D" } else { "-d" }.to_owned(),
            safe(input.name.trim(), "branch")?.to_owned(),
        ],
    )
    .await
    .map(|_| ())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct CreateTagInput {
    pub name: String,
    /// The branch, tag or commit to tag; `HEAD` when missing.
    #[serde(default)]
    pub from: Option<String>,
    /// A message makes the tag annotated.
    #[serde(default)]
    pub message: Option<String>,
    /// Switch the working tree to the new tag.
    #[serde(default)]
    pub checkout: bool,
}

/// Create a tag.
pub async fn create_tag(path: &Path, input: &CreateTagInput) -> Result<()> {
    let (tree, _guard) = enter(path).await?;
    let mut args = vec!["tag".to_owned()];
    if let Some(message) = input
        .message
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
    {
        args.extend([
            "--annotate".to_owned(),
            "--message".to_owned(),
            message.to_owned(),
        ]);
    }
    args.push(safe(input.name.trim(), "tag name")?.to_owned());
    if let Some(from) = input.from.as_deref().filter(|from| !from.trim().is_empty()) {
        args.push(safe(from.trim(), "start point")?.to_owned());
    }
    run(&tree, &args).await?;
    if input.checkout {
        run(
            &tree,
            &[
                "checkout".to_owned(),
                "-q".to_owned(),
                "--detach".to_owned(),
                input.name.trim().to_owned(),
            ],
        )
        .await?;
    }
    Ok(())
}

/// Delete a local or remote tag.
pub async fn delete_tag(path: &Path, input: &DeleteRefInput) -> Result<()> {
    let (tree, _guard) = enter(path).await?;
    let name = safe(input.name.trim(), "tag")?;
    if let Some(remote) = &input.remote {
        return run_remote(
            &tree,
            &[
                "push".to_owned(),
                safe(remote.trim(), "remote")?.to_owned(),
                "--delete".to_owned(),
                format!("refs/tags/{name}"),
            ],
        )
        .await
        .map(|_| ());
    }
    run(
        &tree,
        &["tag".to_owned(), "--delete".to_owned(), name.to_owned()],
    )
    .await
    .map(|_| ())
}

// ------------------------------------------------- merge, rebase, history

/// What `git merge`, `git rebase` and `git cherry-pick` have in common: a
/// conflict stops them without failing, and what they printed matters.
async fn integrate(tree: &Path, command: &str, reference: &str, what: &str) -> Result<String> {
    let reference = safe(reference.trim(), what)?;
    let (ok, stdout, stderr) = run_git(tree, &[command, reference], GIT_DEADLINE).await?;
    // A conflict stops the command without ending it: the caller sees the
    // merge changes to resolve, and the operation can be continued.
    if !ok && progress_of(tree).is_none() {
        return Err(reported(&stdout, &stderr));
    }
    Ok(printed(&stdout, &stderr))
}

/// Merge a branch or commit into the current branch.
///
/// Conflicts are not an error: `git` stops and the caller sees them as merge
/// changes to resolve. What `git` printed comes back either way.
pub async fn merge(path: &Path, reference: &str) -> Result<String> {
    let (tree, _guard) = enter(path).await?;
    integrate(&tree, "merge", reference, "branch").await
}

/// Rebase the current branch onto a branch or commit.
pub async fn rebase(path: &Path, reference: &str) -> Result<String> {
    let (tree, _guard) = enter(path).await?;
    integrate(&tree, "rebase", reference, "branch").await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ProgressAction {
    /// Finish with what is resolved.
    Continue,
    /// Put the branch back as it was.
    Abort,
    /// Leave out the commit that stopped, in a rebase or cherry-pick.
    Skip,
}

/// Continue, abort or skip the merge, rebase or cherry-pick in progress.
pub async fn progress(path: &Path, action: ProgressAction) -> Result<()> {
    let (tree, _guard) = enter(path).await?;
    let progress = super::git::progress_of(&tree)
        .ok_or_else(|| failure("no merge, rebase or cherry-pick is in progress"))?;
    let (command, flag): (&str, &str) = match (progress, action) {
        ("merge", ProgressAction::Continue) => ("commit", "--no-edit"),
        ("merge", ProgressAction::Abort) => ("merge", "--abort"),
        ("merge", ProgressAction::Skip) => {
            return Err(failure("a merge has no commit to skip; abort it instead"));
        }
        (_, ProgressAction::Continue) => (progress, "--continue"),
        (_, ProgressAction::Abort) => (progress, "--abort"),
        (_, ProgressAction::Skip) => (progress, "--skip"),
    };
    run(
        &tree,
        &[command.to_owned(), "-q".to_owned(), flag.to_owned()],
    )
    .await?;
    Ok(())
}

/// Apply the change of one commit on top of the current branch.
pub async fn cherry_pick(path: &Path, reference: &str) -> Result<String> {
    let (tree, _guard) = enter(path).await?;
    integrate(&tree, "cherry-pick", reference, "commit").await
}

/// One entry of the stash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct GitStashEntry {
    /// Its position, `0` being the most recent.
    pub index: usize,
    /// The commit of the stash.
    pub commit: String,
    /// What `git stash list` shows, such as `On main: message`.
    pub message: String,
    /// Its time in milliseconds since the Unix epoch.
    pub timestamp: i64,
}

/// List the stash, most recent first.
pub async fn list_stash(path: &Path) -> Result<Vec<GitStashEntry>> {
    let (tree, _guard) = enter(path).await?;
    let out = run(
        &tree,
        &[
            "stash".to_owned(),
            "list".to_owned(),
            "--format=%H%x00%gs%x00%ct".to_owned(),
        ],
    )
    .await?;
    Ok(out
        .lines()
        .filter(|line| !line.trim().is_empty())
        .enumerate()
        .filter_map(|(index, line)| {
            let mut fields = line.splitn(3, '\0');
            let (commit, message, time) = (fields.next()?, fields.next()?, fields.next()?);
            Some(GitStashEntry {
                index,
                commit: commit.to_owned(),
                message: message.to_owned(),
                timestamp: time.trim().parse::<i64>().ok()? * 1000,
            })
        })
        .collect())
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct StashInput {
    /// Also stash files that are not tracked.
    #[serde(default)]
    pub include_untracked: bool,
    /// Stash only what is staged, keeping the working tree as it is.
    #[serde(default)]
    pub staged: bool,
    #[serde(default)]
    pub message: Option<String>,
}

/// Save the working tree's changes on the stash.
pub async fn stash_push(path: &Path, input: &StashInput) -> Result<()> {
    let (tree, _guard) = enter(path).await?;
    let mut args = vec!["stash".to_owned(), "push".to_owned(), "-q".to_owned()];
    if input.include_untracked {
        args.push("--include-untracked".to_owned());
    }
    if input.staged {
        args.push("--staged".to_owned());
    }
    if let Some(message) = input
        .message
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
    {
        args.extend(["--message".to_owned(), message.to_owned()]);
    }
    run(&tree, &args).await.map(|_| ())
}

fn stash_ref(index: Option<usize>) -> String {
    match index {
        Some(index) => format!("stash@{{{index}}}"),
        None => "stash@{0}".to_owned(),
    }
}

/// Apply a stash, dropping it when `drop` is set (VS Code's "Pop Stash").
pub async fn stash_apply(path: &Path, index: Option<usize>, drop: bool) -> Result<()> {
    let (tree, _guard) = enter(path).await?;
    run(
        &tree,
        &[
            "stash".to_owned(),
            if drop { "pop" } else { "apply" }.to_owned(),
            "-q".to_owned(),
            stash_ref(index),
        ],
    )
    .await
    .map(|_| ())
}

/// Drop a stash entry.
pub async fn stash_drop(path: &Path, index: Option<usize>) -> Result<()> {
    let (tree, _guard) = enter(path).await?;
    run(
        &tree,
        &[
            "stash".to_owned(),
            "drop".to_owned(),
            "-q".to_owned(),
            stash_ref(index),
        ],
    )
    .await
    .map(|_| ())
}

/// Make a repository out of the directory at `path`.
pub async fn init(path: &Path, branch: Option<&str>) -> Result<()> {
    let branch = branch
        .map(str::trim)
        .filter(|b| !b.is_empty())
        .unwrap_or("main");
    let branch = safe(branch, "branch name")?;
    let args = [
        "init".to_owned(),
        "-q".to_owned(),
        "-b".to_owned(),
        branch.to_owned(),
    ];
    strict(path, &args, GIT_DEADLINE).await?;
    Ok(())
}

// ---------------------------------------------------------- commit details

/// One file of a commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct GitCommitFile {
    pub path: String,
    /// `added`, `modified`, `deleted` or `renamed`.
    pub status: String,
    /// `None` for a binary file.
    pub additions: Option<u32>,
    pub deletions: Option<u32>,
    /// The path a renamed file had before.
    pub original_path: Option<String>,
}

/// A commit with its files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct GitCommitDetail {
    pub id: String,
    pub parents: Vec<String>,
    pub subject: String,
    /// The message after the subject.
    pub body: String,
    pub author_name: String,
    pub author_email: String,
    /// Author time in milliseconds since the Unix epoch.
    pub timestamp: i64,
    pub files: Vec<GitCommitFile>,
}

/// Reads `git diff --name-status -z --find-renames` output. Each entry is a
/// status, a NUL and the path; a rename or copy adds the old path and a
/// NUL. The result maps each path to its status and former path.
fn name_statuses(out: &str) -> HashMap<String, (String, Option<String>)> {
    let mut tokens = out.split('\0').filter(|token| !token.is_empty());
    let mut statuses = HashMap::new();
    while let Some(status) = tokens.next() {
        let code = status.trim_start_matches(|c: char| c.is_ascii_digit());
        let Some(path) = tokens.next() else { break };
        if code.starts_with('R') || code.starts_with('C') {
            if let Some(old) = tokens.next() {
                statuses.insert(path.to_owned(), (code.to_owned(), Some(old.to_owned())));
            }
            continue;
        }
        statuses.insert(path.to_owned(), (code.to_owned(), None));
    }
    statuses
}

fn commit_status(code: &str) -> &'static str {
    match code {
        "A" => "added",
        "D" => "deleted",
        "R" => "renamed",
        "C" => "copied",
        _ => "modified",
    }
}

/// Reads `git diff --numstat -z` output. Each entry is
/// `added<TAB>deleted<TAB>path<NUL>`; a rename has an empty path there and
/// is followed by the new path and the old one, each ending in a NUL.
fn commit_files(
    numstat: &str,
    statuses: &HashMap<String, (String, Option<String>)>,
) -> Vec<GitCommitFile> {
    let mut files = Vec::new();
    let mut tokens = numstat.split('\0').filter(|token| !token.is_empty());
    while let Some(head) = tokens.next() {
        let mut parts = head.splitn(3, '\t');
        let (Some(added), Some(deleted), path) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        let path = match path {
            Some(path) if !path.is_empty() => path,
            // A rename: the new path follows, then the old one.
            _ => match tokens.next() {
                Some(new) => new,
                None => break,
            },
        };
        let binary = added == "-";
        let (code, original_path) = statuses
            .get(path)
            .cloned()
            .unwrap_or_else(|| ("M".to_owned(), None));
        files.push(GitCommitFile {
            path: path.to_owned(),
            status: commit_status(&code).to_owned(),
            additions: (!binary).then(|| added.parse().ok()).flatten(),
            deletions: (!binary).then(|| deleted.parse().ok()).flatten(),
            original_path,
        });
    }
    files
}

/// The commit `reference` names, with the files it changed.
pub async fn commit_detail(path: &Path, reference: &str) -> Result<GitCommitDetail> {
    let (tree, _guard) = enter(path).await?;
    let reference = safe(reference.trim(), "commit")?;
    let out = run(
        &tree,
        &[
            "show".to_owned(),
            "-s".to_owned(),
            "--format=%H%x00%P%x00%an%x00%ae%x00%at%x00%s%x00%b".to_owned(),
            reference.to_owned(),
        ],
    )
    .await?;
    let fields: Vec<&str> = out.splitn(7, '\0').collect();
    let [id, parents, author_name, author_email, time, subject] =
        <[&str; 6]>::try_from(&fields[..6.min(fields.len())]).unwrap_or([""; 6]);
    let body = fields.get(6).copied().unwrap_or("").trim_end().to_owned();
    let parents: Vec<String> = parents.split_whitespace().map(str::to_owned).collect();
    // A merge commit is described by what it brought onto its first parent.
    let base = parents
        .first()
        .cloned()
        .unwrap_or_else(|| EMPTY_TREE.to_owned());
    let numstat = run(
        &tree,
        &[
            "diff".to_owned(),
            "--numstat".to_owned(),
            "-z".to_owned(),
            "--no-color".to_owned(),
            base.clone(),
            id.to_owned(),
        ],
    )
    .await?;
    let names = run(
        &tree,
        &[
            "diff".to_owned(),
            "--name-status".to_owned(),
            "--find-renames".to_owned(),
            "-z".to_owned(),
            "--no-color".to_owned(),
            base,
            id.to_owned(),
        ],
    )
    .await?;
    Ok(GitCommitDetail {
        id: id.to_owned(),
        parents,
        subject: subject.to_owned(),
        body,
        author_name: author_name.to_owned(),
        author_email: author_email.to_owned(),
        timestamp: time.trim().parse::<i64>().unwrap_or(0) * 1000,
        files: commit_files(&numstat, &name_statuses(&names)),
    })
}

/// The unified diff of one file of a commit.
pub async fn commit_diff(path: &Path, reference: &str, file: &str) -> Result<Option<String>> {
    let (tree, _guard) = enter(path).await?;
    let reference = safe(reference.trim(), "commit")?;
    let file = safe_path(file.trim())?;
    let (ok, out, _) = run_git(
        &tree,
        &[
            "show",
            "--no-color",
            "--no-ext-diff",
            "--format=",
            "--first-parent",
            reference,
            "--",
            file,
        ],
        GIT_DEADLINE,
    )
    .await?;
    if !ok || out.trim().is_empty() || out.contains("Binary files ") {
        return Ok(None);
    }
    Ok(Some(out.chars().take(512 * 1024).collect()))
}
