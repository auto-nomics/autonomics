//! Git state and worktree lifecycles, through the `git` command line.
//!
//! Each call runs `git` with a deadline. Nothing here mutates a repository
//! except [`create_worktree`] and [`remove_worktree`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::{AcpError, Result};

const GIT_DEADLINE: Duration = Duration::from_secs(30);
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
}

/// One changed path of a working tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct GitChangedFile {
    /// Path relative to the working tree.
    pub path: String,
    /// `added`, `modified`, `deleted`, `renamed` or `untracked`.
    pub status: String,
    /// `None` for an untracked or binary file.
    pub additions: Option<u32>,
    pub deletions: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct GitDiffSummary {
    pub branch: Option<String>,
    pub head_short: String,
    pub dirty_count: usize,
    pub files: Vec<GitChangedFile>,
}

async fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let mut command = tokio::process::Command::new("git");
    command
        .arg("-C")
        .arg(dir)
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
    let output = tokio::time::timeout(GIT_DEADLINE, command.output())
        .await
        .map_err(|_| AcpError::Timeout(format!("git {}", args.join(" "))))?
        .map_err(|e| AcpError::Process(format!("run git: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(AcpError::Process(format!(
            "git {} failed: {}",
            args.join(" "),
            stderr
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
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
    Ok(Some(GitInfo {
        repo_root: repo_root.display().to_string(),
        branch,
        head_short,
        dirty_count,
        ahead,
        behind,
        is_worktree,
    }))
}

/// List what changed in the working tree at `path` against `HEAD`.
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

    // `-z` keeps paths with quotes or non-ASCII bytes intact.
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
        let mut codes = entry.chars();
        let index = codes.next().unwrap_or(' ');
        let worktree = codes.next().unwrap_or(' ');
        let status = match (index, worktree) {
            ('?', '?') => "untracked",
            ('A', _) | (_, 'A') => "added",
            ('D', _) | (_, 'D') => "deleted",
            ('R', _) | (_, 'R') | ('C', _) | (_, 'C') => {
                let _ = tokens.next();
                "renamed"
            }
            _ => "modified",
        };
        let file = &entry[3..];
        if !file.starts_with(&prefix) {
            continue;
        }
        files.push(GitChangedFile {
            path: file[prefix.len()..].to_owned(),
            status: status.to_owned(),
            additions: None,
            deletions: None,
        });
    }

    // A repository with no commit yet has nothing to compare against.
    if let Ok(numstat) = git(repo_root, &["diff", "--numstat", "HEAD", "--", "."]).await {
        let counts: HashMap<String, (Option<u32>, Option<u32>)> = numstat
            .lines()
            .filter_map(|line| {
                let mut parts = line.split('\t');
                let added = parts.next()?.parse::<u32>().ok();
                let deleted = parts.next()?.parse::<u32>().ok();
                Some((parts.next()?.to_owned(), (added, deleted)))
            })
            .collect();
        for file in &mut files {
            if file.status != "untracked"
                && let Some((additions, deletions)) = counts.get(&format!("{prefix}{}", file.path))
            {
                file.additions = *additions;
                file.deletions = *deletions;
            }
        }
    }
    Ok(Some(GitDiffSummary {
        branch: info.branch,
        head_short: info.head_short,
        dirty_count: info.dirty_count,
        files,
    }))
}

/// The unified diff of one tracked file against `HEAD`, cut at 512 KiB.
/// `None` when the file is untracked or binary.
pub async fn git_file_diff(path: &Path, file: &str) -> Result<Option<String>> {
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
    let out = match git(
        repo_root,
        &["diff", "--no-color", "--no-ext-diff", "HEAD", "--", &spec],
    )
    .await
    {
        Ok(out) => out,
        Err(_) => return Ok(None),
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

        let diff = git_file_diff(dir.path(), "README.md")
            .await
            .unwrap()
            .unwrap();
        assert!(diff.contains("+world"));
        assert!(
            git_file_diff(dir.path(), "notes/new.txt")
                .await
                .unwrap()
                .is_none()
        );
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
