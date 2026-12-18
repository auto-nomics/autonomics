//! Git state and worktree lifecycles, through the `git` command line.
//!
//! Each call runs `git` with a deadline. Nothing here mutates a repository
//! except [`create_worktree`] and [`remove_worktree`]; the operations of the
//! source control view live in [`git_ops`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::{AcpError, Result};

pub(super) const GIT_DEADLINE: Duration = Duration::from_secs(30);
/// Deadline of the calls that talk to a remote.
pub(super) const GIT_REMOTE_DEADLINE: Duration = Duration::from_secs(600);
/// Largest diff returned for one file.
const DIFF_LIMIT: usize = 512 * 1024;

/// What a directory is, as far as Git is concerned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct GitInfo {
    pub repo_root: String,
    /// `None` on a detached head.
    pub branch: Option<String>,
    pub head_short: String,
    /// Changed and untracked entries in the working tree and the index.
    pub dirty_count: usize,
    /// Commits not yet pushed, and commits not yet pulled. `None` without an
    /// upstream branch.
    pub ahead: Option<usize>,
    pub behind: Option<usize>,
    pub is_worktree: bool,
    /// The upstream branch as `remote/branch`, when `HEAD` has one.
    #[serde(default)]
    pub upstream: Option<String>,
}

/// One changed path of a working tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct GitChangedFile {
    /// Path relative to the working tree.
    pub path: String,
    /// The side that changed last, as one word: `added`, `modified`,
    /// `deleted`, `renamed`, `untracked` or `conflicted`.
    pub status: String,
    /// Lines added and removed between `HEAD` and the working tree. `None`
    /// for a binary file.
    pub additions: Option<u32>,
    pub deletions: Option<u32>,
    /// What the index holds relative to `HEAD`: `None`, or `added`,
    /// `modified`, `deleted`, `renamed` or `copied`.
    #[serde(default)]
    pub staged_status: Option<String>,
    /// What the working tree holds relative to the index: `None`, or `added`,
    /// `modified`, `deleted`, `renamed`, `untracked` or `conflicted`.
    #[serde(default)]
    pub unstaged_status: Option<String>,
    /// Lines added and removed between `HEAD` and the index.
    #[serde(default)]
    pub staged_additions: Option<u32>,
    #[serde(default)]
    pub staged_deletions: Option<u32>,
    /// The path a renamed or copied file had before.
    #[serde(default)]
    pub original_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct GitDiffSummary {
    pub branch: Option<String>,
    pub head_short: String,
    pub dirty_count: usize,
    pub files: Vec<GitChangedFile>,
    /// A merge, rebase or cherry-pick that was started and not finished:
    /// `merge`, `rebase` or `cherry-pick`.
    #[serde(default)]
    pub progress: Option<String>,
    /// The upstream branch as `remote/branch`, when `HEAD` has one.
    #[serde(default)]
    pub upstream: Option<String>,
}

/// One reference (branch, remote branch or tag) pointing at a commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct GitHistoryRef {
    /// Full ref name, such as `refs/heads/main`.
    pub id: String,
    /// Short display name, such as `main` or `origin/main`.
    pub name: String,
    /// The commit the ref points at.
    pub revision: String,
    /// `branches`, `remote branches` or `tags`.
    pub category: String,
}

/// Commit line change counts from `git log --shortstat`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct GitCommitStats {
    pub files: u32,
    pub insertions: u32,
    pub deletions: u32,
}

/// One commit of the repository's history graph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct GitHistoryCommit {
    /// Full commit hash.
    pub id: String,
    pub short_id: String,
    pub parent_ids: Vec<String>,
    pub subject: String,
    pub author: String,
    pub author_email: String,
    /// Author time in milliseconds since the Unix epoch.
    pub timestamp: i64,
    pub stats: GitCommitStats,
    pub references: Vec<GitHistoryRef>,
}

/// Commit history and refs of a repository, newest first in topological order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct GitHistory {
    pub branch: Option<String>,
    pub head_short: String,
    pub current_ref: Option<GitHistoryRef>,
    pub remote_ref: Option<GitHistoryRef>,
    pub commits: Vec<GitHistoryCommit>,
    pub has_more: bool,
}

/// Default number of commits returned by [`git_history`].
pub const HISTORY_DEFAULT_LIMIT: usize = 50;
/// Largest page of commits [`git_history`] returns.
pub const HISTORY_MAX_LIMIT: usize = 200;

pub(super) async fn git(dir: &Path, args: &[&str]) -> Result<String> {
    git_within(dir, args, GIT_DEADLINE).await
}

async fn git_within(dir: &Path, args: &[&str], deadline: Duration) -> Result<String> {
    match run_git(dir, args, deadline).await? {
        (true, stdout, _) => Ok(stdout),
        (false, _, stderr) => Err(AcpError::Process(format!(
            "git {} failed: {}",
            args.join(" "),
            stderr.trim()
        ))),
    }
}

/// What a failed `git` call printed, as the error the user reads.
/// Runs `git`, giving back its exit status, stdout and stderr. Only the
/// failures of the call itself (no `git`, a timeout) are errors.
pub(super) async fn run_git(
    dir: &Path,
    args: &[&str],
    deadline: Duration,
) -> Result<(bool, String, String)> {
    let mut command = tokio::process::Command::new("git");
    command
        .arg("-C")
        .arg(dir)
        // Nothing here is ever interactive.
        .env("GIT_EDITOR", "true")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_PAGER", "cat")
        // A session started from inside a repository must not leak its
        // identity into a call made about another one.
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = tokio::time::timeout(deadline, command.output())
        .await
        .map_err(|_| AcpError::Timeout(format!("git {}", args.join(" "))))?
        .map_err(|e| AcpError::Process(format!("run git: {e}")))?;
    Ok((
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    ))
}

