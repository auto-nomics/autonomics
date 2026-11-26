//! Managed installs: pinning a finished plugin from a git commit or a host
//! directory without any development workspace.

mod common;

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use plugin_rsi::{
    Environment, EnvironmentCatalog, EnvironmentRegistry, GhPublisher, GhPublisherConfig, GitRepo,
    InstalledPluginSource, ManagedPluginSource, PluginInfra, PluginRegistryControl,
    PluginStateLayout, PluginStore,
};

const ENVIRONMENT_REFERENCE: &str = "docker.io/library/alpine@sha256:0123456789012345678901234567890123456789012345678901234567890123";
const AUTHOR: (&str, &str) = ("Autonomics RSI", "rsi@example.com");

#[derive(Default)]
struct NoopRegistry;

impl PluginRegistryControl for NoopRegistry {
    fn installed_node_addresses(&self) -> plugin_rsi::Result<Vec<String>> {
        Ok(Vec::new())
    }

    fn reload_plugin(&self, _plugin_name: &str) -> plugin_rsi::Result<()> {
        Ok(())
    }

    fn uninstall_plugin(&self, _plugin_name: &str) -> plugin_rsi::Result<()> {
        Ok(())
    }
}

fn open(state: &Path) -> Arc<PluginInfra> {
    let mut catalog = EnvironmentCatalog::default();
    catalog.insert(
        "alpine",
        Environment {
            reference: ENVIRONMENT_REFERENCE.into(),
            interpreters: vec!["sh".into()],
        },
    );
    let publisher = Arc::new(GhPublisher::new(GhPublisherConfig::default()));
    let infra = Arc::new(
        PluginInfra::open_with_environments(
            state,
            "main",
            AUTHOR.0,
            AUTHOR.1,
            EnvironmentRegistry::ephemeral(catalog),
            publisher.clone(),
            publisher,
        )
        .unwrap(),
    );
    infra.configure_registry(Arc::new(NoopRegistry));
    infra
}

fn catalog() -> EnvironmentCatalog {
    let mut catalog = EnvironmentCatalog::default();
    catalog.insert(
        "alpine",
        Environment {
            reference: ENVIRONMENT_REFERENCE.into(),
            interpreters: vec!["sh".into()],
        },
    );
    catalog
}

/// A finished plugin tree: the runnable scaffold, produced by the development
/// store of a throwaway state directory and detached from it.
fn finished_plugin(name: &str) -> (tempfile::TempDir, PathBuf) {
    let state = tempfile::tempdir().unwrap();
    let layout = PluginStateLayout::v2(state.path());
    let store = PluginStore::open_with_layout(layout, "main", AUTHOR.0, AUTHOR.1);
    store
        .create_scaffolded(name, "alpine", "Managed install fixture", &catalog())
        .unwrap();
    let source = tempfile::tempdir().unwrap();
    let directory = source.path().join(name);
    copy_tree(&store.root().join(name), &directory);
    (source, directory)
}

fn copy_tree(source: &Path, destination: &Path) {
    if source.file_name().is_some_and(|name| name == ".git") {
        return;
    }
    std::fs::create_dir_all(destination).unwrap();
    for entry in std::fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &destination.join(entry.file_name()));
        } else {
            std::fs::copy(entry.path(), destination.join(entry.file_name())).unwrap();
        }
    }
}

/// The demo script the DAG would load for `name`, read through the runtime
/// materialization rather than any particular source.
fn active_script(infra: &PluginInfra, name: &str) -> String {
    let runtime = infra.store().runtime_root().join(name);
    std::fs::read_to_string(runtime.join("scripts/demo.sh")).unwrap()
}

fn write_script(directory: &Path, body: &str) {
    std::fs::write(directory.join("scripts").join("demo.sh"), body).unwrap();
}

#[test]
fn directory_install_pins_an_immutable_snapshot_without_a_workspace() {
    let state = tempfile::tempdir().unwrap();
    let infra = open(state.path());
    let (_source, directory) = finished_plugin("managed");
    let layout = PluginStateLayout::v2(state.path());

    let outcome = infra
        .install_managed(
            "managed",
            &ManagedPluginSource::Directory {
                path: directory.clone(),
            },
        )
        .unwrap();
    assert_eq!(outcome.owned_kinds.len(), 1);
    let InstalledPluginSource::Local(active) = &outcome.source else {
        panic!("a directory install must pin a local snapshot");
    };

    // The registry points at a snapshot, not at the user's directory, and the
    // runtime materialization resolves through it.
    let declared = infra.store().registry_sources().unwrap();
    assert_eq!(
        declared["managed"].path.as_deref(),
        Some(active.path.as_path())
    );
    assert!(
        layout
            .workspace_root()
            .join("managed")
            .symlink_metadata()
            .is_err()
    );
    assert!(active_script(&infra, "managed").starts_with("#!/bin/sh"));
    assert!(!active.path.join(".git").exists());

    // A managed plugin has no development workspace but is still installed.
    let listed: Vec<String> = infra
        .store()
        .list()
        .unwrap()
        .into_iter()
        .map(|manifest| manifest.plugin_name)
        .collect();
    assert_eq!(listed, vec!["managed"]);

    // Editing the user's directory never changes what is installed.
    let before = std::fs::read_to_string(active.path.join("scripts/demo.sh")).unwrap();
    write_script(&directory, "#!/bin/sh\necho edited\n");
    infra.store().materialize_registry().unwrap();
    assert_eq!(active_script(&infra, "managed"), before);
}

