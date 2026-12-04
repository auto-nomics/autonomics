//! Git history for manuscript projects.
//!
//! Every published snapshot is also committed to a bare repository kept beside
//! the project (`<project>/history.git`). The snapshot store stays the source
//! of truth for the current state and for compare-and-swap; the repository adds
//! what that store cannot offer: one commit for a set of files, diffs between
//! any two versions, and restoring a whole project.
//!
//! The repository exists only when the VFS maps to a local directory, and
//! libgit2 runs in-process: no `git` executable, remote or credential.
use super::*;
use git2::{Delta, DiffFormat, ObjectType, Oid, Repository, Signature, Time, Tree};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Repository directory inside the project.
pub const GIT_DIR: &str = "history.git";
/// The file that describes the project in every commit.
pub const METADATA: &str = ".autonomics/project.json";
const BRANCH: &str = "refs/heads/main";
const REGULAR: i32 = 0o100644;
const DIRECTORY: i32 = 0o040000;

/// One commit in the project's history.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GitCommit {
    pub id: String,
    /// Full hash of the parent; empty for the first commit.
    pub parent: String,
    pub author: String,
    /// First line of the commit message.
    pub message: String,
    pub created_at: String,
    /// Files added, deleted or modified relative to the parent.
    pub changed: usize,
}

/// One file's change between two versions.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GitChange {
    /// `added`, `deleted` or `modified`.
    pub status: String,
    pub path: String,
    /// Unified diff. Empty for binary files.
    pub patch: String,
    pub binary: bool,
    /// The whole file before and after the change, for a side-by-side view.
    /// Empty when the file did not exist on that side, or is binary.
    #[serde(default)]
    pub before: String,
    #[serde(default)]
    pub after: String,
}

/// A commit with the changes it introduced.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GitCommitDetail {
    #[serde(flatten)]
    pub commit: GitCommit,
    pub changes: Vec<GitChange>,
}

/// What a commit records about the project beside its files.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Metadata {
    title: String,
    main_file: String,
    #[serde(default)]
    article_ids: Vec<String>,
    /// Asset path → the store's blob id and the asset's revision.
    #[serde(default)]
    assets: BTreeMap<String, AssetVersion>,
    #[serde(default)]
    file_revisions: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AssetVersion {
    blob: String,
    revision: u64,
}

fn git_error(error: git2::Error) -> Error {
    Error::Invalid(format!("git history: {error}"))
}

/// Only exact object ids: no revision ranges, options or ref names.
fn parse_commit_id(commit: &str) -> Result<Oid> {
    if commit.len() != 40 || !commit.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::Invalid("expected a full commit id".into()));
    }
    Oid::from_str(commit).map_err(git_error)
}

/// Seconds since the epoch for a stored timestamp; "now" if it cannot be read.
fn timestamp(at: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(at)
        .map(|at| at.timestamp())
        .unwrap_or_else(|_| Utc::now().timestamp())
}

fn signature(author: &str, at: &str) -> Result<Signature<'static>> {
    let name = if author.is_empty() { "unknown" } else { author };
    Signature::new(name, "autonomics@localhost", &Time::new(timestamp(at), 0)).map_err(git_error)
}

/// Build the tree for `entries` (project path → blob). Directories are made as
/// needed; no working copy is involved.
fn write_tree(repo: &Repository, entries: &BTreeMap<String, Oid>) -> Result<Oid> {
    fn build(repo: &Repository, prefix: &str, entries: &BTreeMap<String, Oid>) -> Result<Oid> {
        let mut builder = repo.treebuilder(None).map_err(git_error)?;
        let mut directories: BTreeMap<String, BTreeMap<String, Oid>> = BTreeMap::new();
        for (path, oid) in entries {
            match path[prefix.len()..].split_once('/') {
                None => {
                    builder
                        .insert(&path[prefix.len()..], *oid, REGULAR)
                        .map_err(git_error)?;
                }
                Some((name, _)) => {
                    directories
                        .entry(format!("{prefix}{name}/"))
                        .or_default()
                        .insert(path.clone(), *oid);
                }
            }
        }
        for (directory, nested) in directories {
            let name = directory[prefix.len()..].trim_end_matches('/');
            let oid = build(repo, &directory, &nested)?;
            builder.insert(name, oid, DIRECTORY).map_err(git_error)?;
        }
        builder.write().map_err(git_error)
    }
    build(repo, "", entries)
}