pub(super) fn failure(message: impl Into<String>) -> AcpError {
    let text = message.into();
    let text = text.trim();
    AcpError::Conflict(if text.is_empty() {
        "git did not report why it failed".to_owned()
    } else {
        text.to_owned()
    })
}

/// Describe the repository `path` is in, or `None` when it is in none.
pub async fn inspect_git(path: &Path) -> Result<Option<GitInfo>> {
    let repo_root = match git(path, &["rev-parse", "--show-toplevel"]).await {
        Ok(top) => PathBuf::from(top.trim()),
        Err(_) => return Ok(None),
    };
    let head_short = git(&repo_root, &["rev-parse", "--short", "HEAD"])
        .await
        .map(|s| s.trim().to_owned())
        .unwrap_or_default();
    let branch = git(&repo_root, &["symbolic-ref", "--short", "-q", "HEAD"])
        .await
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let dirty_count = git(
        &repo_root,
        &["status", "--porcelain=v1", "--untracked-files=normal"],
    )
    .await?
    .lines()
    .filter(|line| !line.trim().is_empty())
    .count();
    let (ahead, behind) = match git(
        &repo_root,
        &["rev-list", "--left-right", "--count", "HEAD...@{upstream}"],
    )
    .await
    {
        Ok(out) => {
            let mut counts = out
                .split_whitespace()
                .map(|count| count.trim().parse::<usize>().ok());
            (counts.next().flatten(), counts.next().flatten())
        }
        Err(_) => (None, None),
    };
    let is_worktree = match (
        git(&repo_root, &["rev-parse", "--git-dir"]).await,
        git(&repo_root, &["rev-parse", "--git-common-dir"]).await,
    ) {
        (Ok(dir), Ok(common)) => dir.trim() != common.trim(),
        _ => false,
    };
    let upstream = git(&repo_root, &["rev-parse", "--abbrev-ref", "@{upstream}"])
        .await
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    Ok(Some(GitInfo {
        repo_root: repo_root.display().to_string(),
        branch,
        head_short,
        dirty_count,
        ahead,
        behind,
        is_worktree,
        upstream,
    }))
}

fn side_status(code: char) -> Option<&'static str> {
    match code {
        'M' | 'T' => Some("modified"),
        'A' => Some("added"),
        'D' => Some("deleted"),
        'R' => Some("renamed"),
        'C' => Some("copied"),
        _ => None,
    }
}

/// An unfinished merge, rebase or cherry-pick of the repository at `root`.
pub(super) fn progress_of(root: &Path) -> Option<&'static str> {
    let Ok(git_dir) = std::fs::canonicalize(root.join(".git")) else {
        return None;
    };
    let has = |name: &str| git_dir.join(name).exists();
    if has("CHERRY_PICK_HEAD") {
        Some("cherry-pick")
    } else if has("rebase-merge") || has("rebase-apply") {
        Some("rebase")
    } else if has("MERGE_HEAD") {
        Some("merge")
    } else {
        None
    }
}

/// Line counts per path of one diff, or `None` when `git` could not make the
/// diff (a repository without a commit has no `HEAD`).
async fn numstat_counts(
    repo_root: &Path,
    args: &[&str],
) -> Option<HashMap<String, (Option<u32>, Option<u32>)>> {
    let numstat = git(repo_root, args).await.ok()?;
    Some(
        numstat
            .lines()
            .filter_map(|line| {
                // A path with a tab in it is quoted; skip those rather than
                // attribute their counts to another file.
                if line.starts_with('"') {
                    return None;
                }
                let mut parts = line.split('\t');
                let added = parts.next()?;
                let deleted = parts.next()?;
                let binary = added == "-";
                Some((
                    parts.next()?.to_owned(),
                    (
                        if binary {
                            None
                        } else {
                            added.parse::<u32>().ok()
                        },
                        if binary {
                            None
                        } else {
                            deleted.parse::<u32>().ok()
                        },
                    ),
                ))
            })
            .collect(),
    )
}

