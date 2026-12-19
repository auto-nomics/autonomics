use super::*;

use crate::types::{CreateSessionRequest, HarnessInput};

/// An isolated state directory with its store and service.
struct Fixture {
    /// Kept alive: the managed workspaces live under it.
    state: tempfile::TempDir,
    host: tempfile::TempDir,
    storage: Arc<AcpStorage>,
    service: WorkspaceService,
}

impl Fixture {
    async fn new() -> Self {
        let state = tempfile::tempdir().unwrap();
        let host = tempfile::tempdir().unwrap();
        let storage = Arc::new(AcpStorage::open_in_memory().await.unwrap());
        let (events, _) = tokio::sync::broadcast::channel(64);
        let service = WorkspaceService::new(
            Arc::clone(&storage),
            state.path().join("state"),
            state.path().join("data").join("workspaces"),
            events,
        );
        Self {
            state,
            host,
            storage,
            service,
        }
    }

    /// A directory outside the state directory, with one file in it.
    fn host_dir(&self, name: &str) -> PathBuf {
        let dir = self.host.path().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("data.tsv"), "sample\tvalue\n").unwrap();
        dir
    }

    fn managed_input(&self, name: &str) -> CreateWorkspaceInput {
        CreateWorkspaceInput {
            name: name.to_owned(),
            ..Default::default()
        }
    }

    fn mount(path: &Path, access: MountAccess) -> WorkspaceMount {
        WorkspaceMount {
            path: path.display().to_string(),
            alias: None,
            access,
            source: MountSource::ExternalDir,
            link_skills: false,
            description: None,
            data_pool: None,
        }
    }
}

async fn stored_session(
    storage: &AcpStorage,
    id: &str,
    cwd: &str,
    extra: &[String],
    skills: &[String],
    standing: Option<&str>,
) {
    let now = 1;
    storage
        .insert_session(&StoredSessionRow {
            selection_only: false,
            selection_read_tools: false,
            citation_verification: false,
            id: id.to_owned(),
            harness_id: "h".into(),
            harness_name: "Harness".into(),
            title: id.to_owned(),
            cwd: cwd.to_owned(),
            additional_dirs: extra.to_vec(),
            external_session_id: None,
            permission_mode: PermissionMode::Ask,
            attach_mcp: false,
            mcp_access: McpAccessMode::default(),
            status: crate::types::SessionStatus::Stopped,
            agent_info: None,
            capabilities: None,
            config_options: vec![],
            modes: None,
            models: None,
            last_error: None,
            created_by_agent: None,
            wiki_entry_id: None,
            mcp_delivered: None,
            mcp_resume_cursor: None,
            linked_skill_roots: skills.to_vec(),
            standing_instructions: standing.map(ToOwned::to_owned),
            workspace_id: None,
            read_only_dirs: vec![],
            forked_from_session_id: None,
            forked_from_event_seq: None,
            fork_kind: None,
            fork_context_pending: false,
            handoff: None,
            created_at: now,
            updated_at: now,
        })
        .await
        .unwrap();
}

#[test]
fn slugs_and_aliases_have_one_safe_shape() {
    assert_eq!(slugify("  RNA-seq: QC & report!  "), "RNA-seq-QC-report");
    assert_eq!(slugify("../../etc"), "etc");
    assert_eq!(slugify("-..-"), "workspace");
    assert_eq!(slugify("report."), "report");
    assert_eq!(slugify("feature/deep/branch"), "feature-deep-branch");
    assert_eq!(slugify(&"x".repeat(80)).len(), 48);
    assert!(alias_problem("raw data").is_none());
    assert!(alias_problem("").is_some());
    assert!(alias_problem("..").is_some());
    assert!(alias_problem("a/b").is_some());
    assert!(alias_problem("a\\b").is_some());
}

#[tokio::test]
async fn managed_workspaces_get_the_standard_layout_and_a_free_name() {
    let fx = Fixture::new().await;
    let first = fx
        .service
        .create(&fx.managed_input("QC report"))
        .await
        .unwrap();
    let root = Path::new(&first.root_path);
    assert_eq!(first.kind, WorkspaceKind::Managed);
    assert_eq!(root, fx.service.workspaces_dir().join("QC-report"));
    assert!(root.starts_with(fx.state.path()));
    for dir in [INPUTS_DIR, WORK_DIR, OUTPUTS_DIR] {
        assert!(root.join(dir).is_dir(), "{dir}");
    }
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join(MANIFEST_FILE)).unwrap()).unwrap();
    assert_eq!(manifest["workspace"]["id"], first.id.as_str());
    assert_eq!(manifest["workspace"]["name"], "QC report");
    assert_eq!(manifest["inputs"], serde_json::json!([]));

    let second = fx
        .service
        .create(&fx.managed_input("QC report"))
        .await
        .unwrap();
    assert_eq!(
        Path::new(&second.root_path),
        fx.service.workspaces_dir().join("QC-report-2")
    );
    assert_eq!(fx.service.list(false).await.unwrap().len(), 2);

    let empty = fx.service.create(&fx.managed_input("   ")).await;
    assert!(matches!(empty, Err(AcpError::InvalidConfig(_))));
}