/// Every file in a tree: project path → blob id.
fn tree_blobs(tree: &Tree) -> BTreeMap<String, Oid> {
    let mut files = BTreeMap::new();
    let _ = tree.walk(
        git2::TreeWalkMode::PreOrder,
        |root: &str, entry: &git2::TreeEntry| {
            if entry.kind() == Some(ObjectType::Blob) {
                let root = String::from_utf8_lossy(root.as_bytes());
                let name = String::from_utf8_lossy(entry.name_bytes());
                files.insert(format!("{root}{name}"), entry.id());
            }
            // The value libgit2 reads is a skip flag: returning `true` would cut
            // every subtree off after its first entry.
            false
        },
    );
    files
}

/// Commit a tree on the branch. `parent` of `None` starts the history.
fn commit_tree(
    repo: &Repository,
    tree: Oid,
    parent: Option<Oid>,
    author: &str,
    at: &str,
    message: &str,
) -> Result<Oid> {
    let signature = signature(author, at)?;
    let found: Vec<git2::Commit<'_>> = parent
        .map(|id| repo.find_commit(id).map_err(git_error))
        .transpose()?
        .into_iter()
        .collect();
    let parents: Vec<&git2::Commit<'_>> = found.iter().collect();
    let tree = repo.find_tree(tree).map_err(git_error)?;
    let id = repo
        .commit(
            Some(BRANCH),
            &signature,
            &signature,
            message,
            &tree,
            &parents,
        )
        .map_err(git_error)?;
    // A fresh bare repository points HEAD at `master`; follow the branch used.
    if repo.head().is_err() {
        repo.set_head(BRANCH).map_err(git_error)?;
    }
    Ok(id)
}

/// How many project files a commit added, deleted or modified. The metadata
/// file is bookkeeping and not counted.
fn changed_files(repo: &Repository, commit: &git2::Commit<'_>) -> Result<usize> {
    let tree = commit.tree().map_err(git_error)?;
    let diff = match commit.parents().next() {
        Some(parent) => repo
            .diff_tree_to_tree(Some(&parent.tree().map_err(git_error)?), Some(&tree), None)
            .map_err(git_error)?,
        None => {
            let files = tree_blobs(&tree);
            return Ok(files.len() - usize::from(files.contains_key(METADATA)));
        }
    };
    Ok(diff
        .deltas()
        .filter(|delta| {
            delta
                .new_file()
                .path()
                .or_else(|| delta.old_file().path())
                .is_none_or(|path| path.to_string_lossy() != METADATA)
        })
        .count())
}

/// Describe a commit: author, message, time and how many files it changed.
fn commit_record(repo: &Repository, commit: &git2::Commit<'_>) -> Result<GitCommit> {
    let created = chrono::DateTime::<Utc>::from_timestamp(commit.time().seconds(), 0)
        .map(|at| at.to_rfc3339())
        .unwrap_or_else(now);
    Ok(GitCommit {
        id: commit.id().to_string(),
        parent: commit
            .parents()
            .next()
            .map(|parent| parent.id().to_string())
            .unwrap_or_default(),
        author: commit.author().name().unwrap_or("unknown").to_owned(),
        message: commit
            .message()
            .unwrap_or_default()
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned(),
        created_at: created,
        changed: changed_files(repo, commit)?,
    })
}