/// List what changed in the working tree at `path`, on the index and in the
/// working tree, against `HEAD`.
pub async fn git_diff_summary(path: &Path) -> Result<Option<GitDiffSummary>> {
    let Some(info) = inspect_git(path).await? else {
        return Ok(None);
    };
    let repo_root = Path::new(&info.repo_root);
    let mut prefix = path
        .strip_prefix(repo_root)
        .map(|rest| rest.display().to_string())
        .unwrap_or_default();
    if !prefix.is_empty() {
        prefix.push('/');
    }

    // `-z` keeps paths with quotes or non-ASCII bytes intact. A renamed or
    // copied path is followed by the path it had before.
    let status = git(
        repo_root,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
    )
    .await?;
    let mut tokens = status.split('\0');
    let mut files = Vec::new();
    while let Some(entry) = tokens.next() {
        if entry.len() < 3 {
            continue;
        }
        let bytes = entry.as_bytes();
        let (index, worktree) = (bytes[0] as char, bytes[1] as char);
        let file = &entry[3..];
        if !file.starts_with(&prefix) {
            continue;
        }
        let original_path = matches!((index, worktree), ('R', _) | ('C', _) | (_, 'R') | (_, 'C'))
            .then(|| tokens.next())
            .flatten()
            .map(|old| old[prefix.len().min(old.len())..].to_owned())
            .filter(|old| !old.is_empty());
        let conflicted = matches!(index, 'U')
            || matches!(worktree, 'U')
            || (index, worktree) == ('A', 'A')
            || (index, worktree) == ('D', 'D');
        let untracked = (index, worktree) == ('?', '?');
        let staged_status = if conflicted || untracked {
            None
        } else {
            side_status(index)
        };
        let unstaged_status = if conflicted {
            Some("conflicted")
        } else if untracked || (index, worktree) == ('A', 'A') {
            Some("untracked")
        } else {
            side_status(worktree)
        };
        let status = if conflicted {
            "conflicted"
        } else if untracked {
            "untracked"
        } else {
            unstaged_status.or(staged_status).unwrap_or("modified")
        };
        files.push(GitChangedFile {
            path: file[prefix.len()..].to_owned(),
            status: status.to_owned(),
            additions: None,
            deletions: None,
            staged_status: staged_status.map(str::to_owned),
            unstaged_status: unstaged_status.map(str::to_owned),
            staged_additions: None,
            staged_deletions: None,
            original_path,
        });
    }

    // A repository with no commit yet has nothing to compare against.
    let total = numstat_counts(
        repo_root,
        &["diff", "--numstat", "--no-renames", "HEAD", "--", "."],
    )
    .await;
    let staged = numstat_counts(
        repo_root,
        &[
            "diff",
            "--cached",
            "--numstat",
            "--no-renames",
            "HEAD",
            "--",
            ".",
        ],
    )
    .await;
    for file in &mut files {
        let key = format!("{prefix}{}", file.path);
        if file.status == "untracked" {
            continue;
        }
        if let Some((additions, deletions)) = total.as_ref().and_then(|c| c.get(&key)) {
            file.additions = *additions;
            file.deletions = *deletions;
        }
        if let Some((additions, deletions)) = staged.as_ref().and_then(|c| c.get(&key)) {
            file.staged_additions = *additions;
            file.staged_deletions = *deletions;
        }
    }
    Ok(Some(GitDiffSummary {
        branch: info.branch,
        head_short: info.head_short,
        dirty_count: info.dirty_count,
        files,
        progress: progress_of(repo_root).map(str::to_owned),
        upstream: info.upstream,
    }))
}

/// Parse `git log --shortstat` counts such as ` 3 files changed, 12 insertions(+), 4 deletions(-)`.
fn parse_commit_stats(text: &str) -> GitCommitStats {
    let count_before = |needle: &str| -> u32 {
        let Some(index) = text.find(needle) else {
            return 0;
        };
        text[..index]
            .split(|c: char| !c.is_ascii_digit())
            .rfind(|part| !part.is_empty())
            .and_then(|part| part.parse().ok())
            .unwrap_or(0)
    };
    GitCommitStats {
        files: count_before("file"),
        insertions: count_before("insertion"),
        deletions: count_before("deletion"),
    }
}

fn history_ref_category(id: &str) -> Option<&'static str> {
    if id.starts_with("refs/heads/") {
        Some("branches")
    } else if id.starts_with("refs/remotes/") {
        Some("remote branches")
    } else if id.starts_with("refs/tags/") {
        Some("tags")
    } else {
        None
    }
}

fn history_ref_order(category: &str) -> u8 {
    match category {
        "branches" => 1,
        "remote branches" => 2,
        "tags" => 3,
        _ => 99,
    }
}

