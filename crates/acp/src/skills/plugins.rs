//! Skill roots of the plugins Claude Code and Antigravity load for a
//! workspace.
//!
//! Port of Orca's `main/skills/discovery/plugin-skill-sources.ts`,
//! `claude-plugin-skill-sources.ts`, `antigravity-plugin-skill-sources.ts`
//! and `plugin-skill-metadata.ts`. The WSL variant of the Claude lookup is
//! not ported. Orca lists no Antigravity plugin while its chats run in a home
//! it owns (`lastAntigravityChatRunsInOrcaHome`, Electron app state); here the
//! plugins of `~/.gemini/config/plugins` are always listed, the plain-
//! filesystem equivalent for a harness that reads the user's own home.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::jsonc::parse_jsonc_optional;

use super::types::{SkillProviderTag, SkillScanRoot, SkillSourceKind};

const AGENT_SKILLS: &[SkillProviderTag] = &[SkillProviderTag::AgentSkills];

/// Largest plugin metadata file read (Orca `MAX_PLUGIN_METADATA_BYTES`).
pub const MAX_PLUGIN_METADATA_BYTES: u64 = 4 * 1024 * 1024;
const MAX_ANTIGRAVITY_PLUGINS: usize = 64;
const MAX_MANIFEST_BYTES: u64 = 4 * 1024;
const MAX_CONFIG_BYTES: u64 = 64 * 1024;

/// A plugin's display name with unsafe characters dropped, cut to 80
/// characters (Orca `safePluginLabel`).
pub fn safe_plugin_label(package_name: &str) -> String {
    let safe: String = package_name
        .chars()
        .filter(|c| !c.is_control())
        .take(80)
        .collect();
    if safe.is_empty() {
        "plugin".to_string()
    } else {
        safe
    }
}