/// The changes a commit introduced, relative to its parent.
fn changes(repo: &Repository, commit: &git2::Commit<'_>) -> Result<Vec<GitChange>> {
    let parent = commit.parents().next();
    let parent_tree = match &parent {
        Some(parent) => Some(parent.tree().map_err(git_error)?),
        None => None,
    };
    let tree = commit.tree().map_err(git_error)?;
    let diff = repo
        .diff_tree_to_tree(parent_tree.as_ref(), Some(&tree), None)
        .map_err(git_error)?;
    // `print` writes one patch per delta, each starting with its file header.
    let mut patches: Vec<String> = vec![];
    let mut patch = String::new();
    diff.print(DiffFormat::Patch, |_, _, line| {
        let text = String::from_utf8_lossy(line.content());
        if line.origin() == 'F' && text.starts_with("diff --git ") && !patch.is_empty() {
            patches.push(std::mem::take(&mut patch));
        }
        // Content lines arrive without their `+`, `-` or blank marker.
        if matches!(line.origin(), '+' | '-' | ' ') {
            patch.push(line.origin() as char);
        }
        patch.push_str(&text);
        true
    })
    .map_err(git_error)?;
    if !patch.is_empty() {
        patches.push(patch);
    }
    // The file as it was in a tree, when it is there and is text.
    let text_of = |tree: &Tree, file: git2::DiffFile<'_>| -> String {
        file.path()
            .and_then(|path| tree.get_path(path).ok())
            .and_then(|entry| repo.find_blob(entry.id()).ok())
            .and_then(|blob| String::from_utf8(blob.content().to_vec()).ok())
            .unwrap_or_default()
    };
    let mut result = vec![];
    for (delta, text) in diff.deltas().zip(patches) {
        let path = delta
            .new_file()
            .path()
            .or_else(|| delta.old_file().path())
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default();
        if path == METADATA {
            continue;
        }
        result.push(GitChange {
            status: match delta.status() {
                Delta::Added => "added",
                Delta::Deleted => "deleted",
                _ => "modified",
            }
            .to_owned(),
            path,
            binary: text.contains("Binary files"),
            patch: text.trim_end().to_owned(),
            before: parent_tree
                .as_ref()
                .map(|tree| text_of(tree, delta.old_file()))
                .unwrap_or_default(),
            after: text_of(&tree, delta.new_file()),
        });
    }
    Ok(result)
}

/// The tree for the project's current state: sources, assets, metadata.
/// `assets` holds the bytes of assets that were not hashed before; their git
/// objects are remembered so unchanged assets are never re-hashed.
fn tree_for(
    repo: &Repository,
    state: &Stored,
    fresh: &[(String, Vec<u8>)],
    cache: &std::sync::Mutex<std::collections::HashMap<(String, String), Oid>>,
) -> Result<Oid> {
    let mut entries: BTreeMap<String, Oid> = BTreeMap::new();
    let mut metadata = Metadata {
        title: state.detail.project.title.clone(),
        main_file: state.detail.project.main_file.clone(),
        article_ids: state.detail.project.article_ids.clone(),
        ..Default::default()
    };
    for file in &state.detail.files {
        entries.insert(
            file.path.clone(),
            repo.blob(file.content.as_bytes()).map_err(git_error)?,
        );
        metadata
            .file_revisions
            .insert(file.path.clone(), file.revision);
    }
    for asset in &state.detail.assets {
        let blob = state.asset_data.get(&asset.path).ok_or(Error::NotFound)?;
        // Asset blobs are immutable, so an unchanged asset's object is reused.
        let key = (state.detail.project.id.clone(), blob.clone());
        let known = cache.lock().unwrap().get(&key).copied();
        let oid = match known {
            Some(oid) => oid,
            None => {
                let bytes = fresh
                    .iter()
                    .find(|(loaded, _)| loaded == blob)
                    .map(|(_, bytes)| bytes.as_slice())
                    .ok_or(Error::NotFound)?;
                let oid = repo.blob(bytes).map_err(git_error)?;
                cache.lock().unwrap().insert(key, oid);
                oid
            }
        };
        entries.insert(asset.path.clone(), oid);
        metadata.assets.insert(
            asset.path.clone(),
            AssetVersion {
                blob: blob.clone(),
                revision: asset.revision,
            },
        );
    }
    entries.insert(
        METADATA.to_owned(),
        repo.blob(serde_json::to_vec_pretty(&metadata)?.as_slice())
            .map_err(git_error)?,
    );
    write_tree(repo, &entries)
}

impl ManuscriptStore {
    /// Where the repository lives on disk; `None` when the VFS is not a local
    /// directory, in which case the project keeps its per-file history only.
    pub(super) fn git_path(&self, project_dir: &str) -> Option<PathBuf> {
        self.storage
            .local_host_path(&format!("{project_dir}/{GIT_DIR}"))
    }

    fn open_repo(&self, project_dir: &str) -> Result<Repository> {
        let path = self.git_path(project_dir).ok_or_else(|| {
            Error::Invalid("git history needs a manuscript store on a local directory".into())
        })?;
        if path.join("HEAD").exists() {
            Repository::open_bare(&path).map_err(git_error)
        } else {
            Repository::init_bare(&path).map_err(git_error)
        }
    }