/// Commit history and refs for the graph view, newest first in topological order.
/// `limit` is clamped to [`HISTORY_DEFAULT_LIMIT`]..=[`HISTORY_MAX_LIMIT`].
pub async fn git_history(path: &Path, limit: Option<usize>) -> Result<Option<GitHistory>> {
    let Some(info) = inspect_git(path).await? else {
        return Ok(None);
    };
    let repo_root = Path::new(&info.repo_root);
    let limit = limit
        .unwrap_or(HISTORY_DEFAULT_LIMIT)
        .clamp(1, HISTORY_MAX_LIMIT);

    // Refs across branches, remotes and tags, with annotated tags peeled to
    // their target commit.
    let mut refs: Vec<GitHistoryRef> = Vec::new();
    if let Ok(raw) = git(
        repo_root,
        &[
            "for-each-ref",
            "--format=%(objectname)%00%(refname)%00%(*objectname)",
        ],
    )
    .await
    {
        for line in raw.lines() {
            let mut parts = line.split('\0');
            let object = parts.next().unwrap_or("").trim();
            let id = parts.next().unwrap_or("").trim();
            let peeled = parts.next().unwrap_or("").trim();
            if id == "refs/remotes/origin/HEAD" || id.ends_with("/HEAD") {
                continue;
            }
            let Some(category) = history_ref_category(id) else {
                continue;
            };
            let name = id
                .strip_prefix("refs/heads/")
                .or_else(|| id.strip_prefix("refs/remotes/"))
                .or_else(|| id.strip_prefix("refs/tags/"))
                .unwrap_or(id);
            let revision = if category == "tags" && !peeled.is_empty() {
                peeled
            } else {
                object
            };
            if revision.is_empty() {
                continue;
            }
            refs.push(GitHistoryRef {
                id: id.to_owned(),
                name: name.to_owned(),
                revision: revision.to_owned(),
                category: category.to_owned(),
            });
        }
    }
    refs.sort_by(|a, b| {
        history_ref_order(&a.category)
            .cmp(&history_ref_order(&b.category))
            .then_with(|| a.name.cmp(&b.name))
    });

    let head_oid = git(repo_root, &["rev-parse", "--verify", "HEAD"])
        .await
        .ok()
        .map(|out| out.trim().to_owned())
        .filter(|out| !out.is_empty());
    let branch = git(repo_root, &["symbolic-ref", "--short", "-q", "HEAD"])
        .await
        .ok()
        .map(|out| out.trim().to_owned())
        .filter(|out| !out.is_empty());

    let current_ref = head_oid.as_ref().and_then(|head| {
        let branch = branch.as_ref()?;
        let id = format!("refs/heads/{branch}");
        Some(
            refs.iter()
                .find(|reference| reference.id == id && &reference.revision == head)
                .cloned()
                .unwrap_or_else(|| GitHistoryRef {
                    id,
                    name: branch.clone(),
                    revision: head.clone(),
                    category: "branches".to_owned(),
                }),
        )
    });

    let remote_ref = match git(
        repo_root,
        &[
            "rev-parse",
            "--abbrev-ref",
            "--symbolic-full-name",
            "@{upstream}",
        ],
    )
    .await
    {
        Ok(out) => {
            let upstream = out.trim().to_owned();
            if upstream.is_empty() {
                None
            } else {
                let id = format!("refs/remotes/{upstream}");
                refs.iter()
                    .find(|reference| reference.id == id)
                    .cloned()
                    .or_else(|| {
                        refs.iter()
                            .find(|reference| reference.id == format!("refs/heads/{upstream}"))
                            .cloned()
                    })
                    .or_else(|| {
                        Some(GitHistoryRef {
                            id,
                            name: upstream,
                            revision: String::new(),
                            category: "remote branches".to_owned(),
                        })
                    })
            }
        }
        Err(_) => None,
    }
    .filter(|reference| !reference.revision.is_empty());

    let mut commits = Vec::new();
    if head_oid.is_some() {
        let max_count = format!("--max-count={}", limit + 1);
        let log_format = "--format=%x1e%H%x1f%h%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%s";
        let out = git(
            repo_root,
            &[
                "log",
                "--no-show-signature",
                "--no-color",
                "--topo-order",
                "--decorate=full",
                "--shortstat",
                &max_count,
                log_format,
                "--branches",
                "--remotes",
                "--tags",
                "HEAD",
            ],
        )
        .await?;
        for chunk in out.split('\x1e') {
            if chunk.trim().is_empty() {
                continue;
            }
            let mut fields = chunk.splitn(7, '\x1f');
            let (Some(id), Some(short_id), Some(parents), Some(author), Some(email), Some(at)) = (
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
            ) else {
                continue;
            };
            let tail = fields.next().unwrap_or("");
            let (subject, rest) = match tail.split_once('\n') {
                Some((subject, rest)) => (subject, rest),
                None => (tail, ""),
            };
            let id = id.trim();
            if id.is_empty() {
                continue;
            }
            let references = refs
                .iter()
                .filter(|reference| reference.revision == id)
                .cloned()
                .collect();
            commits.push(GitHistoryCommit {
                id: id.to_owned(),
                short_id: short_id.trim().to_owned(),
                parent_ids: parents.split_whitespace().map(str::to_owned).collect(),
                subject: subject.trim_end_matches('\r').to_owned(),
                author: author.to_owned(),
                author_email: email.to_owned(),
                timestamp: at.trim().parse::<i64>().unwrap_or(0).saturating_mul(1000),
                stats: parse_commit_stats(rest),
                references,
            });
        }
    }
    let has_more = commits.len() > limit;
    commits.truncate(limit);

    Ok(Some(GitHistory {
        branch,
        head_short: info.head_short,
        current_ref,
        remote_ref,
        commits,
        has_more,
    }))
}

/// Which two versions of a file a diff compares.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum GitDiffSide {
    /// The index against `HEAD`.
    Staged,
    /// The working tree against the index.
    Unstaged,
    /// The working tree against `HEAD`, and an untracked file against nothing.
    All,
}

/// The unified diff of one file, cut at 512 KiB.
///
/// [`GitDiffSide::Staged`] compares the index with `HEAD`,
/// [`GitDiffSide::Unstaged`] the working tree with the index, and
/// [`GitDiffSide::All`] the working tree with `HEAD` (an untracked file is
/// shown as wholly added). `None` when there is no text diff.
pub async fn git_file_diff(path: &Path, file: &str, side: GitDiffSide) -> Result<Option<String>> {
    let Some(info) = inspect_git(path).await? else {
        return Err(AcpError::NotFound(format!(
            "{} is not in a git repository",
            path.display()
        )));
    };
    let repo_root = Path::new(&info.repo_root);
    let mut spec = path
        .strip_prefix(repo_root)
        .map(|rest| rest.display().to_string())
        .unwrap_or_default();
    if !spec.is_empty() {
        spec.push('/');
    }
    spec.push_str(file);
    let common = ["--no-color", "--no-ext-diff"];
    let args: Vec<&str> = match side {
        GitDiffSide::Staged => [
            "diff", common[0], common[1], "--cached", "HEAD", "--", &spec,
        ]
        .to_vec(),
        GitDiffSide::Unstaged => ["diff", common[0], common[1], "--", &spec].to_vec(),
        GitDiffSide::All => {
            let tracked = git(repo_root, &["ls-files", "--error-unmatch", "--", &spec])
                .await
                .is_ok();
            if tracked {
                ["diff", common[0], common[1], "HEAD", "--", &spec].to_vec()
            } else {
                // `--no-index` exits with 1 when the files differ.
                [
                    "diff",
                    common[0],
                    common[1],
                    "--no-index",
                    "--",
                    "/dev/null",
                    &spec,
                ]
                .to_vec()
            }
        }
    };
    // `diff --no-index` exits with 1 when the files differ, which is the
    // only outcome that matters for an untracked file.
    let no_index = args.contains(&"--no-index");
    let out = match run_git(repo_root, &args, GIT_DEADLINE).await? {
        (true, stdout, _) => stdout,
        (false, stdout, _) if no_index => stdout,
        (false, _, _) => return Ok(None),
    };
    if out.trim().is_empty() || out.contains("Binary files ") {
        return Ok(None);
    }
    Ok(Some(out.chars().take(DIFF_LIMIT).collect()))
}