#[tokio::test]
async fn read_only_mounts_become_links_in_inputs() {
    let fx = Fixture::new().await;
    let raw = fx.host_dir("raw data");
    let shared = fx.host_dir("shared");
    let mut input = fx.managed_input("Project");
    input.mounts = vec![
        Fixture::mount(&raw, MountAccess::ReadOnly),
        WorkspaceMount {
            link_skills: true,
            description: Some("Reference panels".to_owned()),
            ..Fixture::mount(&shared, MountAccess::ReadWrite)
        },
    ];
    let ws = fx.service.create(&input).await.unwrap();
    assert_eq!(ws.mounts[0].alias.as_deref(), Some("raw-data"));
    assert_eq!(ws.mounts[1].alias, None, "a writable mount is not linked");

    let root = Path::new(&ws.root_path);
    let link = root.join(INPUTS_DIR).join("raw-data");
    assert_eq!(
        std::fs::read_link(&link).unwrap().canonicalize().unwrap(),
        raw.canonicalize().unwrap()
    );
    assert!(link.join("data.tsv").is_file());
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join(MANIFEST_FILE)).unwrap()).unwrap();
    assert_eq!(manifest["inputs"][0]["alias"], "raw-data");
    assert_eq!(
        manifest["inputs"][0]["description"],
        serde_json::Value::Null
    );
    assert_eq!(manifest["inputs"].as_array().unwrap().len(), 1);

    // Dropping the mount removes its link; a directory in its place is kept.
    std::fs::remove_file(&link).unwrap();
    std::fs::create_dir_all(&link).unwrap();
    fx.service
        .update(
            &ws.id,
            &UpdateWorkspaceInput {
                mounts: Some(vec![]),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(link.is_dir(), "a real directory is never removed");
    let updated = fx.service.get(&ws.id).await.unwrap();
    assert!(updated.mounts.is_empty());
    assert_eq!(updated.created_at, ws.created_at);
    assert_ne!(updated.updated_at, ws.updated_at);
}

#[tokio::test]
async fn mounts_that_cannot_be_honoured_are_refused() {
    let fx = Fixture::new().await;
    let dir = fx.host_dir("data");
    let mut input = fx.managed_input("Project");
    input.mounts = vec![Fixture::mount(&dir.join("missing"), MountAccess::ReadOnly)];
    assert!(matches!(
        fx.service.create(&input).await.unwrap_err(),
        AcpError::InvalidConfig(_)
    ));

    input.mounts = vec![WorkspaceMount {
        alias: Some("../escape".to_owned()),
        ..Fixture::mount(&dir, MountAccess::ReadOnly)
    }];
    assert!(matches!(
        fx.service.create(&input).await.unwrap_err(),
        AcpError::InvalidConfig(_)
    ));

    input.mounts = vec![WorkspaceMount {
        path: String::new(),
        source: MountSource::DataPool {
            dataset_id: "gtex".to_owned(),
            version: None,
        },
        ..Fixture::mount(&dir, MountAccess::ReadOnly)
    }];
    let err = fx.service.create(&input).await.unwrap_err();
    assert!(err.to_string().contains("data pool"), "{err}");
    assert!(fx.service.list(true).await.unwrap().is_empty());

    // A link to another workspace mounts that workspace's directory.
    let target = fx
        .service
        .create(&CreateWorkspaceInput {
            root_path: Some(fx.host_dir("project-b").display().to_string()),
            kind: WorkspaceKind::Local,
            ..fx.managed_input("Project B")
        })
        .await
        .unwrap();
    input.mounts = vec![WorkspaceMount {
        alias: Some("b".to_owned()),
        source: MountSource::LinkedWorkspace {
            workspace_id: target.id.clone(),
        },
        ..Fixture::mount(&dir, MountAccess::ReadOnly)
    }];
    let ws = fx.service.create(&input).await.unwrap();
    assert_eq!(ws.mounts[0].path, target.root_path);
    assert_eq!(
        std::fs::read_link(Path::new(&ws.root_path).join(INPUTS_DIR).join("b")).unwrap(),
        PathBuf::from(&target.root_path)
    );
}

#[tokio::test]
async fn local_workspaces_are_registered_and_never_deleted() {
    let fx = Fixture::new().await;
    let dir = fx.host_dir("repo");
    let mut input = fx.managed_input("My repo");
    input.kind = WorkspaceKind::Local;
    assert!(matches!(
        fx.service.create(&input).await.unwrap_err(),
        AcpError::InvalidConfig(_)
    ));

    input.root_path = Some("relative/path".to_owned());
    assert!(matches!(
        fx.service.create(&input).await.unwrap_err(),
        AcpError::InvalidConfig(_)
    ));

    input.root_path = Some(format!("{}/", dir.display()));
    let ws = fx.service.create(&input).await.unwrap();
    assert_eq!(
        ws.root_path,
        dir.canonicalize().unwrap().display().to_string()
    );
    assert!(!ws.protected_paths().contains(&INPUTS_DIR.to_owned()));
    assert!(ws.protected_paths().contains(&".git".to_owned()));

    input.root_path = Some(dir.display().to_string());
    assert!(matches!(
        fx.service.create(&input).await.unwrap_err(),
        AcpError::Conflict(_)
    ));

    fx.service
        .delete(
            &ws.id,
            &DeleteWorkspaceOptions {
                delete_files: true,
                ..Default::default()
            },
            &[],
        )
        .await
        .unwrap();
    assert!(fx.service.list(true).await.unwrap().is_empty());
    assert!(
        dir.join("data.tsv").is_file(),
        "the host directory survives"
    );
}

#[tokio::test]
async fn sessions_without_a_workspace_are_given_the_one_they_are_in() {
    let fx = Fixture::new().await;
    let managed = fx.service.workspaces_dir().join("legacy");
    std::fs::create_dir_all(&managed).unwrap();
    let repo_a = fx.host_dir("repo-a");
    let repo_b = fx.host_dir("repo-b");
    let deeper = repo_b.join("nested");
    std::fs::create_dir_all(&deeper).unwrap();

    stored_session(
        &fx.storage,
        "s-repo-a",
        &repo_a.display().to_string(),
        &[],
        &[],
        None,
    )
    .await;
    stored_session(
        &fx.storage,
        "s-deeper",
        &deeper.display().to_string(),
        &[],
        &[],
        None,
    )
    .await;
    stored_session(
        &fx.storage,
        "s-managed",
        &managed.display().to_string(),
        &["/extra".to_owned()],
        &["/skills".to_owned()],
        Some("Cite sources."),
    )
    .await;

    assert_eq!(fx.service.backfill_sessions().await.unwrap(), 3);
    let all = fx.service.list(true).await.unwrap();
    assert_eq!(all.len(), 3);
    let by_name = |name: &str| all.iter().find(|ws| ws.name == name).cloned().unwrap();
    let ws_a = by_name("repo-a");
    let ws_deeper = by_name("nested");
    let ws_managed = by_name("legacy");
    assert_eq!(ws_a.kind, WorkspaceKind::Local);
    assert_eq!(ws_deeper.kind, WorkspaceKind::Local);
    assert_eq!(ws_managed.kind, WorkspaceKind::Managed);

    // Two sessions in one directory share one workspace.
    stored_session(
        &fx.storage,
        "s-repo-a-2",
        &repo_a.display().to_string(),
        &[],
        &[],
        None,
    )
    .await;
    assert_eq!(fx.service.backfill_sessions().await.unwrap(), 1);
    assert_eq!(fx.service.list(true).await.unwrap().len(), 3);
    assert_eq!(
        fx.service.session_counts().await.unwrap(),
        BTreeMap::from([
            (ws_a.id.clone(), 2),
            (ws_deeper.id.clone(), 1),
            (ws_managed.id.clone(), 1)
        ])
    );

    // A managed workspace's `inputs/` is read-only for its sessions; the
    // session's own settings are kept.
    let row = fx.storage.get_session("s-managed").await.unwrap().unwrap();
    assert_eq!(row.workspace_id.as_deref(), Some(ws_managed.id.as_str()));
    assert_eq!(
        row.read_only_dirs,
        [format!("{}/inputs", ws_managed.root_path)]
    );
    assert_eq!(row.additional_dirs, ["/extra".to_owned()]);
    assert_eq!(row.linked_skill_roots, ["/skills".to_owned()]);
    assert_eq!(row.standing_instructions.as_deref(), Some("Cite sources."));
    let row = fx.storage.get_session("s-repo-a").await.unwrap().unwrap();
    assert!(row.read_only_dirs.is_empty());

    // Stopped sessions are detached, not deleted, when the workspace goes.
    fx.service
        .delete(&ws_a.id, &Default::default(), &[])
        .await
        .unwrap();
    let row = fx.storage.get_session("s-repo-a").await.unwrap().unwrap();
    assert!(row.workspace_id.is_none());
    assert_eq!(fx.service.backfill_sessions().await.unwrap(), 2);
}

#[test]
fn a_workspace_folds_its_mounts_into_a_session_once() {
    let workspace = Workspace {
        root_path: "/state/workspaces/proj".to_owned(),
        standing_instructions: Some("Put deliverables in outputs/.".to_owned()),
        mounts: vec![
            WorkspaceMount {
                path: "/data/raw".to_owned(),
                link_skills: true,
                ..WorkspaceMount::default()
            },
            WorkspaceMount {
                path: "/data/scratch".to_owned(),
                access: MountAccess::ReadWrite,
                link_skills: true,
                ..WorkspaceMount::default()
            },
        ],
        ..Default::default()
    };
    let extra = ["/data/raw".to_owned(), "/mine".to_owned()];
    let skills = ["/skills/mine".to_owned()];
    let scope = session_scope(&extra, &skills, Some("Be brief."), Some(&workspace));
    assert_eq!(
        scope.additional_dirs,
        ["/data/raw", "/mine", "/data/scratch"]
            .map(str::to_owned)
            .to_vec()
    );
    assert_eq!(
        scope.read_only_dirs,
        ["/state/workspaces/proj/inputs", "/data/raw"]
            .map(str::to_owned)
            .to_vec()
    );
    assert_eq!(
        scope.skill_roots,
        ["/skills/mine", "/data/raw", "/data/scratch"]
            .map(str::to_owned)
            .to_vec()
    );
    let merged = "Put deliverables in outputs/.\n\nBe brief.";
    assert_eq!(scope.standing_instructions.as_deref(), Some(merged));

    // The stored merge is the input the next sync reads: nothing is doubled.
    let again = session_scope(
        &scope.additional_dirs,
        &scope.skill_roots,
        scope.standing_instructions.as_deref(),
        Some(&workspace),
    );
    assert_eq!(again, scope);

    let local = Workspace {
        root_path: "/home/me/repo".to_owned(),
        kind: WorkspaceKind::Local,
        standing_instructions: Some("Workspace only.".to_owned()),
        ..Default::default()
    };
    let scope = session_scope(&[], &[], None, Some(&local));
    assert!(scope.read_only_dirs.is_empty());
    assert_eq!(
        scope.standing_instructions.as_deref(),
        Some("Workspace only.")
    );
    let scope = session_scope(&[], &[], Some("  "), None);
    assert_eq!(scope, SessionScope::default());
}

#[tokio::test]
async fn a_worktree_lives_under_the_state_directory_and_leaves_the_parent_alone() {
    let fx = Fixture::new().await;
    let repo = fx.host_dir("repo");

    // A directory that is not a repository cannot derive a worktree.
    let plain = fx
        .service
        .create(&CreateWorkspaceInput {
            kind: WorkspaceKind::Local,
            root_path: Some(repo.display().to_string()),
            ..fx.managed_input("Not a repo")
        })
        .await
        .unwrap();
    assert!(matches!(
        fx.service
            .create_worktree(
                &plain.id,
                &CreateWorktreeInput {
                    branch: "feature".to_owned(),
                    ..Default::default()
                }
            )
            .await
            .unwrap_err(),
        AcpError::InvalidConfig(_)
    ));

    git::tests::init(&repo).await;
    std::fs::write(repo.join("base.txt"), "base\n").unwrap();
    let parent = fx
        .service
        .update(
            &plain.id,
            &UpdateWorkspaceInput {
                name: Some("Repo".to_owned()),
                standing_instructions: Some(Some("Run the tests first.".to_owned())),
                ..Default::default()
            },
        )
        .await
        .unwrap();

    let tree = fx
        .service
        .create_worktree(
            &parent.id,
            &CreateWorktreeInput {
                branch: "feature/one".to_owned(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let root = fx
        .service
        .worktrees_dir()
        .join(&parent.id)
        .join("feature-one");
    assert_eq!(Path::new(&tree.root_path), root);
    assert_eq!(tree.kind, WorkspaceKind::Worktree);
    assert_eq!(
        tree.parent_workspace_id.as_deref(),
        Some(parent.id.as_str())
    );
    assert_eq!(tree.git_branch.as_deref(), Some("feature/one"));
    assert!(root.join("data.tsv").is_file());
    assert_eq!(tree.standing_instructions, parent.standing_instructions);
    let info = fx.service.git_info(&tree.id).await.unwrap().unwrap();
    assert!(info.is_worktree);
    assert_eq!(info.branch.as_deref(), Some("feature/one"));

    // An existing branch is not silently reused, and its name still gets a
    // directory when the caller asks for it.
    assert!(matches!(
        fx.service
            .create_worktree(
                &parent.id,
                &CreateWorktreeInput {
                    branch: "feature/one".to_owned(),
                    ..Default::default()
                }
            )
            .await
            .unwrap_err(),
        AcpError::Conflict(_)
    ));
    assert!(matches!(
        fx.service
            .create_worktree(
                &parent.id,
                &CreateWorktreeInput {
                    branch: "-bad".to_owned(),
                    ..Default::default()
                }
            )
            .await
            .unwrap_err(),
        AcpError::InvalidConfig(_)
    ));

    // Uncommitted work stops a removal unless it is forced away.
    std::fs::write(root.join("scratch.txt"), "wip").unwrap();
    let options = DeleteWorkspaceOptions::default();
    assert!(matches!(
        fx.service
            .delete(&tree.id, &options, &[])
            .await
            .unwrap_err(),
        AcpError::Conflict(_)
    ));
    assert!(root.join("scratch.txt").is_file());
    assert!(fx.service.get(&tree.id).await.is_ok());

    // A session of the workspace with a running process blocks deletion.
    std::fs::remove_file(root.join("scratch.txt")).unwrap();
    stored_session(&fx.storage, "s-tree", &tree.root_path, &[], &[], None).await;
    fx.storage
        .set_session_workspace("s-tree", Some(&tree.id))
        .await
        .unwrap();
    assert!(matches!(
        fx.service
            .delete(&tree.id, &options, &["s-tree".to_owned()])
            .await
            .unwrap_err(),
        AcpError::Busy(_)
    ));

    fx.service
        .delete(
            &tree.id,
            &DeleteWorkspaceOptions {
                delete_branch: true,
                ..Default::default()
            },
            &[],
        )
        .await
        .unwrap();
    assert!(!root.exists());
    assert!(!fx.service.worktrees_dir().join(&parent.id).exists());
    let left = fx.service.list(true).await.unwrap();
    assert_eq!(left.len(), 1, "only the parent workspace remains");
    assert_eq!(left[0].id, parent.id);
    assert!(repo.join("data.tsv").is_file());
    assert!(git::delete_branch(&repo, "feature/one").await.is_err());
}

#[tokio::test]
async fn clean_empties_only_work_and_deleting_needs_no_running_session() {
    let fx = Fixture::new().await;
    let ws = fx
        .service
        .create(&fx.managed_input("Project"))
        .await
        .unwrap();
    let root = Path::new(&ws.root_path);
    std::fs::write(root.join(WORK_DIR).join("cache.bin"), "x").unwrap();
    std::fs::create_dir_all(root.join(WORK_DIR).join("tmp")).unwrap();
    std::fs::write(root.join(OUTPUTS_DIR).join("plot.png"), "x").unwrap();
    let outside = fx.host_dir("outside");
    std::os::unix::fs::symlink(&outside, root.join(WORK_DIR).join("link")).unwrap();

    fx.service.clean_work(&ws.id).await.unwrap();
    assert_eq!(std::fs::read_dir(root.join(WORK_DIR)).unwrap().count(), 0);
    assert!(root.join(WORK_DIR).is_dir());
    assert!(root.join(OUTPUTS_DIR).join("plot.png").is_file());
    assert!(
        outside.join("data.tsv").is_file(),
        "a link's target survives"
    );
    fx.service.clean_work(&ws.id).await.unwrap();

    stored_session(&fx.storage, "s-1", &ws.root_path, &[], &[], None).await;
    fx.storage
        .set_session_workspace("s-1", Some(&ws.id))
        .await
        .unwrap();
    let with_files = DeleteWorkspaceOptions {
        delete_files: true,
        ..Default::default()
    };
    assert!(matches!(
        fx.service
            .delete(&ws.id, &with_files, &["s-1".to_owned()])
            .await
            .unwrap_err(),
        AcpError::Busy(_)
    ));

    // Without `delete_files` the directory outlives the workspace record.
    fx.service
        .delete(&ws.id, &Default::default(), &[])
        .await
        .unwrap();
    assert!(root.join(OUTPUTS_DIR).join("plot.png").is_file());
    assert!(
        fx.storage
            .get_session("s-1")
            .await
            .unwrap()
            .unwrap()
            .workspace_id
            .is_none()
    );

    // The kept directory still owns its name, so a new workspace gets another.
    let again = fx
        .service
        .create(&fx.managed_input("Project"))
        .await
        .unwrap();
    assert_eq!(
        Path::new(&again.root_path),
        fx.service.workspaces_dir().join("Project-2")
    );
    fx.service
        .delete(&again.id, &with_files, &[])
        .await
        .unwrap();
    assert!(!Path::new(&again.root_path).exists());
    assert!(root.join(OUTPUTS_DIR).join("plot.png").is_file());
}

#[tokio::test]
async fn a_local_directory_outside_the_managed_one_is_never_removed() {
    let fx = Fixture::new().await;
    let ws = fx
        .service
        .create(&CreateWorkspaceInput {
            kind: WorkspaceKind::Local,
            root_path: Some(fx.host_dir("repo").display().to_string()),
            ..fx.managed_input("Repo")
        })
        .await
        .unwrap();
    let mut stored = fx.storage.get_workspace(&ws.id).await.unwrap().unwrap();
    // A row that claims to be managed but points elsewhere is refused.
    stored.kind = WorkspaceKind::Managed;
    fx.storage.upsert_workspace(&stored).await.unwrap();
    let err = fx
        .service
        .delete(
            &ws.id,
            &DeleteWorkspaceOptions {
                delete_files: true,
                ..Default::default()
            },
            &[],
        )
        .await
        .unwrap_err();
    assert!(matches!(err, AcpError::InvalidConfig(_)), "{err}");
    assert!(Path::new(&ws.root_path).join("data.tsv").is_file());
}

#[tokio::test]
async fn file_operations_protect_what_the_workspace_declares() {
    let fx = Fixture::new().await;
    let ws = fx
        .service
        .create(&fx.managed_input("Project"))
        .await
        .unwrap();
    let files = fx.service.files(&ws).unwrap();
    assert!(files.check_writable("outputs/a.txt").is_ok());
    assert!(files.check_writable(INPUTS_DIR).unwrap_err().is_protected());
    assert!(
        files
            .check_writable(MANIFEST_FILE)
            .unwrap_err()
            .is_protected()
    );
    assert!(
        files
            .check_writable(".git/config")
            .unwrap_err()
            .is_protected()
    );
    files.create_dir("outputs/run-1").unwrap();
    assert_eq!(files.list("outputs").await.unwrap().len(), 1);
}

#[tokio::test]
async fn a_session_opened_in_a_workspace_takes_its_directory_defaults_and_mounts() {
    let state = tempfile::tempdir().unwrap();
    let host = tempfile::tempdir().unwrap();
    let raw = host.path().join("raw");
    std::fs::create_dir_all(&raw).unwrap();
    let storage = AcpStorage::open_in_memory().await.unwrap();
    let harness = storage
        .create_harness(&HarnessInput {
            name: "H".to_owned(),
            preset: None,
            command: "true".to_owned(),
            args: vec![],
            env: Default::default(),
            env_remove: vec![],
            default_cwd: Some(host.path().join("harness-default").display().to_string()),
            auth_method: None,
            permission_mode: PermissionMode::Ask,
            description: None,
            tags: vec![],
            attach_mcp: false,
            mcp_access: McpAccessMode::ReadOnly,
            enabled: true,
        })
        .await
        .unwrap();
    let manager = crate::manager::AcpManager::with_state_dir(
        storage,
        host.path().join("manager-default"),
        state.path().to_path_buf(),
        None,
    )
    .await
    .unwrap();
    let ws = manager
        .workspaces()
        .create(&CreateWorkspaceInput {
            name: "Project".to_owned(),
            mounts: vec![WorkspaceMount {
                link_skills: true,
                ..Default::default()
            }],
            ..Default::default()
        })
        .await;
    // A mount without a path is refused before anything is created.
    assert!(matches!(ws, Err(AcpError::InvalidConfig(_))));

    let ws = manager
        .workspaces()
        .create(&CreateWorkspaceInput {
            name: "Project".to_owned(),
            mounts: vec![WorkspaceMount {
                path: raw.display().to_string(),
                link_skills: true,
                ..Default::default()
            }],
            standing_instructions: Some("Deliverables go in outputs/.".to_owned()),
            mcp_access: Some(McpAccessMode::Curate),
            ..Default::default()
        })
        .await
        .unwrap();
    let request = |cwd: Option<&str>, workspace_id: Option<&str>| CreateSessionRequest {
        workspace_id: workspace_id.map(ToOwned::to_owned),
        harness_id: harness.id.clone(),
        title: None,
        cwd: cwd.map(ToOwned::to_owned),
        additional_dirs: vec![raw.display().to_string()],
        linked_skill_roots: vec![],
        standing_instructions: Some("Be brief.".to_owned()),
        permission_mode: None,
        attach_mcp: Some(false),
        mcp_access: None,
        created_by_agent: None,
        wiki_entry_id: None,
        auto_start: false,
    };
    let other = host.path().join("other");
    std::fs::create_dir_all(&other).unwrap();
    assert!(matches!(
        manager
            .create_session(request(Some(&other.display().to_string()), Some(&ws.id)))
            .await
            .unwrap_err(),
        AcpError::InvalidConfig(_)
    ));
    assert!(matches!(
        manager
            .create_session(request(None, Some("missing")))
            .await
            .unwrap_err(),
        AcpError::NotFound(_)
    ));

    let session = manager
        .create_session(request(None, Some(&ws.id)))
        .await
        .unwrap();
    let summary = session.summary;
    let raw = raw.canonicalize().unwrap().display().to_string();
    let inputs = format!("{}/inputs", ws.root_path);
    assert_eq!(summary.workspace_id.as_deref(), Some(ws.id.as_str()));
    assert_eq!(summary.cwd, ws.root_path);
    assert_eq!(summary.additional_dirs, [raw.as_str()]);
    assert_eq!(summary.read_only_dirs, [inputs, raw.clone()]);
    assert_eq!(summary.linked_skill_roots, [raw]);
    // The workspace's defaults sit between the harness's and the request's.
    assert_eq!(summary.permission_mode, PermissionMode::AutoAllowWorkspace);
    assert_eq!(summary.mcp_access, McpAccessMode::Curate);
    assert_eq!(
        summary.standing_instructions.as_deref(),
        Some("Deliverables go in outputs/.\n\nBe brief.")
    );

    // A session outside any workspace keeps the old behaviour exactly.
    let plain = manager
        .create_session(CreateSessionRequest {
            workspace_id: None,
            harness_id: harness.id.clone(),
            title: None,
            cwd: Some(other.display().to_string()),
            additional_dirs: vec![],
            permission_mode: None,
            attach_mcp: Some(false),
            mcp_access: None,
            created_by_agent: None,
            wiki_entry_id: None,
            linked_skill_roots: vec![],
            standing_instructions: None,
            auto_start: false,
        })
        .await
        .unwrap();
    assert!(plain.summary.workspace_id.is_none());
    assert!(plain.summary.read_only_dirs.is_empty());
    assert_eq!(plain.summary.permission_mode, PermissionMode::Ask);
    assert_eq!(
        plain.summary.cwd,
        other.canonicalize().unwrap().display().to_string()
    );

    // An archived workspace takes no new session.
    manager
        .workspaces()
        .update(
            &ws.id,
            &UpdateWorkspaceInput {
                archived: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        manager
            .create_session(request(None, Some(&ws.id)))
            .await
            .unwrap_err(),
        AcpError::InvalidConfig(_)
    ));
}

#[tokio::test]
async fn mounts_added_later_reach_the_workspace_sessions() {
    let fx = Fixture::new().await;
    let raw = fx.host_dir("raw");
    let ws = fx
        .service
        .create(&fx.managed_input("Project"))
        .await
        .unwrap();
    stored_session(&fx.storage, "s-1", &ws.root_path, &[], &[], None).await;
    fx.storage
        .set_session_workspace("s-1", Some(&ws.id))
        .await
        .unwrap();

    fx.service
        .update(
            &ws.id,
            &UpdateWorkspaceInput {
                mounts: Some(vec![WorkspaceMount {
                    alias: Some("raw".to_owned()),
                    ..Fixture::mount(&raw, MountAccess::ReadOnly)
                }]),
                standing_instructions: Some(Some("Keep notes in work/.".to_owned())),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let row = fx.storage.get_session("s-1").await.unwrap().unwrap();
    assert_eq!(
        row.additional_dirs,
        [raw.canonicalize().unwrap().display().to_string()]
    );
    assert_eq!(row.read_only_dirs.len(), 2);
    assert_eq!(
        row.standing_instructions.as_deref(),
        Some("Keep notes in work/.")
    );
    assert!(
        Path::new(&ws.root_path)
            .join(INPUTS_DIR)
            .join("raw")
            .is_symlink()
    );

    // A session in another workspace is untouched.
    stored_session(
        &fx.storage,
        "s-2",
        &fx.host_dir("elsewhere").display().to_string(),
        &[],
        &[],
        None,
    )
    .await;
    let row = fx.storage.get_session("s-2").await.unwrap().unwrap();
    assert!(row.additional_dirs.is_empty() && row.read_only_dirs.is_empty());
}

#[tokio::test]
async fn archiving_hides_a_workspace_without_touching_its_files() {
    let fx = Fixture::new().await;
    let ws = fx
        .service
        .create(&fx.managed_input("Project"))
        .await
        .unwrap();
    fx.service
        .update(
            &ws.id,
            &UpdateWorkspaceInput {
                archived: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(fx.service.list(false).await.unwrap().is_empty());
    assert_eq!(fx.service.list(true).await.unwrap().len(), 1);
    assert!(Path::new(&ws.root_path).join(OUTPUTS_DIR).is_dir());
}

#[tokio::test]
async fn data_pool_mounts_resolve_local_and_remote_target_manifest() {
    let fx = Fixture::new().await;
    let state = tempfile::tempdir().unwrap();
    let lake = std::sync::Arc::new(
        data_lake::DataLake::open_with_root(
            state.path().join("datalake.db"),
            state.path().join("store"),
        )
        .await
        .unwrap(),
    );
    fx.service.set_datalake(lake.clone());
    let data_dir = fx.host_dir("raw-cohort");
    std::fs::write(data_dir.join("cohort.csv"), "sample,group\n1,case\n").unwrap();
    let registered = lake
        .register(data_lake::RegisterRequest {
            namespace: "raw.ukb".into(),
            title: "Cohort".into(),
            format: "csv".into(),
            path: data_dir.display().to_string(),
            storage_mode: Some(data_lake::StorageMode::Linked),
            ..Default::default()
        })
        .await
        .unwrap();

    let ws = fx
        .service
        .create(&CreateWorkspaceInput {
            name: "Pool local".into(),
            mounts: vec![WorkspaceMount {
                path: String::new(),
                source: MountSource::DataPool {
                    dataset_id: registered.asset.id.clone(),
                    version: Some("v1".into()),
                },
                ..Default::default()
            }],
            ..Default::default()
        })
        .await
        .unwrap();
    let mount = &ws.mounts[0];
    assert_eq!(mount.access, MountAccess::ReadOnly);
    assert!(mount.is_local_mount());
    let info = mount.data_pool.as_ref().unwrap();
    assert_eq!(info.status, DataPoolMountStatus::AvailableOnTarget);
    assert_eq!(info.version, 1);
    assert_eq!(info.logical_uri, registered.logical_uri);
    assert_eq!(info.wiki_entry_ids, Vec::<String>::new());
    assert_eq!(mount.alias.as_deref(), Some(registered.asset.slug.as_str()));
    let link = Path::new(&ws.root_path)
        .join(INPUTS_DIR)
        .join(&registered.asset.slug);
    assert_eq!(
        std::fs::read_link(&link).unwrap(),
        PathBuf::from(data_dir.canonicalize().unwrap())
    );
    let manifest: serde_json::Value = serde_json::from_slice(
        &std::fs::read(Path::new(&ws.root_path).join(MANIFEST_FILE)).unwrap(),
    )
    .unwrap();
    assert_eq!(manifest["inputs"][0]["status"], "available_on_target");
    assert_eq!(manifest["inputs"][0]["local"], true);
    assert_eq!(
        manifest["inputs"][0]["data_pool"]["asset_id"],
        registered.asset.id
    );

    // A workspace bound to a remote target reports target metadata and
    // needs_transfer when only the local replica exists.
    let hpc = lake
        .register_location(data_lake::LocationInput {
            id: Some("hpc-a".into()),
            name: "HPC A".into(),
            kind: data_lake::LocationKind::HpcCluster,
            ssh_host: Some("hpc-a".into()),
            network_zone: Some("campus-vpn".into()),
            scheduler: Some("slurm".into()),
            default_scratch_root: Some("/scratch/wjx".into()),
            notes: String::new(),
        })
        .await
        .unwrap();
    let remote_ws = fx
        .service
        .create(&CreateWorkspaceInput {
            name: "Pool remote".into(),
            target_location_id: Some(hpc.id.clone()),
            remote_root_path: Some("/scratch/ws".into()),
            mounts: vec![WorkspaceMount {
                path: String::new(),
                source: MountSource::DataPool {
                    dataset_id: registered.asset.id.clone(),
                    version: Some("v1".into()),
                },
                ..Default::default()
            }],
            ..Default::default()
        })
        .await
        .unwrap();
    let mount = &remote_ws.mounts[0];
    assert!(!mount.is_local_mount());
    let info = mount.data_pool.as_ref().unwrap();
    assert_eq!(info.status, DataPoolMountStatus::NeedsTransfer);
    assert_eq!(info.ssh_host.as_deref(), Some("hpc-a"));
    assert_eq!(info.network_zone.as_deref(), Some("campus-vpn"));
    assert_eq!(info.scheduler.as_deref(), Some("slurm"));
    assert_eq!(
        info.remote_path.as_deref(),
        Some(format!("/scratch/ws/{}", registered.asset.slug).as_str())
    );
    assert!(info.local_path.is_some());
    assert!(
        !Path::new(&remote_ws.root_path)
            .join(INPUTS_DIR)
            .join(&registered.asset.slug)
            .exists()
    );
    let manifest: serde_json::Value = serde_json::from_slice(
        &std::fs::read(Path::new(&remote_ws.root_path).join(MANIFEST_FILE)).unwrap(),
    )
    .unwrap();
    assert_eq!(manifest["workspace"]["target_location_id"], "hpc-a");
    assert_eq!(manifest["workspace"]["remote_root_path"], "/scratch/ws");
    assert_eq!(manifest["target_location"]["ssh_host"], "hpc-a");
    assert_eq!(manifest["target_location"]["network_zone"], "campus-vpn");
    assert_eq!(manifest["target_location"]["scheduler"], "slurm");
    assert_eq!(
        manifest["inputs"][0]["remote_path"],
        format!("/scratch/ws/{}", registered.asset.slug)
    );
    assert_eq!(manifest["inputs"][0]["ssh_host"], "hpc-a");
    assert_eq!(manifest["inputs"][0]["status"], "needs_transfer");
    assert_eq!(manifest["inputs"][0]["local"], false);

    // Unknown target locations are refused before creating anything.
    let err = fx
        .service
        .create(&CreateWorkspaceInput {
            name: "Bad target".into(),
            target_location_id: Some("missing-node".into()),
            ..Default::default()
        })
        .await
        .unwrap_err();
    assert!(matches!(err, AcpError::InvalidConfig(_)), "{err}");
}

#[test]
fn update_input_distinguishes_missing_null_and_value() {
    let missing: UpdateWorkspaceInput = serde_json::from_value(serde_json::json!({})).unwrap();
    assert!(missing.target_location_id.is_none());
    assert!(missing.wiki_entry_id.is_none());
    let cleared: UpdateWorkspaceInput =
        serde_json::from_value(serde_json::json!({ "target_location_id": null })).unwrap();
    assert_eq!(cleared.target_location_id, Some(None));
    let set: UpdateWorkspaceInput =
        serde_json::from_value(serde_json::json!({ "target_location_id": "hpc-a" })).unwrap();
    assert_eq!(set.target_location_id, Some(Some("hpc-a".into())));
}