    /// The commit the branch points to, if the history has started.
    fn head_commit(repo: &Repository) -> Result<Option<Oid>> {
        match repo.head() {
            Ok(head) => Ok(Some(
                head.resolve()
                    .map_err(git_error)?
                    .target()
                    .ok_or_else(|| Error::Invalid("git history: unborn branch".into()))?,
            )),
            Err(error) if error.code() == git2::ErrorCode::UnbornBranch => Ok(None),
            Err(error) => Err(git_error(error)),
        }
    }

    /// Commit a published snapshot. It runs after the snapshot became the head,
    /// so a failure is reported but never undoes the save.
    pub(super) async fn record_commit(&self, state: &Stored, project_dir: &str) {
        if let Err(error) = self.record_commit_inner(state, project_dir).await {
            tracing::warn!(
                %error,
                project = %state.detail.project.id,
                "manuscript git commit failed"
            );
        }
    }

    async fn record_commit_inner(&self, state: &Stored, project_dir: &str) -> Result<()> {
        if self.git_path(project_dir).is_none() {
            return Ok(());
        }
        // Git objects are neither `Send` nor `Sync`: every await happens before
        // a repository is opened, and nothing async runs after.
        let assets = self.asset_blobs(state).await?;
        let repo = self.open_repo(project_dir)?;
        let tree = tree_for(&repo, state, &assets, &self.git_blobs)?;
        let head = match Self::head_commit(&repo)? {
            Some(head) => head,
            None => return self.import_history(&repo, state, tree),
        };
        let parent = repo.find_commit(head).map_err(git_error)?;
        // A save that changed nothing (or only settings the tree does not
        // hold) does not deserve a commit.
        if parent.tree().map_err(git_error)?.id() == tree {
            return Ok(());
        }
        // A change that appends a history entry is described by it; settings
        // and asset changes, which do not, say what they did themselves.
        let (author, text) = match &state.note {
            Some((author, message)) => (author.clone(), message.clone()),
            None => match state.history.last() {
                Some(entry) => (
                    entry.actor.clone(),
                    format!("{}\n\nFile: {}", entry.message, entry.path),
                ),
                None => ("human".into(), "Update project settings".into()),
            },
        };
        commit_tree(
            &repo,
            tree,
            Some(head),
            &author,
            &state.detail.project.updated_at,
            &text,
        )?;
        Ok(())
    }

    /// The bytes of assets whose git object is not known yet.
    async fn asset_blobs(&self, state: &Stored) -> Result<Vec<(String, Vec<u8>)>> {
        let project = &state.detail.project.id;
        // The guard is scoped so it is never alive across the reads below.
        let wanted: Vec<String> = {
            let known = self.git_blobs.lock().unwrap();
            let mut wanted: Vec<String> = vec![];
            for asset in &state.detail.assets {
                let blob = state.asset_data.get(&asset.path).ok_or(Error::NotFound)?;
                if !wanted.contains(blob) && !known.contains_key(&(project.clone(), blob.clone())) {
                    wanted.push(blob.clone());
                }
            }
            wanted
        };
        let mut bytes = vec![];
        for blob in wanted {
            bytes.push((blob.clone(), self.read_blob(&blob).await?));
        }
        Ok(bytes)
    }