/// Add a worktree of the repository at `repo`, on `path`.
///
/// `branch` is created from `base_ref`. An existing `branch` is checked out
/// only when `reuse_branch` is set: it may be checked out elsewhere, or hold
/// work the caller did not mean to build on.
pub async fn create_worktree(
    repo: &Path,
    path: &Path,
    branch: &str,
    base_ref: &str,
    reuse_branch: bool,
) -> Result<()> {
    let exists = git(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}"),
        ],
    )
    .await
    .is_ok();
    if exists && !reuse_branch {
        return Err(AcpError::Conflict(format!(
            "branch `{branch}` already exists"
        )));
    }
    let shown = path.display().to_string();
    if exists {
        git(repo, &["worktree", "add", &shown, branch]).await?;
    } else {
        git(repo, &["worktree", "add", "-b", branch, &shown, base_ref]).await?;
    }
    Ok(())
}

/// Remove the worktree at `path` from its repository. `force` discards
/// uncommitted changes and untracked files in it.
pub async fn remove_worktree(repo: &Path, path: &Path, force: bool) -> Result<()> {
    let shown = path.display().to_string();
    let mut args = vec!["worktree", "remove"];
    if force {
        args.push("--force");
    }
    args.push(&shown);
    git(repo, &args).await?;
    Ok(())
}

/// Delete a local branch, whether or not it was merged.
pub async fn delete_branch(repo: &Path, branch: &str) -> Result<()> {
    git(repo, &["branch", "-D", branch]).await?;
    Ok(())
}

/// Forget worktree records whose directories are gone.
pub async fn prune_worktrees(repo: &Path) -> Result<()> {
    git(repo, &["worktree", "prune"]).await?;
    Ok(())
}

#[cfg(test)]
pub(in crate::workspace) mod tests {
    use super::*;

    /// Configure a repository enough for commits and worktrees.
    pub(in crate::workspace) async fn init(repo: &Path) {
        git(repo, &["init", "-q", "-b", "main"]).await.unwrap();
        git(repo, &["config", "user.email", "test@example.invalid"])
            .await
            .unwrap();
        git(repo, &["config", "user.name", "Test"]).await.unwrap();
        git(repo, &["config", "commit.gpgsign", "false"])
            .await
            .unwrap();
        std::fs::write(repo.join("README.md"), "hello\n").unwrap();
        git(repo, &["add", "."]).await.unwrap();
        git(repo, &["commit", "-q", "-m", "init"]).await.unwrap();
    }