#[test]
fn git_install_pins_the_requested_commit() {
    let state = tempfile::tempdir().unwrap();
    let infra = open(state.path());
    let (_source, directory) = finished_plugin("pinned");
    // Publish the finished tree as a local git remote.
    let remote_repo = GitRepo::init(&directory, "main").unwrap();
    remote_repo
        .snapshot_commit("plugin: finished", AUTHOR.0, AUTHOR.1)
        .unwrap();
    let commit = remote_repo.head().unwrap();
    let remote = format!("file://{}", directory.display());
    let layout = PluginStateLayout::v2(state.path());

    let outcome = infra
        .install_managed(
            "pinned",
            &ManagedPluginSource::Git {
                remote: remote.clone(),
                commit: commit.clone(),
            },
        )
        .unwrap();

    let InstalledPluginSource::Git(active) = outcome.source else {
        panic!("a git install must pin a git source");
    };
    assert_eq!(active.commit, commit);
    let declared = infra.store().registry_sources().unwrap();
    assert_eq!(declared["pinned"].git.as_deref(), Some(remote.as_str()));
    assert_eq!(declared["pinned"].rev, Some(commit));
    assert!(layout.runtime_root().join("pinned/manifest.toml").is_file());
    assert!(
        layout
            .workspace_root()
            .join("pinned")
            .symlink_metadata()
            .is_err()
    );

    // Mutable refs are refused before anything is cloned.
    let error = infra
        .install_managed(
            "pinned",
            &ManagedPluginSource::Git {
                remote,
                commit: "main".into(),
            },
        )
        .unwrap_err()
        .to_string();
    assert!(error.contains("40-hex"), "{error}");
    // The failed change left the installed source untouched.
    assert_eq!(
        infra.store().installed_source("pinned").unwrap(),
        InstalledPluginSource::Git(active)
    );
}

#[test]
fn admission_rejects_a_misnamed_plugin_and_leaves_the_registry_alone() {
    let state = tempfile::tempdir().unwrap();
    let infra = open(state.path());
    let (_source, directory) = finished_plugin("managed");

    let error = infra
        .install_managed(
            "other-name",
            &ManagedPluginSource::Directory { path: directory },
        )
        .unwrap_err()
        .to_string();
    assert!(error.contains("does not match"), "{error}");
    assert!(infra.store().registry_sources().unwrap().is_empty());
    let layout = PluginStateLayout::v2(state.path());
    assert!(!layout.snapshot_root().join(".staging/other-name").exists());
}

#[test]
fn replacing_a_managed_install_can_be_rolled_back() {
    let state = tempfile::tempdir().unwrap();
    let infra = open(state.path());
    let (_source, directory) = finished_plugin("managed");
    let first = infra
        .install_managed(
            "managed",
            &ManagedPluginSource::Directory {
                path: directory.clone(),
            },
        )
        .unwrap()
        .source;

    write_script(&directory, "#!/bin/sh\necho second\n");
    let second = infra
        .install_managed(
            "managed",
            &ManagedPluginSource::Directory {
                path: directory.clone(),
            },
        )
        .unwrap()
        .source;
    assert_ne!(first, second);
    let InstalledPluginSource::Local(snapshot) = &second else {
        panic!("local snapshot expected");
    };
    assert_eq!(
        std::fs::read_to_string(snapshot.path.join("scripts/demo.sh")).unwrap(),
        "#!/bin/sh\necho second\n"
    );

    let restored = infra.rollback("managed").unwrap();
    assert_eq!(restored, first);
    let installed = infra.store().installed_source("managed").unwrap();
    assert_eq!(installed, first);

    // The source rolled back from is the next target: history is a stack.
    let forward = infra.rollback("managed").unwrap();
    assert_eq!(forward, second);
}

#[test]
fn uninstalling_a_managed_plugin_only_touches_the_registry() {
    let state = tempfile::tempdir().unwrap();
    let infra = open(state.path());
    let (_source, directory) = finished_plugin("managed");
    let installed = infra
        .install_managed(
            "managed",
            &ManagedPluginSource::Directory {
                path: directory.clone(),
            },
        )
        .unwrap()
        .source;
    let layout = PluginStateLayout::v2(state.path());

    let removed = infra.uninstall("managed").unwrap();
    assert_eq!(removed, installed);
    assert!(infra.store().registry_sources().unwrap().is_empty());
    assert!(
        layout
            .runtime_root()
            .join("managed")
            .symlink_metadata()
            .is_err()
    );

    // Snapshots and the user's directory are retained for a later reinstall.
    let InstalledPluginSource::Local(local) = installed else {
        panic!("local snapshot expected");
    };
    assert!(local.path.join("manifest.toml").is_file());
    assert!(directory.join("manifest.toml").is_file());
    assert!(
        infra
            .rollback("managed")
            .unwrap_err()
            .to_string()
            .contains("no rollback base")
    );

    infra
        .install_managed(
            "managed",
            &ManagedPluginSource::Directory { path: directory },
        )
        .unwrap();
    assert_eq!(infra.store().list().unwrap().len(), 1);
}

#[test]
fn agent_development_tools_are_untouched_by_management() {
    // The management surface is additive: the agent toolset still carries the
    // full development loop beside the management tools.
    let tools = plugin_rsi::plugin_development_tool_registrations("management-agent");
    let names: Vec<&str> = tools
        .iter()
        .map(|tool| tool.definition.name.as_str())
        .collect();
    for expected in [
        "plugin_create",
        "plugin_fork",
        "plugin_node_create",
        "plugin_node_update",
        "plugin_r_node_create",
        "plugin_container_run",
        "plugin_install",
        "plugin_uninstall",
        "plugin_status",
    ] {
        assert!(
            names.contains(&expected),
            "{expected} missing from {names:?}"
        );
    }
}