    /// Start the history of a project that has none yet: one commit per past
    /// change, replayed from the per-file history the store has always kept.
    /// `current` is the tree of the project as it is now.
    fn import_history(&self, repo: &Repository, state: &Stored, current: Oid) -> Result<()> {
        let tracked: std::collections::BTreeSet<&str> = state
            .history
            .iter()
            .map(|entry| entry.path.as_str())
            .collect();
        // Files without a recorded past are present from the first commit on.
        let mut sources: BTreeMap<String, Option<String>> = state
            .detail
            .files
            .iter()
            .filter(|file| !tracked.contains(file.path.as_str()))
            .map(|file| (file.path.clone(), Some(file.content.clone())))
            .collect();
        let mut entries: Vec<&Revision> = state.history.iter().collect();
        entries.sort_by(|a, b| {
            timestamp(&a.created_at)
                .cmp(&timestamp(&b.created_at))
                .then(a.revision.cmp(&b.revision))
        });
        // Changes made within the same second by the same hand (a project's
        // template files, a multi-file restore) were one edit: one commit.
        let mut groups: Vec<Vec<&Revision>> = vec![];
        for entry in entries {
            let second = timestamp(&entry.created_at);
            let same = groups.last().is_some_and(|group| {
                (timestamp(&group[0].created_at) - second).abs() <= 1
                    && group[0].actor == entry.actor
            });
            if same {
                groups.last_mut().unwrap().push(entry);
            } else {
                groups.push(vec![entry]);
            }
        }
        // Settings are not part of the per-file history; the current ones stand in.
        let settings = Metadata {
            title: state.detail.project.title.clone(),
            main_file: state.detail.project.main_file.clone(),
            article_ids: state.detail.project.article_ids.clone(),
            ..Default::default()
        };
        let settings_oid = repo
            .blob(serde_json::to_vec_pretty(&settings)?.as_slice())
            .map_err(git_error)?;
        let mut parent: Option<Oid> = None;
        // The last replayed commit, kept so it can be replaced should it turn
        // out to describe the present state exactly.
        let mut last: Option<(Option<Oid>, &Revision, String)> = None;
        for group in &groups {
            for entry in group {
                sources.insert(
                    entry.path.clone(),
                    (!entry.deleted).then(|| entry.content.clone()),
                );
            }
            let mut files: BTreeMap<String, Oid> = sources
                .iter()
                .filter_map(|(path, content)| {
                    content
                        .as_ref()
                        .and_then(|content| repo.blob(content.as_bytes()).ok())
                        .map(|oid| (path.clone(), oid))
                })
                .collect();
            files.insert(METADATA.to_owned(), settings_oid);
            let names: Vec<&str> = group.iter().map(|entry| entry.path.as_str()).collect();
            let message = format!("{}\n\nFiles: {}", group[0].message, names.join(", "));
            last = Some((parent, group[0], message.clone()));
            parent = Some(commit_tree(
                repo,
                write_tree(repo, &files)?,
                parent,
                &group[0].actor,
                &group[0].created_at,
                &message,
            )?);
        }
        let replayed = match parent {
            Some(id) => Some(
                repo.find_commit(id)
                    .map_err(git_error)?
                    .tree()
                    .map_err(git_error)?
                    .id(),
            ),
            None => None,
        };
        // Compare the files only; the metadata differs by construction.
        let without_metadata = |tree: Oid| -> Result<BTreeMap<String, Oid>> {
            let mut blobs = tree_blobs(&repo.find_tree(tree).map_err(git_error)?);
            blobs.remove(METADATA);
            Ok(blobs)
        };
        let same_files = match replayed {
            Some(tree) => without_metadata(tree)? == without_metadata(current)?,
            None => false,
        };
        match (same_files, last) {
            // The last replayed change is the present state: commit it once,
            // with the full metadata, instead of adding a second commit for it.
            (true, Some((grandparent, entry, message))) => {
                commit_tree(
                    repo,
                    current,
                    grandparent,
                    &entry.actor,
                    &entry.created_at,
                    &message,
                )?;
            }
            (true, None) => {
                commit_tree(
                    repo,
                    current,
                    None,
                    "system",
                    &state.detail.project.created_at,
                    "Create project",
                )?;
            }
            // Assets and file revisions were never in the per-file history.
            (false, _) => {
                commit_tree(
                    repo,
                    current,
                    parent,
                    "system",
                    &state.detail.project.updated_at,
                    "Import current project",
                )?;
            }
        }
        Ok(())
    }

    /// The project's commits, newest first. The history is linear, so it is
    /// read from the branch tip back to the first commit; that keeps imports of
    /// older changes, whose timestamps lie in the past, in the right order.
    pub async fn git_log(&self, id: &str, limit: usize) -> Result<Vec<GitCommit>> {
        let repo = self.open_repo(&self.project_dir(id)?)?;
        let mut commits = vec![];
        let mut next = Self::head_commit(&repo)?;
        while let Some(oid) = next {
            let commit = repo.find_commit(oid).map_err(git_error)?;
            next = commit.parents().next().map(|parent| parent.id());
            commits.push(commit_record(&repo, &commit)?);
            if commits.len() >= limit.min(500) {
                break;
            }
        }
        Ok(commits)
    }

    /// One commit and the changes it introduced.
    pub async fn git_show(&self, id: &str, commit: &str) -> Result<GitCommitDetail> {
        let repo = self.open_repo(&self.project_dir(id)?)?;
        let commit = repo
            .find_commit(parse_commit_id(commit)?)
            .map_err(git_error)?;
        let changes = changes(&repo, &commit)?;
        let mut record = commit_record(&repo, &commit)?;
        record.changed = changes.len();
        Ok(GitCommitDetail {
            commit: record,
            changes,
        })
    }