    #[tokio::test]
    async fn outside_a_repository_there_is_no_git_info() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(inspect_git(dir.path()).await.unwrap(), None);
        assert!(git_diff_summary(dir.path()).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn describes_changes_and_diffs_one_file() {
        let dir = tempfile::tempdir().unwrap();
        init(dir.path()).await;
        std::fs::write(dir.path().join("README.md"), "hello\nworld\n").unwrap();
        std::fs::create_dir_all(dir.path().join("notes")).unwrap();
        std::fs::write(dir.path().join("notes/new.txt"), "fresh\n").unwrap();

        let info = inspect_git(dir.path()).await.unwrap().unwrap();
        assert_eq!(info.branch.as_deref(), Some("main"));
        assert!(!info.is_worktree);
        assert_eq!(info.dirty_count, 2);
        assert_eq!((info.ahead, info.behind), (None, None));

        let summary = git_diff_summary(dir.path()).await.unwrap().unwrap();
        let readme = summary
            .files
            .iter()
            .find(|file| file.path == "README.md")
            .unwrap();
        assert_eq!(
            (readme.status.as_str(), readme.additions, readme.deletions),
            ("modified", Some(1), Some(0))
        );
        let added = summary
            .files
            .iter()
            .find(|file| file.path == "notes/new.txt")
            .unwrap();
        assert_eq!(
            (added.status.as_str(), added.additions),
            ("untracked", None)
        );

        let diff = git_file_diff(dir.path(), "README.md", GitDiffSide::All)
            .await
            .unwrap()
            .unwrap();
        assert!(diff.contains("+world"));
        // An untracked file is shown as wholly added.
        let fresh = git_file_diff(dir.path(), "notes/new.txt", GitDiffSide::All)
            .await
            .unwrap()
            .unwrap();
        assert!(fresh.contains("+fresh"));
        assert!(
            git_file_diff(dir.path(), "notes/new.txt", GitDiffSide::Unstaged)
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn history_lists_commits_refs_and_stats() {
        let dir = tempfile::tempdir().unwrap();
        init(dir.path()).await;
        git(dir.path(), &["checkout", "-q", "-b", "feature"])
            .await
            .unwrap();
        std::fs::write(dir.path().join("feature.txt"), "one\ntwo\n").unwrap();
        git(dir.path(), &["add", "."]).await.unwrap();
        git(dir.path(), &["commit", "-q", "-m", "feature work"])
            .await
            .unwrap();
        git(dir.path(), &["checkout", "-q", "main"]).await.unwrap();
        std::fs::write(dir.path().join("README.md"), "hello\nagain\n").unwrap();
        git(dir.path(), &["commit", "-qam", "main work"])
            .await
            .unwrap();
        git(
            dir.path(),
            &["merge", "--no-ff", "-q", "feature", "-m", "merge feature"],
        )
        .await
        .unwrap();

        let history = git_history(dir.path(), None).await.unwrap().unwrap();
        assert_eq!(history.branch.as_deref(), Some("main"));
        assert!(!history.head_short.is_empty());
        let current = history.current_ref.as_ref().unwrap();
        assert_eq!(current.id, "refs/heads/main");
        assert_eq!(history.commits.len(), 4);
        assert_eq!(history.commits[0].subject, "merge feature");
        assert_eq!(history.commits[0].id, current.revision);
        assert_eq!(history.commits[0].parent_ids.len(), 2);
        assert!(!history.has_more);
        assert!(
            history.commits[0]
                .references
                .iter()
                .any(|reference| reference.id == "refs/heads/main")
        );
        let feature = history
            .commits
            .iter()
            .find(|commit| commit.subject == "feature work")
            .unwrap();
        assert!(
            feature
                .references
                .iter()
                .any(|reference| reference.id == "refs/heads/feature")
        );
        assert_eq!(feature.stats.insertions, 2);
        assert_eq!(feature.stats.files, 1);
        assert!(!feature.author.is_empty());
        assert!(feature.timestamp > 0);

        let page = git_history(dir.path(), Some(1)).await.unwrap().unwrap();
        assert_eq!(page.commits.len(), 1);
        assert!(page.has_more);
    }

    #[tokio::test]
    async fn history_of_an_empty_repository_has_no_commits() {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q", "-b", "main"])
            .await
            .unwrap();
        let history = git_history(dir.path(), None).await.unwrap().unwrap();
        assert_eq!(history.branch.as_deref(), Some("main"));
        assert!(history.commits.is_empty());
        assert!(!history.has_more);
        assert!(history.current_ref.is_none());
    }

    #[tokio::test]
    async fn worktree_adds_on_a_new_or_existing_branch_and_removes() {
        let dir = tempfile::tempdir().unwrap();
        init(dir.path()).await;
        let worktrees = tempfile::tempdir().unwrap();
        let first = worktrees.path().join("first");
        let second = worktrees.path().join("second");

        create_worktree(dir.path(), &first, "feature", "main", false)
            .await
            .unwrap();
        let info = inspect_git(&first).await.unwrap().unwrap();
        assert_eq!(
            (info.branch.as_deref(), info.is_worktree),
            (Some("feature"), true)
        );

        assert!(matches!(
            create_worktree(dir.path(), &second, "feature", "main", false)
                .await
                .unwrap_err(),
            AcpError::Conflict(_)
        ));
        // Git itself refuses a branch that is checked out in another worktree.
        create_worktree(dir.path(), &second, "feature", "main", true)
            .await
            .unwrap_err();
        assert!(!second.exists());
        remove_worktree(dir.path(), &first, false).await.unwrap();
        create_worktree(dir.path(), &second, "feature", "main", true)
            .await
            .unwrap();
        assert!(second.join("README.md").is_file());

        std::fs::write(second.join("scratch.txt"), "uncommitted").unwrap();
        remove_worktree(dir.path(), &second, false)
            .await
            .unwrap_err();
        assert!(second.join("scratch.txt").is_file());
        remove_worktree(dir.path(), &second, true).await.unwrap();
        assert!(!first.exists());
        assert!(!second.exists());
        delete_branch(dir.path(), "feature").await.unwrap();
        prune_worktrees(dir.path()).await.unwrap();
        assert!(
            git(
                dir.path(),
                &["rev-parse", "--verify", "--quiet", "refs/heads/feature"]
            )
            .await
            .is_err()
        );
    }
}

#[cfg(test)]
mod ops_tests {
    use super::tests::init;
    use super::*;
    use crate::workspace::git_ops as ops;
    use ops::{
        ChangeAction, CheckoutInput, CommitInput, CreateBranchInput, PushInput, StashInput, change,
        checkout, commit, commit_detail, delete_branch, fetch, list_refs, list_stash, push,
    };

    /// A clone of a local bare repository, so pushes have somewhere to go.
    async fn clone_of(remote: &Path) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        git(
            dir.path(),
            &[
                "clone",
                "-q",
                remote.to_str().unwrap(),
                dir.path().to_str().unwrap(),
            ],
        )
        .await
        .unwrap();
        for (key, value) in [
            ("user.email", "test@example.invalid"),
            ("user.name", "Test"),
        ] {
            git(dir.path(), &["config", key, value]).await.unwrap();
        }
        dir
    }

    async fn bare() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q", "--bare", "-b", "main"])
            .await
            .unwrap();
        dir
    }

    #[tokio::test]
    async fn status_tells_staged_from_unstaged_and_follows_stage_discard() {
        let dir = tempfile::tempdir().unwrap();
        init(dir.path()).await;
        std::fs::write(
            dir.path().join("README.md"),
            "hello
staged
",
        )
        .unwrap();
        git(dir.path(), &["add", "README.md"]).await.unwrap();
        std::fs::write(
            dir.path().join("README.md"),
            "hello
staged
later
",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("scratch.txt"),
            "tmp
",
        )
        .unwrap();

        let readme = |summary: &GitDiffSummary| {
            summary
                .files
                .iter()
                .find(|file| file.path == "README.md")
                .unwrap()
                .clone()
        };
        let summary = git_diff_summary(dir.path()).await.unwrap().unwrap();
        let file = readme(&summary);
        assert_eq!(file.staged_status.as_deref(), Some("modified"));
        assert_eq!(file.unstaged_status.as_deref(), Some("modified"));
        assert_eq!(
            (file.staged_additions, file.staged_deletions),
            (Some(1), Some(0))
        );
        assert_eq!((file.additions, file.deletions), (Some(2), Some(0)));
        let scratch = summary
            .files
            .iter()
            .find(|file| file.path == "scratch.txt")
            .unwrap();
        assert_eq!(scratch.unstaged_status.as_deref(), Some("untracked"));
        assert_eq!(scratch.staged_status, None);
        assert_eq!(summary.progress, None);

        // Staging the untracked file moves it to the index.
        change(dir.path(), ChangeAction::Stage, &["scratch.txt".to_owned()])
            .await
            .unwrap();
        let summary = git_diff_summary(dir.path()).await.unwrap().unwrap();
        let scratch = summary
            .files
            .iter()
            .find(|file| file.path == "scratch.txt")
            .unwrap();
        assert_eq!(scratch.staged_status.as_deref(), Some("added"));
        assert_eq!(scratch.unstaged_status, None);

        // Discarding keeps the staged part and drops the later edit.
        change(dir.path(), ChangeAction::Discard, &["README.md".to_owned()])
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("README.md")).unwrap(),
            "hello\nstaged\n"
        );