/// A plugin's metadata file, or `None` when it is missing, not a file, too
/// large or unreadable (Orca `readPluginMetadataFile`).
pub fn read_plugin_metadata_file(path: &Path, max_bytes: u64) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > max_bytes {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// A JSON-with-comments document that is an object (Orca `parseJsonObject`
/// and `parseJsoncObject`, `shared/workspace-setup/…`, which the sparse
/// checkout lacks; read here as JSONC, since agy parses its files that way).
/// Empty content is not an object.
fn parse_json_object(text: &str) -> Option<serde_json::Map<String, Value>> {
    match parse_jsonc_optional(text).ok()? {
        Some(Value::Object(map)) => Some(map),
        _ => None,
    }
}

/// A 16-hex-digit id for a path (Orca `stablePathId` is SHA-1 cut to 16
/// hex digits; SHA-256 is what this crate already has).
pub fn stable_path_id(path: &Path) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(path.to_string_lossy().as_bytes());
    digest
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Skill roots of the plugins Claude and Antigravity load for `cwd` (Orca
/// `discoverPluginSkillSources`).
pub fn discover_plugin_skill_sources(home: &Path, cwd: &Path) -> Vec<SkillScanRoot> {
    let mut roots = claude_plugin_skill_sources(home, cwd);
    roots.extend(antigravity_plugin_skill_sources(home));
    roots
}

/// Where Claude Code records its plugins and enables them (Orca
/// `getClaudePluginMetadataPaths`): the installed-plugin registry, then the
/// settings files it merges — user, project, project-local — in that order.
pub fn claude_plugin_metadata_paths(home: &Path, cwd: &Path) -> (PathBuf, Vec<PathBuf>) {
    (
        home.join(".claude")
            .join("plugins")
            .join("installed_plugins.json"),
        vec![
            home.join(".claude").join("settings.json"),
            cwd.join(".claude").join("settings.json"),
            cwd.join(".claude").join("settings.local.json"),
        ],
    )
}

#[derive(Debug)]
struct ClaudePluginInstall {
    scope: &'static str,
    install_path: PathBuf,
    project_path: Option<PathBuf>,
    timestamp: i64,
}

fn parse_install(value: &Value) -> Option<ClaudePluginInstall> {
    let record = value.as_object()?;
    let scope = match record.get("scope")?.as_str()? {
        "user" => "user",
        "project" => "project",
        "local" => "local",
        _ => return None,
    };
    let install_path = PathBuf::from(record.get("installPath")?.as_str()?);
    let project_path = record
        .get("projectPath")
        .and_then(Value::as_str)
        .map(PathBuf::from);
    // An unparseable date reads as 0 (Orca `installTimestamp`).
    let timestamp = record
        .get("lastUpdated")
        .or_else(|| record.get("installedAt"))
        .and_then(Value::as_str)
        .and_then(|text| chrono::DateTime::parse_from_rfc3339(text).ok())
        .map_or(0, |time| time.timestamp_millis());
    Some(ClaudePluginInstall {
        scope,
        install_path,
        project_path,
        timestamp,
    })
}

/// Whether an install applies to `cwd`: every user install does; a project or
/// local one only when `cwd` sits inside its project (Orca
/// `isProjectInstallApplicable`).
fn install_applies(install: &ClaudePluginInstall, cwd: &Path) -> bool {
    if install.scope == "user" {
        return true;
    }
    let Some(project) = &install.project_path else {
        return false;
    };
    if !project.is_absolute() {
        return false;
    }
    let relative = super::providers::relative_path(project, cwd);
    !(relative.has_root()
        || relative
            .components()
            .any(|c| c == std::path::Component::ParentDir))
}

fn install_priority(install: &ClaudePluginInstall) -> u8 {
    match install.scope {
        "local" => 2,
        "project" => 1,
        _ => 0,
    }
}

/// The one install of a plugin that is active for `cwd`: applicable with an
/// absolute path, most specific scope first, then the longest project path,
/// then the newest (Orca `selectActiveInstall`).
fn select_active_install(values: &[Value], cwd: &Path) -> Option<ClaudePluginInstall> {
    values
        .iter()
        .filter_map(parse_install)
        .filter(|install| install.install_path.is_absolute() && install_applies(install, cwd))
        // A stable sort keeps the first of equals, as the maximum of a reversed run does.
        .rev()
        .max_by_key(|install| {
            (
                install_priority(install),
                install
                    .project_path
                    .as_ref()
                    .map_or(0, |path| path.as_os_str().len()),
                install.timestamp,
            )
        })
}

/// Claude's skill roots for the plugins it loads for `cwd` (Orca
/// `discoverClaudePluginSkillInstalls` then `applyClaudePluginManifestNames`):
/// an install recorded in `installed_plugins.json`, enabled in the merged
/// settings, with its active install selected. Skills sit under
/// `<installPath>/skills` and Claude invokes them as `/<plugin>:<folder>`,
/// where the plugin is the manifest `name` when it has one, else the
/// `<name>` of `<name>@<marketplace>`.
pub fn claude_plugin_skill_sources(home: &Path, cwd: &Path) -> Vec<SkillScanRoot> {
    let (installed_plugins, settings) = claude_plugin_metadata_paths(home, cwd);
    let installed = read_plugin_metadata_file(&installed_plugins, MAX_PLUGIN_METADATA_BYTES);
    let settings: Vec<Option<String>> = settings
        .iter()
        .map(|path| read_plugin_metadata_file(path, MAX_PLUGIN_METADATA_BYTES))
        .collect();
    claude_plugin_skill_roots(
        installed.as_deref(),
        &settings.iter().map(Option::as_deref).collect::<Vec<_>>(),
        cwd,
    )
}

/// The pure half of [`claude_plugin_skill_sources`], for callers that read
/// the files themselves.
pub fn claude_plugin_skill_roots(
    installed_plugins: Option<&str>,
    settings: &[Option<&str>],
    cwd: &Path,
) -> Vec<SkillScanRoot> {
    let Some(plugins) = installed_plugins.and_then(parse_json_object) else {
        return Vec::new();
    };
    let Some(installed) = plugins.get("plugins") else {
        return Vec::new();
    };
    let Some(installed) = installed.as_object() else {
        return Vec::new();
    };
    // Claude merges user, project, then project-local settings in this order.
    let mut enabled: std::collections::HashMap<String, bool> = std::collections::HashMap::new();
    for content in settings.iter().flatten() {
        let Some(settings) = parse_json_object(content) else {
            continue;
        };
        if let Some(configured) = settings.get("enabledPlugins").and_then(Value::as_object) {
            for (plugin_id, value) in configured {
                if let Some(flag) = value.as_bool() {
                    enabled.insert(plugin_id.clone(), flag);
                }
            }
        }
    }
    let mut roots: Vec<SkillScanRoot> = Vec::new();
    for (plugin_id, raw_installs) in installed {
        if enabled.get(plugin_id.as_str()) != Some(&true) {
            continue;
        }
        let Some(installs) = raw_installs.as_array() else {
            continue;
        };
        let Some(install) = select_active_install(installs, cwd) else {
            continue;
        };
        let skills_path = install.install_path.join("skills");
        if roots.iter().any(|root| root.path == skills_path) {
            continue;
        }
        // Fallback namespace when the plugin has no manifest name: the `<name>` of `<name>@<marketplace>`.
        let plugin_name = plugin_id.split('@').next().unwrap_or_default();
        let fallback_label = if plugin_name.is_empty() {
            Path::new(plugin_id)
                .file_name()
                .map_or(plugin_id.clone(), |name| {
                    name.to_string_lossy().into_owned()
                })
        } else {
            plugin_name.to_string()
        };
        // Claude namespaces plugin skills by the manifest `name`, which may differ from the plugin id.
        let manifest = read_plugin_metadata_file(
            &install
                .install_path
                .join(".claude-plugin")
                .join("plugin.json"),
            MAX_PLUGIN_METADATA_BYTES,
        );
        let manifest_name = manifest
            .as_deref()
            .and_then(parse_json_object)
            .and_then(|manifest| {
                manifest
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|name| !name.is_empty())
                    .map(ToOwned::to_owned)
            })
            .or_else(|| (!plugin_name.is_empty()).then(|| plugin_name.to_string()));
        roots.push(SkillScanRoot {
            id: format!("claude-plugin-{}", stable_path_id(&skills_path)),
            label: format!("Claude plugin {}", safe_plugin_label(&fallback_label)),
            path: skills_path,
            source_kind: SkillSourceKind::Plugin,
            plugin_name: manifest_name,
            providers: vec![SkillProviderTag::ClaudeCode],
            owner: Some("claude-code".to_string()),
            readers: None,
        });
    }
    roots
}

/// agy's manifest locations in precedence order; a folder without one is not
/// a plugin.
const MANIFEST_PATHS: &[&[&str]] = &[
    &[".antigravity-plugin", "plugin.json"],
    &[".gemini-plugin", "plugin.json"],
    &["plugin.json"],
];

/// agy loads only the first manifest that exists, and skips the plugin when
/// that one is not a JSON object or has a non-boolean `disabled` (Orca
/// `readManifest`).
fn read_manifest(plugin_path: &Path) -> Option<serde_json::Map<String, Value>> {
    let entries: Vec<String> = std::fs::read_dir(plugin_path)
        .map(|read| {
            read.filter_map(|entry| entry.ok())
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    for segments in MANIFEST_PATHS {
        let manifest_path = segments
            .iter()
            .fold(plugin_path.to_path_buf(), |path, segment| {
                path.join(segment)
            });
        let exists = entries.iter().any(|name| name == segments[0])
            && (segments.len() == 1 || manifest_path.is_file());
        if !exists {
            continue;
        }
        // agy parses its JSON files as JSONC and accepts a leading byte order mark.
        let manifest = parse_json_object(&read_plugin_metadata_file(
            &manifest_path,
            MAX_MANIFEST_BYTES,
        )?)?;
        let disabled_is_boolean = manifest
            .get("disabled")
            .unwrap_or(&Value::Bool(false))
            .is_boolean();
        return disabled_is_boolean.then_some(manifest);
    }
    None
}

fn configured_enablement(config: Option<&str>) -> std::collections::HashMap<String, bool> {
    let mut enabled = std::collections::HashMap::new();
    let Some(plugins) = config
        .and_then(parse_json_object)
        .and_then(|config| config.get("plugins").and_then(Value::as_object).cloned())
    else {
        return enabled;
    };
    for (folder, entry) in &plugins {
        if let Some(flag) = entry.get("enabled").and_then(Value::as_bool) {
            enabled.insert(folder.clone(), flag);
        }
    }
    enabled
}

/// Skill roots of the plugins agy loads from `~/.gemini/config/plugins`
/// (Orca `discoverAntigravityPluginSkillSources`): `config.json`'s
/// `plugins.<folder>.enabled` wins, else the manifest's `"disabled": true`
/// keeps one off. Their skills are listed by their unprefixed names.
pub fn antigravity_plugin_skill_sources(home: &Path) -> Vec<SkillScanRoot> {
    let config_root = home.join(".gemini").join("config");
    let plugins_root = config_root.join("plugins");
    let mut folders: Vec<String> = std::fs::read_dir(&plugins_root)
        .map(|read| {
            read.filter_map(|entry| entry.ok())
                .filter(|entry| {
                    entry
                        .file_type()
                        .is_ok_and(|kind| kind.is_dir() || kind.is_symlink())
                })
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    folders.sort();
    folders.truncate(MAX_ANTIGRAVITY_PLUGINS);
    if folders.is_empty() {
        return Vec::new();
    }
    let configured = configured_enablement(
        read_plugin_metadata_file(&config_root.join("config.json"), MAX_CONFIG_BYTES).as_deref(),
    );
    folders
        .into_iter()
        .filter_map(|folder| {
            let enabled_in_config = configured.get(&folder);
            if enabled_in_config == Some(&false) {
                return None;
            }
            let plugin_path = plugins_root.join(&folder);
            let manifest = read_manifest(&plugin_path)?;
            if manifest.get("disabled").and_then(Value::as_bool) == Some(true)
                && enabled_in_config.is_none()
            {
                return None;
            }
            let skills_path = plugin_path.join("skills");
            Some(SkillScanRoot {
                id: format!("antigravity-plugin-{}", stable_path_id(&skills_path)),
                label: format!("Antigravity plugin {}", safe_plugin_label(&folder)),
                path: skills_path,
                source_kind: SkillSourceKind::Plugin,
                plugin_name: None,
                providers: AGENT_SKILLS.to_vec(),
                owner: Some("antigravity".to_string()),
                readers: None,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn agy_plugin(home: &Path, folder: &str, manifest_at: Option<&[&str]>, manifest: &str) {
        let plugin = home
            .join(".gemini")
            .join("config")
            .join("plugins")
            .join(folder);
        write(
            &plugin
                .join("skills")
                .join(format!("{folder}-folder"))
                .join("SKILL.md"),
            &format!("---\nname: {folder}-skill\ndescription: From {folder}\n---\n"),
        );
        if let Some(segments) = manifest_at {
            write(
                &segments
                    .iter()
                    .fold(plugin.clone(), |path, segment| path.join(segment)),
                manifest,
            );
        }
    }

    #[test]
    fn antigravity_lists_the_plugins_agy_enables_by_their_unprefixed_names() {
        let base = tempfile::tempdir().unwrap();
        let home = base.path().join("home");
        agy_plugin(&home, "on", Some(&["plugin.json"]), r#"{"name":"on"}"#);
        agy_plugin(
            &home,
            "alt-manifest",
            Some(&[".antigravity-plugin", "plugin.json"]),
            "{}",
        );
        agy_plugin(
            &home,
            "ships-off",
            Some(&["plugin.json"]),
            r#"{"disabled":true}"#,
        );
        agy_plugin(
            &home,
            "turned-on",
            Some(&["plugin.json"]),
            r#"{"disabled":true}"#,
        );
        agy_plugin(&home, "turned-off", Some(&["plugin.json"]), "{}");
        agy_plugin(
            &home,
            "gemini-manifest",
            Some(&[".gemini-plugin", "plugin.json"]),
            "{}",
        );
        agy_plugin(&home, "no-manifest", None, "");
        agy_plugin(&home, "invalid-json", Some(&["plugin.json"]), "{");
        agy_plugin(&home, "empty-manifest", Some(&["plugin.json"]), "");
        agy_plugin(&home, "array-manifest", Some(&["plugin.json"]), "[]");
        agy_plugin(
            &home,
            "string-disabled",
            Some(&["plugin.json"]),
            r#"{"disabled":"true"}"#,
        );
        agy_plugin(
            &home,
            "jsonc",
            Some(&["plugin.json"]),
            "{\n  // comment\n  \"name\": \"jsonc\"\n}",
        );
        agy_plugin(
            &home,
            "bom",
            Some(&["plugin.json"]),
            "\u{feff}{\"name\": \"bom\"}",
        );
        write(
            &home.join(".gemini").join("config").join("config.json"),
            r#"{"plugins":{"turned-on":{"enabled":true},"turned-off":{"enabled":false}}}"#,
        );
        let roots = antigravity_plugin_skill_sources(&home);
        let mut names: Vec<&str> = roots
            .iter()
            .map(|root| {
                root.path
                    .parent()
                    .unwrap()
                    .file_name()
                    .unwrap()
                    .to_str()
                    .unwrap()
            })
            .collect();
        names.sort();
        assert_eq!(
            names,
            vec![
                "alt-manifest",
                "bom",
                "gemini-manifest",
                "jsonc",
                "on",
                "turned-on"
            ]
        );
        assert!(roots.iter().all(|root| root.plugin_name.is_none()));
        assert!(
            roots
                .iter()
                .all(|root| root.owner.as_deref() == Some("antigravity"))
        );
        assert!(
            roots
                .iter()
                .all(|root| root.source_kind == SkillSourceKind::Plugin)
        );
        let mut labels: Vec<&str> = roots.iter().map(|root| root.label.as_str()).collect();
        labels.sort();
        assert_eq!(
            labels,
            vec![
                "Antigravity plugin alt-manifest",
                "Antigravity plugin bom",
                "Antigravity plugin gemini-manifest",
                "Antigravity plugin jsonc",
                "Antigravity plugin on",
                "Antigravity plugin turned-on"
            ]
        );
    }

    #[test]
    fn antigravity_reads_only_the_first_manifest_in_precedence_order() {
        let base = tempfile::tempdir().unwrap();
        let home = base.path().join("home");
        agy_plugin(
            &home,
            "antigravity-first",
            Some(&[".antigravity-plugin", "plugin.json"]),
            "{}",
        );
        agy_plugin(
            &home,
            "antigravity-first",
            Some(&[".gemini-plugin", "plugin.json"]),
            r#"{"disabled":true}"#,
        );
        agy_plugin(
            &home,
            "antigravity-first",
            Some(&["plugin.json"]),
            r#"{"disabled":true}"#,
        );
        agy_plugin(
            &home,
            "gemini-over-root",
            Some(&[".gemini-plugin", "plugin.json"]),
            r#"{"disabled":true}"#,
        );
        agy_plugin(&home, "gemini-over-root", Some(&["plugin.json"]), "{}");
        agy_plugin(
            &home,
            "invalid-first",
            Some(&[".antigravity-plugin", "plugin.json"]),
            "{",
        );
        agy_plugin(&home, "invalid-first", Some(&["plugin.json"]), "{}");
        agy_plugin(
            &home,
            "string-disabled-first",
            Some(&[".gemini-plugin", "plugin.json"]),
            r#"{"disabled":"false"}"#,
        );
        agy_plugin(&home, "string-disabled-first", Some(&["plugin.json"]), "{}");
        let roots = antigravity_plugin_skill_sources(&home);
        assert_eq!(
            roots.len(),
            1,
            "{:?}",
            roots.iter().map(|root| &root.path).collect::<Vec<_>>()
        );
        assert!(roots[0].path.ends_with("antigravity-first/skills"));
    }

    #[test]
    fn antigravity_skips_oversized_or_unparseable_files() {
        let base = tempfile::tempdir().unwrap();
        let home = base.path().join("home");
        agy_plugin(&home, "small", Some(&["plugin.json"]), "{}");
        agy_plugin(
            &home,
            "large",
            Some(&["plugin.json"]),
            &format!("{{\"padding\":\"{}\"}}", "x".repeat(4 * 1024)),
        );
        write(
            &home.join(".gemini").join("config").join("config.json"),
            &format!(
                "{{\"plugins\":{{\"small\":{{\"enabled\":false}}}},\"padding\":\"{}\"}}",
                "x".repeat(64 * 1024)
            ),
        );
        // The config over its cap reads as absent, so `small` stays on; the large manifest is skipped.
        let roots = antigravity_plugin_skill_sources(&home);
        assert_eq!(roots.len(), 1);
        assert!(roots[0].path.ends_with("small/skills"));

        let other = base.path().join("other");
        agy_plugin(&other, "valid", Some(&["plugin.json"]), "{}");
        agy_plugin(&other, "deep", Some(&["plugin.json"]), &"[".repeat(10_000));
        let roots = antigravity_plugin_skill_sources(&other);
        assert_eq!(roots.len(), 1);
        assert!(roots[0].path.ends_with("valid/skills"));
        assert!(antigravity_plugin_skill_sources(&base.path().join("missing")).is_empty());
    }

    #[test]
    fn claude_lists_enabled_plugins_with_their_active_install_and_manifest_name() {
        let base = tempfile::tempdir().unwrap();
        let home = base.path().join("home");
        let cwd = base.path().join("workspace");
        std::fs::create_dir_all(cwd.join(".claude")).unwrap();
        let user_install = base
            .path()
            .join("installs")
            .join("pro@market")
            .join("1.0.0");
        let local_install = base
            .path()
            .join("installs")
            .join("pro@market")
            .join("2.0.0");
        write(
            &user_install.join("skills").join("deploy").join("SKILL.md"),
            "---\nname: deploy\ndescription: Deploys\n---\n",
        );
        write(
            &user_install.join(".claude-plugin").join("plugin.json"),
            r#"{"name":"pro-manifest"}"#,
        );
        write(
            &local_install.join("skills").join("review").join("SKILL.md"),
            "---\nname: review\ndescription: Reviews\n---\n",
        );
        write(
            &local_install.join(".claude-plugin").join("plugin.json"),
            r#"{"name":"pro-manifest"}"#,
        );
        write(
            &home.join(".claude").join("plugins").join("installed_plugins.json"),
            &serde_json::json!({
                "plugins": {
                    "pro@market": [
                        {"scope": "user", "installPath": user_install, "installedAt": "2026-01-01T00:00:00Z"},
                        {"scope": "local", "installPath": local_install, "projectPath": cwd, "installedAt": "2026-02-01T00:00:00Z"}
                    ],
                    "off@market": [{"scope": "user", "installPath": user_install}],
                    "elsewhere@market": [
                        {"scope": "project", "installPath": base.path().join("elsewhere"), "projectPath": base.path().join("other-project")}
                    ]
                }
            })
            .to_string(),
        );
        // Nothing is enabled: no plugin loads.
        assert!(claude_plugin_skill_sources(&home, &cwd).is_empty());

        write(
            &cwd.join(".claude").join("settings.local.json"),
            r#"{"enabledPlugins":{"pro@market":true,"off@market":false,"elsewhere@market":true}}"#,
        );
        let roots = claude_plugin_skill_sources(&home, &cwd);
        assert_eq!(
            roots.len(),
            1,
            "{:?}",
            roots.iter().map(|root| &root.path).collect::<Vec<_>>()
        );
        // The most specific applicable install wins over the older user install.
        assert_eq!(roots[0].path, local_install.join("skills"));
        assert_eq!(roots[0].plugin_name.as_deref(), Some("pro-manifest"));
        // The label names the plugin id; the manifest name only namespaces its skills.
        assert_eq!(roots[0].label, "Claude plugin pro");
        assert_eq!(roots[0].source_kind, SkillSourceKind::Plugin);
        assert_eq!(roots[0].owner.as_deref(), Some("claude-code"));
        assert_eq!(roots[0].providers, vec![SkillProviderTag::ClaudeCode]);
        assert_eq!(
            roots[0].id,
            format!(
                "claude-plugin-{}",
                stable_path_id(&local_install.join("skills"))
            )
        );

        // A user settings file is read before the project's, which overrides it.
        std::fs::remove_file(cwd.join(".claude").join("settings.local.json")).unwrap();
        write(
            &home.join(".claude").join("settings.json"),
            r#"{"enabledPlugins":{"off@market":true}}"#,
        );
        write(
            &cwd.join(".claude").join("settings.json"),
            "// comment
{\"enabledPlugins\":{\"off@market\":false}}",
        );
        let roots = claude_plugin_skill_sources(&home, &cwd);
        assert!(roots.is_empty());

        // Outside the project's folder the local install does not apply.
        write(
            &home.join(".claude").join("settings.json"),
            r#"{"enabledPlugins":{"pro@market":true}}"#,
        );
        let roots = claude_plugin_skill_sources(&home, &base.path().join("somewhere-else"));
        assert_eq!(roots.len(), 1);
        assert_eq!(roots[0].path, user_install.join("skills"));
    }

    #[test]
    fn claude_falls_back_to_the_plugin_id_name() {
        let base = tempfile::tempdir().unwrap();
        let install = base.path().join("installs").join("solo");
        write(
            &install.join("skills").join("x").join("SKILL.md"),
            "---\nname: x\ndescription: d\n---\n",
        );
        let installed = serde_json::json!({
            "version": 2,
            "plugins": {"solo@official": [{"scope": "user", "installPath": install, "lastUpdated": "not a date"}]}
        })
        .to_string();
        let settings = [Some(r#"{"enabledPlugins":{"solo@official":true}}"#)];
        let roots = claude_plugin_skill_roots(Some(&installed), &settings, base.path());
        assert_eq!(roots.len(), 1);
        assert_eq!(roots[0].plugin_name.as_deref(), Some("solo"));
        assert_eq!(roots[0].label, "Claude plugin solo");
        // Nothing enabled, a non-object registry, or a non-array install list.
        assert!(claude_plugin_skill_roots(Some(&installed), &[Some("{}")], base.path()).is_empty());
        assert!(claude_plugin_skill_roots(Some("[]"), &settings, base.path()).is_empty());
        assert!(claude_plugin_skill_roots(Some("{"), &settings, base.path()).is_empty());
        assert!(claude_plugin_skill_roots(None, &settings, base.path()).is_empty());
        assert_eq!(safe_plugin_label(&"é".repeat(100)).chars().count(), 80);
        assert_eq!(safe_plugin_label("\u{1}"), "plugin");
        assert_eq!(stable_path_id(Path::new("/x")).len(), 16);
        assert_eq!(
            claude_plugin_metadata_paths(Path::new("/h"), Path::new("/w")).0,
            PathBuf::from("/h/.claude/plugins/installed_plugins.json")
        );
    }
}