    /// Put the whole project back into the state of `commit`, as a new revision
    /// of every file that differs. `expected_snapshot` is the snapshot the
    /// caller loaded the project from, so a save made in between is not lost.
    pub async fn git_restore(
        &self,
        id: &str,
        commit: &str,
        expected_snapshot: &str,
    ) -> Result<ProjectDetail> {
        let _guard = self.lock.lock().await;
        let (_, head) = self.head(id).await?;
        if head.snapshot != expected_snapshot {
            return Err(Error::Conflict);
        }
        let (generation, mut state) = self.load(id).await?;
        // Git objects are not `Send`: the commit is read into owned data and
        // the repository dropped before anything async happens again.
        let (message, sources, assets, metadata) = {
            let repo = self.open_repo(&self.project_dir(id)?)?;
            let commit = repo
                .find_commit(parse_commit_id(commit)?)
                .map_err(git_error)?;
            let short = commit.id().to_string()[..12].to_owned();
            let blobs = tree_blobs(&commit.tree().map_err(git_error)?);
            let metadata: Metadata = match blobs.get(METADATA) {
                Some(oid) => {
                    serde_json::from_slice(repo.find_blob(*oid).map_err(git_error)?.content())
                        .map_err(Error::from)?
                }
                None => Default::default(),
            };
            let mut sources: Vec<(String, Vec<u8>)> = vec![];
            let mut assets: Vec<(String, String, u64, Vec<u8>)> = vec![];
            for (path, oid) in &blobs {
                let bytes = repo.find_blob(*oid).map_err(git_error)?.content().to_vec();
                match metadata.assets.get(path) {
                    Some(version) => {
                        assets.push((path.clone(), version.blob.clone(), version.revision, bytes))
                    }
                    None if path == METADATA => {}
                    None => {
                        validate_path(path)?;
                        sources.push((path.clone(), bytes));
                    }
                }
            }
            (
                format!("Restore project to {short}"),
                sources,
                assets,
                metadata,
            )
        };
        let at = now();
        let before: BTreeMap<&str, &File> = state
            .detail
            .files
            .iter()
            .map(|file| (file.path.as_str(), file))
            .collect();
        let mut files: Vec<File> = vec![];
        for (path, bytes) in &sources {
            let content = String::from_utf8(bytes.clone())
                .map_err(|_| Error::Invalid("committed source is not UTF-8".into()))?;
            match before.get(path.as_str()).copied() {
                // Unchanged files keep their revision: the editor's draft is still valid.
                Some(file) if file.content == content => files.push(file.clone()),
                previous => {
                    let revision = previous.map_or(1, |file| file.revision + 1);
                    state.history.push(Revision {
                        id: uid(),
                        path: path.clone(),
                        content: content.clone(),
                        revision,
                        actor: "human".into(),
                        message: message.clone(),
                        created_at: at.clone(),
                        deleted: false,
                    });
                    files.push(File {
                        path: path.clone(),
                        content,
                        revision,
                        updated_at: at.clone(),
                    });
                }
            }
        }
        for file in state
            .detail
            .files
            .iter()
            .filter(|file| !sources.iter().any(|(path, _)| path == &file.path))
        {
            state.history.push(Revision {
                id: uid(),
                path: file.path.clone(),
                content: file.content.clone(),
                revision: file.revision + 1,
                actor: "human".into(),
                message: message.clone(),
                created_at: at.clone(),
                deleted: true,
            });
        }
        // Asset blobs are immutable, so a restored asset reuses its committed id.
        let mut restored: Vec<Asset> = vec![];
        for (path, blob, revision, bytes) in assets {
            self.write_blob(&blob, bytes.clone()).await?;
            state.asset_data.insert(path.clone(), blob);
            state.asset_versions.insert(path.clone(), revision);
            restored.push(Asset {
                path,
                revision,
                byte_size: bytes.len(),
                updated_at: at.clone(),
            });
        }
        state.detail.assets = restored;
        state.detail.files = files;
        // Replayed history predates the metadata file: keep the current settings.
        if !metadata.main_file.is_empty() {
            state.detail.project.title = metadata.title;
            state.detail.project.main_file = metadata.main_file;
            state.detail.project.article_ids = metadata.article_ids;
        }
        state
            .asset_versions
            .retain(|path, _| metadata.assets.contains_key(path));
        self.persist(generation, &mut state).await?;
        Ok(state.detail)
    }
}