        // Unstaging puts the change back into the working tree only.
        change(dir.path(), ChangeAction::Unstage, &[])
            .await
            .unwrap();
        let summary = git_diff_summary(dir.path()).await.unwrap().unwrap();
        let file = readme(&summary);
        assert_eq!(file.staged_status, None);
        assert_eq!(file.unstaged_status.as_deref(), Some("modified"));

        // Discarding an untracked file removes it; discarding all restores HEAD.
        change(
            dir.path(),
            ChangeAction::Discard,
            &["scratch.txt".to_owned()],
        )
        .await
        .unwrap();
        assert!(!dir.path().join("scratch.txt").exists());
        change(dir.path(), ChangeAction::Discard, &[])
            .await
            .unwrap();
        let summary = git_diff_summary(dir.path()).await.unwrap().unwrap();
        assert!(summary.files.is_empty());
    }

    #[tokio::test]
    async fn a_path_that_escapes_the_working_tree_or_poses_as_an_option_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        init(dir.path()).await;
        for path in ["../README.md", "/etc/passwd", "--force"] {
            assert!(
                change(dir.path(), ChangeAction::Discard, &[path.to_owned()])
                    .await
                    .is_err(),
                "{path} must be refused"
            );
        }
        assert!(
            checkout(
                dir.path(),
                &CheckoutInput {
                    reference: "--orphan".to_owned(),
                    detached: false,
                }
            )
            .await
            .is_err()
        );
        let before = git_diff_summary(dir.path()).await.unwrap().unwrap();
        assert!(before.files.is_empty());
    }

    #[tokio::test]
    async fn commit_reports_what_git_said_when_nothing_can_be_committed() {
        let dir = tempfile::tempdir().unwrap();
        init(dir.path()).await;
        let error = commit(
            dir.path(),
            &CommitInput {
                message: "empty".to_owned(),
                ..CommitInput::default()
            },
        )
        .await
        .unwrap_err();
        assert!(matches!(error, AcpError::Conflict(_)), "{error}");
        let error = commit(dir.path(), &CommitInput::default())
            .await
            .unwrap_err();
        assert!(error.to_string().contains("no commit message"), "{error}");
    }

    #[tokio::test]
    async fn commits_pushes_pulls_and_lists_what_the_remote_knows() {
        let remote = bare().await;
        let dir = clone_of(remote.path()).await;
        // The bare repository is empty: give it a first commit.
        std::fs::write(dir.path().join("README.md"), "first\n").unwrap();
        change(dir.path(), ChangeAction::Stage, &[]).await.unwrap();
        let hash = commit(
            dir.path(),
            &CommitInput {
                message: "first".to_owned(),
                after: ops::CommitAfter::Push,
                ..CommitInput::default()
            },
        )
        .await
        .unwrap();
        let info = inspect_git(dir.path()).await.unwrap().unwrap();
        assert_eq!(info.head_short, hash);
        assert_eq!(info.upstream.as_deref(), Some("origin/main"));
        assert_eq!((info.ahead, info.behind), (Some(0), Some(0)));

        // A second clone moves the remote on; pulling brings it here.
        let other = clone_of(remote.path()).await;
        std::fs::write(other.path().join("other.txt"), "other\n").unwrap();
        change(other.path(), ChangeAction::Stage, &[])
            .await
            .unwrap();
        commit(
            other.path(),
            &CommitInput {
                message: "other".to_owned(),
                all: true,
                after: ops::CommitAfter::Push,
                ..CommitInput::default()
            },
        )
        .await
        .unwrap();
        fetch(dir.path(), &Default::default()).await.unwrap();
        assert_eq!(
            inspect_git(dir.path()).await.unwrap().unwrap().behind,
            Some(1)
        );
        ops::pull(dir.path(), &Default::default()).await.unwrap();
        assert!(dir.path().join("other.txt").exists());

        let refs = list_refs(dir.path()).await.unwrap();
        assert_eq!(refs.current.as_deref(), Some("main"));
        assert_eq!(refs.upstream.as_deref(), Some("origin/main"));
        assert_eq!(refs.remotes[0].name, "origin");
        assert!(!refs.remotes[0].fetch_url.is_empty());
        let names: Vec<&str> = refs
            .branches
            .iter()
            .map(|branch| branch.name.as_str())
            .collect();
        assert_eq!(
            names[0], "main",
            "the current branch comes first: {names:?}"
        );
        assert_eq!(names.len(), 3, "{names:?}");
        assert!(refs.branches[0].current && !refs.branches[0].in_worktree);
        assert!(refs.branches.iter().skip(1).all(|branch| !branch.current));
        assert_eq!(
            refs.branches
                .iter()
                .find(|branch| branch.name == "origin/main")
                .unwrap()
                .remote
                .as_deref(),
            Some("origin")
        );

        // A branch is created, pushed with an upstream, then deleted on both.
        ops::create_branch(
            dir.path(),
            &CreateBranchInput {
                name: "topic".to_owned(),
                from: None,
                checkout: true,
            },
        )
        .await
        .unwrap();
        // Without an upstream a plain push refuses, as `git push` does;
        // publishing picks the remote and records the upstream.
        assert!(push(dir.path(), &PushInput::default()).await.is_err());
        ops::publish(dir.path(), None).await.unwrap();
        let names: Vec<String> = list_refs(dir.path())
            .await
            .unwrap()
            .branches
            .into_iter()
            .map(|branch| branch.name)
            .collect();
        assert!(names.contains(&"origin/topic".to_owned()));
        ops::delete_branch(
            dir.path(),
            &ops::DeleteRefInput {
                name: "origin/topic".to_owned(),
                remote: Some("origin".to_owned()),
                force: false,
            },
        )
        .await
        .unwrap();
        checkout(
            dir.path(),
            &CheckoutInput {
                reference: "main".to_owned(),
                detached: false,
            },
        )
        .await
        .unwrap();
        delete_branch(
            dir.path(),
            &ops::DeleteRefInput {
                name: "topic".to_owned(),
                remote: None,
                force: false,
            },
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn a_failed_push_comes_back_with_gits_message() {
        let remote = bare().await;
        let dir = clone_of(remote.path()).await;
        std::fs::write(dir.path().join("README.md"), "here\n").unwrap();
        change(dir.path(), ChangeAction::Stage, &[]).await.unwrap();
        commit(
            dir.path(),
            &CommitInput {
                message: "here".to_owned(),
                ..CommitInput::default()
            },
        )
        .await
        .unwrap();
        let other = clone_of(remote.path()).await;
        std::fs::write(other.path().join("README.md"), "there\n").unwrap();
        change(other.path(), ChangeAction::Stage, &[])
            .await
            .unwrap();
        commit(
            other.path(),
            &CommitInput {
                message: "there".to_owned(),
                ..CommitInput::default()
            },
        )
        .await
        .unwrap();
        push(
            other.path(),
            &PushInput {
                remote: Some("origin".to_owned()),
                set_upstream: true,
                ..PushInput::default()
            },
        )
        .await
        .unwrap();
        let error = push(
            dir.path(),
            &PushInput {
                remote: Some("origin".to_owned()),
                ..PushInput::default()
            },
        )
        .await
        .unwrap_err();
        assert!(
            matches!(error, AcpError::Conflict(ref message) if message.contains("rejected") || message.contains("fetch first")),
            "{error}"
        );
    }

    #[tokio::test]
    async fn stashes_come_back_and_commit_details_list_files() {
        let dir = tempfile::tempdir().unwrap();
        init(dir.path()).await;
        std::fs::write(dir.path().join("README.md"), "changed\n").unwrap();
        std::fs::write(dir.path().join("new.txt"), "new\n").unwrap();
        ops::stash_push(
            dir.path(),
            &StashInput {
                include_untracked: true,
                message: Some("wip".to_owned()),
                ..StashInput::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("README.md")).unwrap(),
            "hello\n"
        );
        assert!(!dir.path().join("new.txt").exists());
        let stash = list_stash(dir.path()).await.unwrap();
        assert_eq!(stash.len(), 1);
        assert!(
            stash[0].message.starts_with("On main: wip"),
            "{}",
            stash[0].message
        );
        ops::stash_apply(dir.path(), Some(0), true).await.unwrap();
        assert!(list_stash(dir.path()).await.unwrap().is_empty());
        assert!(dir.path().join("new.txt").exists());

        // The first commit renamed nothing and touched one file.
        let detail = commit_detail(dir.path(), "HEAD").await.unwrap();
        assert_eq!(detail.subject, "init");
        assert_eq!(detail.files.len(), 1);
        assert_eq!(detail.files[0].path, "README.md");
        assert_eq!(detail.files[0].status, "added");
        assert!(detail.author_email.contains('@'));
        assert!(
            ops::commit_diff(dir.path(), "HEAD", "README.md")
                .await
                .unwrap()
                .is_some()
        );
    }
}