/// The store is shared across threads by the HTTP handlers, so every future it
/// hands out must stay `Send` although git objects are not.
#[cfg(test)]
mod send_check {
    use super::*;

    fn assert_send<T: Send>(_: impl FnOnce() -> T) {}

    #[test]
    fn store_futures_are_send() {
        assert_send(|| {
            let store = ManuscriptStore::from_storage(
                Arc::new(OpendalFileStorage::new_temp()),
                "/manuscripts",
            )
            .unwrap();
            async move {
                let _ = store.git_restore("p", "c", "s").await;
                let _ = store.git_log("p", 1).await;
                let _ = store.git_show("p", "c").await;
                let _ = store.save_file("p", "a", "b", 1, "x", "y").await;
                let _ = store.save_asset("p", "a.png", vec![0], 0).await;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The newest commit's id.
    async fn head_commit_id(store: &ManuscriptStore, id: &str) -> String {
        store.git_log(id, 1).await.unwrap()[0].id.clone()
    }
    async fn save(
        store: &ManuscriptStore,
        id: &str,
        path: &str,
        content: &str,
        revision: u64,
        actor: &str,
        message: &str,
    ) {
        store
            .save_file(id, path, content, revision, actor, message)
            .await
            .unwrap();
    }
    fn content(detail: &ProjectDetail, path: &str) -> String {
        detail
            .files
            .iter()
            .find(|f| f.path == path)
            .unwrap()
            .content
            .clone()
    }

    #[tokio::test]
    async fn every_save_is_a_commit_with_its_author_and_message() {
        let store = ManuscriptStore::open_in_memory().await.unwrap();
        let project = store.create_project_as("Paper", "alice").await.unwrap();
        let id = &project.id;
        assert!(store.has_git_history(id).await.unwrap());
        // The project's own creation is the first commit.
        let first = store.git_log(id, 10).await.unwrap();
        assert_eq!(first.len(), 1, "{first:?}");
        assert_eq!(first[0].message, "Create project");
        save(
            &store,
            id,
            "main.tex",
            "\\documentclass{article}\nDraft one.\n",
            1,
            "/root/writer",
            "Draft the opening",
        )
        .await;
        save(
            &store,
            id,
            "sections/methods.tex",
            "Methods v1.\n",
            0,
            "/root/writer",
            "Add methods",
        )
        .await;
        save(
            &store,
            id,
            "main.tex",
            "\\documentclass{article}\nDraft two.\n",
            2,
            "human",
            "Rework the opening",
        )
        .await;
        let log = store.git_log(id, 10).await.unwrap();
        let messages: Vec<&str> = log.iter().map(|c| c.message.as_str()).collect();
        assert_eq!(
            messages,
            [
                "Rework the opening",
                "Add methods",
                "Draft the opening",
                "Create project"
            ]
        );
        assert_eq!(log[0].author, "human");
        assert_eq!(log[1].author, "/root/writer");
        assert_eq!(log[0].changed, 1);
        assert_eq!(log[0].parent, log[1].id);
        assert!(log[1].created_at >= log[3].created_at);
    }

    #[tokio::test]
    async fn a_commit_shows_what_changed() {
        let store = ManuscriptStore::open_in_memory().await.unwrap();
        let project = store.create_project("Paper").await.unwrap();
        let id = &project.id;
        let original = content(&store.detail(id).await.unwrap(), "main.tex");
        save(
            &store,
            id,
            "main.tex",
            &format!("{original}A closing sentence.\n"),
            1,
            "human",
            "Add a sentence",
        )
        .await;
        save(
            &store,
            id,
            "main.tex",
            "\\documentclass{article}\nOnly this.\n",
            2,
            "human",
            "Shorten",
        )
        .await;
        let detail = store
            .git_show(id, &head_commit_id(&store, id).await)
            .await
            .unwrap();
        assert_eq!(detail.commit.changed, 1);
        assert_eq!(detail.changes.len(), 1);
        let change = &detail.changes[0];
        assert_eq!(
            (change.status.as_str(), change.path.as_str()),
            ("modified", "main.tex")
        );
        assert!(!change.binary);
        assert!(
            change.before.contains("closing sentence"),
            "{}",
            change.before
        );
        assert!(change.after.contains("Only this."), "{}", change.after);
        assert!(change.patch.contains("--- a/main.tex"), "{}", change.patch);
        assert!(change.patch.contains("+Only this."), "{}", change.patch);
        assert!(
            change.patch.contains("-A closing sentence."),
            "{}",
            change.patch
        );
        assert!(store.git_show(id, "abc").await.is_err());
        assert!(store.git_show(id, "main").await.is_err());
    }

    #[tokio::test]
    async fn restoring_a_commit_rewrites_the_whole_project_as_new_revisions() {
        let store = ManuscriptStore::open_in_memory().await.unwrap();
        let project = store.create_project("Paper").await.unwrap();
        let id = &project.id;
        let start = head_commit_id(&store, id).await;
        let template = content(&store.detail(id).await.unwrap(), "main.tex");
        save(
            &store,
            id,
            "main.tex",
            "\\documentclass{article}\nLater text.\n",
            1,
            "human",
            "Edit",
        )
        .await;
        save(
            &store,
            id,
            "sections/notes.tex",
            "Extra file.\n",
            0,
            "human",
            "Add file",
        )
        .await;
        store
            .save_asset(id, "figures/a.png", vec![1, 2, 3], 0)
            .await
            .unwrap();
        // A snapshot other than the current one is refused, like a stale save.
        assert!(matches!(
            store
                .git_restore(id, &start, "not-the-current-snapshot")
                .await,
            Err(Error::Conflict)
        ));
        let snapshot = store.head_snapshot(id).await.unwrap();
        let restored = store.git_restore(id, &start, &snapshot).await.unwrap();
        assert_eq!(content(&restored, "main.tex"), template);
        assert!(restored.files.iter().any(|f| f.path == "references.bib"));
        // The file that did not exist at that commit is removed, the untouched one keeps its revision.
        assert!(
            !restored
                .files
                .iter()
                .any(|f| f.path == "sections/notes.tex")
        );
        assert_eq!(
            restored
                .files
                .iter()
                .find(|f| f.path == "references.bib")
                .unwrap()
                .revision,
            1
        );
        assert!(restored.assets.is_empty());
        assert_eq!(
            restored
                .files
                .iter()
                .find(|f| f.path == "main.tex")
                .unwrap()
                .revision,
            3
        );
        // The restore is itself a commit, so it can be undone the same way.
        let later = store.git_log(id, 10).await.unwrap();
        assert_eq!(
            later[0].message,
            format!("Restore project to {}", &start[..12])
        );
        let current = store.head_snapshot(id).await.unwrap();
        let undone = store.git_restore(id, &later[1].id, &current).await.unwrap();
        assert_eq!(
            content(&undone, "main.tex"),
            "\\documentclass{article}\nLater text.\n"
        );
        assert_eq!(content(&undone, "sections/notes.tex"), "Extra file.\n");
        assert_eq!(undone.assets.len(), 1);
        assert_eq!(
            store.asset_bytes(id, "figures/a.png").await.unwrap(),
            vec![1, 2, 3]
        );
    }

    #[tokio::test]
    async fn a_project_without_a_repository_imports_its_per_file_history() {
        let store = ManuscriptStore::open_in_memory().await.unwrap();
        let project = store.create_project("Paper").await.unwrap();
        let id = &project.id;
        save(
            &store,
            id,
            "main.tex",
            "\\documentclass{article}\nFirst edit.\n",
            1,
            "bob",
            "First edit",
        )
        .await;
        // Lose the repository, as for projects saved before it existed.
        let dir = store.git_path(&store.project_dir(id).unwrap()).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(!store.has_git_history(id).await.unwrap());
        assert!(store.git_log(id, 10).await.unwrap().is_empty());
        save(
            &store,
            id,
            "main.tex",
            "\\documentclass{article}\nSecond edit.\n",
            2,
            "carol",
            "Second edit",
        )
        .await;
        let log = store.git_log(id, 10).await.unwrap();
        let messages: Vec<&str> = log.iter().map(|c| c.message.as_str()).collect();
        assert_eq!(
            messages,
            ["Second edit", "First edit", "Create project"],
            "{log:?}"
        );
        assert_eq!(log[1].author, "bob");
        // The imported commits carry the files as they were at the time.
        let first = store.git_show(id, &log[1].id).await.unwrap();
        assert!(
            first.changes[0].patch.contains("+First edit."),
            "{}",
            first.changes[0].patch
        );
    }
}
