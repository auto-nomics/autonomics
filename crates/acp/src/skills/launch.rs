//! Launch-time dynamic skill-root injection.
//!
//! ACP has no standard skill delivery, so a harness that can take extra
//! skill folders gets them through its per-process configuration. Port of
//! Orca's `main/acp/launch/acp-skill-roots.ts` (the five loaders and
//! `withOpenCodeSkillsPaths`), of `NativeChatSkillRoot`
//! (`main/native-chat/native-chat-skill-roots.ts`) and of
//! `readOpenCodeInlineConfig` (`main/opencode/opencode-inline-config.ts`).
//! Which harness takes which loader is read off Orca's launch specs
//! (`acp-launch-registry.ts`, `copilot-acp-launch-spec.ts`,
//! `auggie-acp-launch-spec.ts`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::version::has_reached;

/// One skills folder, in the shapes the harnesses take it (Orca
/// `NativeChatSkillRoot`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct SkillRoot {
    /// What the folder is for (a linked project, a plugin).
    pub name: String,
    /// Holds `<skill>/SKILL.md`; Codex and OpenCode take this.
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub skills_root: PathBuf,
    /// A folder whose `skills/` is `skills_root`; Grok and OMP plugin folders
    /// take this.
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub plugin_dir: PathBuf,
    /// Its skills are links, which Grok plugin folders skip.
    #[serde(default)]
    pub links_out: bool,
}

impl SkillRoot {
    /// A linked-project skills folder (Orca `LinkedSkills.root`): a folder of
    /// links to every linked project's admitted skills — `skills/` for
    /// plugin-folder agents and Codex, `.claude/skills` for Claude as an added
    /// directory — whose skills are links, so Grok skips it.
    pub fn linked(name: impl Into<String>, folder: &Path) -> Self {
        Self {
            name: name.into(),
            skills_root: folder.join("skills"),
            plugin_dir: folder.to_path_buf(),
            links_out: true,
        }
    }

    /// A plugin folder (Orca's visuals skill location): its `skills/` holds
    /// the skills and the folder itself is the plugin dir.
    pub fn plugin(name: impl Into<String>, plugin_dir: &Path) -> Self {
        Self {
            name: name.into(),
            skills_root: plugin_dir.join("skills"),
            plugin_dir: plugin_dir.to_path_buf(),
            links_out: false,
        }
    }
}

/// The harnesses that load extra skill roots, and how (Orca's `skillRoots`
/// launch-spec field).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub enum SkillRootsLoader {
    /// Grok: `--plugin-dir <pluginDir>`.
    Grok,
    /// OMP: `--plugin-dir <pluginDir>`.
    Omp,
    /// OpenCode 2.x: `skills.paths` in `OPENCODE_CONFIG_CONTENT`.
    OpenCode,
    /// Copilot: `COPILOT_SKILLS_DIRS`.
    Copilot,
    /// Auggie: `--skill <skillsRoot>`.
    Auggie,
}

/// Which skill-root loader a harness preset takes; `None` for a harness that
/// loads none (it reaches the roots only through its instructions).
pub fn skill_roots_loader_for(preset: &str) -> Option<SkillRootsLoader> {
    match preset {
        "grok" => Some(SkillRootsLoader::Grok),
        "opencode" | "opencode2" => Some(SkillRootsLoader::OpenCode),
        "omp" => Some(SkillRootsLoader::Omp),
        "copilot" => Some(SkillRootsLoader::Copilot),
        "aug" => Some(SkillRootsLoader::Auggie),
        _ => None,
    }
}

/// What a loader made of the roots (Orca `AcpSkillRootsLaunch`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct SkillRootsLaunch {
    /// The roots the harness loads; the rest reach it only through its
    /// instructions.
    pub loaded: Vec<SkillRoot>,
    /// The plugin dirs to pass, each as `--plugin-dir <dir>`: Grok takes them
    /// between `agent` and `stdio`, OMP right after `acp`.
    #[cfg_attr(feature = "schema", schema(value_type = Vec<String>))]
    pub plugin_dirs: Vec<PathBuf>,
    /// After the harness's own arguments (Auggie's `--skill <skillsRoot>`
    /// pairs, after `--acp`).
    pub args: Vec<String>,
    /// Environment to add to the launch.
    pub env: BTreeMap<String, String>,
}

// Unknown flags stop Grok; 1.0.44 is the oldest verified plugin-dir release.
pub const GROK_PLUGIN_DIR_FIRST_VERSION: &str = "1.0.44";

// OpenCode 1.x replaces user skill paths; 2.x merges inline paths with configured lists.
pub const OPENCODE_MERGED_SKILL_PATHS_FIRST_VERSION: &str = "2.0.14";

/// OMP 18.1.5–18.1.8 accept plugin-dir but skip its skills by default, so they
/// load none (Orca `OMP_PLUGIN_SKILLS_SKIPPED`).
pub const OMP_PLUGIN_SKILLS_SKIPPED_FIRST: &str = "18.1.5";
pub const OMP_PLUGIN_SKILLS_SKIPPED_AFTER: &str = "18.1.9";

fn plugin_dirs_launch(roots: Vec<SkillRoot>) -> Option<SkillRootsLaunch> {
    if roots.is_empty() {
        return None;
    }
    let plugin_dirs = roots.iter().map(|root| root.plugin_dir.clone()).collect();
    Some(SkillRootsLaunch {
        loaded: roots,
        plugin_dirs,
        args: Vec::new(),
        env: BTreeMap::new(),
    })
}

/// Load `roots` into a harness the way `loader` takes them (Orca's
/// `loadGrokSkillRoots`, `loadOmpSkillRoots`, `loadOpenCodeSkillRoots`,
/// `loadCopilotSkillRoots`, `loadAuggieSkillRoots`). `version` is the installed
/// CLI's version; `env` is the environment the child will see.
///
/// `None`: the harness loads none of the roots (they then reach it only
/// through its instructions).
pub fn load_skill_roots(
    loader: SkillRootsLoader,
    roots: &[SkillRoot],
    version: Option<&str>,
    env: &BTreeMap<String, String>,
) -> Option<SkillRootsLaunch> {
    match loader {
        // Grok 1.0.77 plugin folders skip linked skills (entries or the whole skills/), so those are listed instead.
        SkillRootsLoader::Grok => version
            .filter(|version| has_reached(version, GROK_PLUGIN_DIR_FIRST_VERSION))
            .and_then(|_| {
                plugin_dirs_launch(
                    roots
                        .iter()
                        .filter(|root| !root.links_out)
                        .cloned()
                        .collect(),
                )
            }),
        SkillRootsLoader::Omp => {
            let skills_skipped = version.is_some_and(|version| {
                has_reached(version, OMP_PLUGIN_SKILLS_SKIPPED_FIRST)
                    && !has_reached(version, OMP_PLUGIN_SKILLS_SKIPPED_AFTER)
            });
            if skills_skipped {
                return None;
            }
            plugin_dirs_launch(roots.to_vec())
        }
        SkillRootsLoader::OpenCode => {
            if roots.is_empty()
                || !version.is_some_and(|version| {
                    has_reached(version, OPENCODE_MERGED_SKILL_PATHS_FIRST_VERSION)
                })
            {
                return None;
            }
            let skills_roots: Vec<PathBuf> =
                roots.iter().map(|root| root.skills_root.clone()).collect();
            let content = with_opencode_skills_paths(
                env.get("OPENCODE_CONFIG_CONTENT").map(String::as_str),
                &skills_roots,
            )?;
            Some(SkillRootsLaunch {
                loaded: roots.to_vec(),
                plugin_dirs: Vec::new(),
                args: Vec::new(),
                env: BTreeMap::from([("OPENCODE_CONFIG_CONTENT".to_string(), content)]),
            })
        }
        // Copilot adds these to its own skill folders and follows linked skills; the list is comma-separated.
        SkillRootsLoader::Copilot => {
            let loaded: Vec<SkillRoot> = roots
                .iter()
                .filter(|root| !root.skills_root.to_string_lossy().contains(','))
                .cloned()
                .collect();
            if loaded.is_empty() {
                return None;
            }
            let dirs = loaded
                .iter()
                .map(|root| root.skills_root.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join(",");
            let inherited = env
                .get("COPILOT_SKILLS_DIRS")
                .map(|value| value.trim())
                .filter(|value| !value.is_empty());
            let value = match inherited {
                Some(inherited) => format!("{inherited},{dirs}"),
                None => dirs,
            };
            Some(SkillRootsLaunch {
                loaded,
                plugin_dirs: Vec::new(),
                args: Vec::new(),
                env: BTreeMap::from([("COPILOT_SKILLS_DIRS".to_string(), value)]),
            })
        }
        // Auggie, like Pi, loads each skills folder `--skill` names, following linked skills.
        SkillRootsLoader::Auggie => {
            if roots.is_empty() {
                return None;
            }
            let args = roots
                .iter()
                .flat_map(|root| {
                    [
                        "--skill".to_string(),
                        root.skills_root.to_string_lossy().into_owned(),
                    ]
                })
                .collect();
            Some(SkillRootsLaunch {
                loaded: roots.to_vec(),
                plugin_dirs: Vec::new(),
                args,
                env: BTreeMap::new(),
            })
        }
    }
}

/// The plain-JSON object in `OPENCODE_CONFIG_CONTENT`; `None` for JSONC,
/// malformed or non-object content, which a rewrite would lose. Empty content
/// is an empty config (Orca `readOpenCodeInlineConfig`).
///
/// The parse is strict JSON on purpose: Orca refuses to extend content it
/// could not write back byte-for-byte, so [`crate::jsonc::parse_jsonc`] is
/// not used here.
pub fn read_opencode_inline_config(content: Option<&str>) -> Option<Map<String, Value>> {
    let parsed: Value = match content {
        Some(text) if !text.trim().is_empty() => serde_json::from_str(text).ok()?,
        _ => Value::Object(Map::new()),
    };
    match parsed {
        Value::Object(map) => Some(map),
        _ => None,
    }
}

/// Extend the inline `skills` paths with `skills_roots`, only when the
/// existing configuration can be preserved (Orca `withOpenCodeSkillsPaths`).
///
/// OpenCode takes three `skills` shapes: a bare path/URL list (2.x), no
/// `skills` key at all, or an object whose `paths` is a list — each is
/// extended and the rest of the object kept. Any other `skills` value answers
/// `None`, as does content that is not a plain JSON object.
pub fn with_opencode_skills_paths(
    existing_config_content: Option<&str>,
    skills_roots: &[PathBuf],
) -> Option<String> {
    let mut config = read_opencode_inline_config(existing_config_content)?;
    let skills = config.get("skills").cloned();
    let extended = match skills {
        // OpenCode 2.x also accepts a bare path/URL list.
        Some(Value::Array(items)) => {
            let mut items = items;
            items.extend(
                skills_roots
                    .iter()
                    .map(|root| Value::String(root.to_string_lossy().into_owned())),
            );
            Value::Array(items)
        }
        None => Value::Object(
            [(
                "paths".to_string(),
                Value::Array(
                    skills_roots
                        .iter()
                        .map(|root| Value::String(root.to_string_lossy().into_owned()))
                        .collect(),
                ),
            )]
            .into_iter()
            .collect(),
        ),
        Some(Value::Object(skills)) => {
            let paths = match skills.get("paths") {
                Some(Value::Array(paths)) => paths.clone(),
                None => Vec::new(),
                Some(_) => return None,
            };
            let mut paths = paths;
            paths.extend(
                skills_roots
                    .iter()
                    .map(|root| Value::String(root.to_string_lossy().into_owned())),
            );
            let mut skills = skills;
            skills.insert("paths".to_string(), Value::Array(paths));
            Value::Object(skills)
        }
        Some(_) => return None,
    };
    config.insert("skills".to_string(), extended);
    serde_json::to_string(&Value::Object(config)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn root(name: &str, folder: &str, links_out: bool) -> SkillRoot {
        SkillRoot {
            name: name.into(),
            skills_root: PathBuf::from(format!("{folder}/skills")),
            plugin_dir: PathBuf::from(folder),
            links_out,
        }
    }

    fn env(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect()
    }

    fn sorted(value: &str) -> Value {
        serde_json::from_str(value).unwrap()
    }

    #[test]
    fn loaders_map_to_their_presets() {
        assert_eq!(skill_roots_loader_for("grok"), Some(SkillRootsLoader::Grok));
        assert_eq!(
            skill_roots_loader_for("opencode"),
            Some(SkillRootsLoader::OpenCode)
        );
        assert_eq!(
            skill_roots_loader_for("opencode2"),
            Some(SkillRootsLoader::OpenCode)
        );
        assert_eq!(skill_roots_loader_for("omp"), Some(SkillRootsLoader::Omp));
        assert_eq!(
            skill_roots_loader_for("copilot"),
            Some(SkillRootsLoader::Copilot)
        );
        assert_eq!(
            skill_roots_loader_for("aug"),
            Some(SkillRootsLoader::Auggie)
        );
        for preset in [
            "claude-code",
            "codex",
            "gemini",
            "cursor",
            "antigravity",
            "dsh",
            "kimi",
            "qwen-code",
            "kiro",
            "droid",
            "devin",
            "cline",
            "goose",
            "hermes",
            "pi",
            "amp",
            "kilo",
            "mimo-code",
            "codebuddy",
            "qoder",
            "qoder-cn",
            "mistral-vibe",
            "muse",
            "minimax-code",
            "autohand",
            "command-code",
            "openclaw",
            "ante",
            "junie",
            "glm-acp-agent",
        ] {
            assert_eq!(skill_roots_loader_for(preset), None, "{preset}");
        }
        let linked = SkillRoot::linked("team-repo", Path::new("/bot/linked"));
        assert_eq!(linked, root("team-repo", "/bot/linked", true));
        assert_eq!(
            SkillRoot::plugin("visuals", Path::new("/opt/plugin")),
            SkillRoot {
                name: "visuals".into(),
                skills_root: PathBuf::from("/opt/plugin/skills"),
                plugin_dir: PathBuf::from("/opt/plugin"),
                links_out: false,
            }
        );
    }

    #[test]
    fn grok_takes_plugin_dirs_only_from_the_first_release_and_skips_links_out() {
        let roots = vec![
            root("visuals", "/opt/visuals", false),
            root("team-repo", "/bot/linked", true),
        ];
        let empty = BTreeMap::new();
        // Unknown or too old a version: Grok would stop on the unknown flag.
        assert_eq!(
            load_skill_roots(SkillRootsLoader::Grok, &roots, None, &empty),
            None
        );
        assert_eq!(
            load_skill_roots(SkillRootsLoader::Grok, &roots, Some("1.0.43"), &empty),
            None
        );
        // 1.0.77 plugin folders skip linked skills, so those are left out.
        let launch =
            load_skill_roots(SkillRootsLoader::Grok, &roots, Some("1.0.92"), &empty).unwrap();
        assert_eq!(launch.loaded, vec![root("visuals", "/opt/visuals", false)]);
        assert_eq!(launch.plugin_dirs, vec![PathBuf::from("/opt/visuals")]);
        assert!(launch.args.is_empty());
        assert!(launch.env.is_empty());
        // Exactly the first verified release loads.
        assert!(load_skill_roots(SkillRootsLoader::Grok, &roots, Some("1.0.44"), &empty).is_some());
        // Only linked roots: nothing to load.
        let linked_only = vec![root("team-repo", "/bot/linked", true)];
        assert_eq!(
            load_skill_roots(SkillRootsLoader::Grok, &linked_only, Some("1.0.92"), &empty),
            None
        );
        // An unlinked folder is loaded as a plugin dir, whatever its name.
        let own = vec![root("own-skills", "/roots/own", false)];
        let launch =
            load_skill_roots(SkillRootsLoader::Grok, &own, Some("1.0.76"), &empty).unwrap();
        assert_eq!(launch.plugin_dirs, vec![PathBuf::from("/roots/own")]);
        assert_eq!(
            load_skill_roots(SkillRootsLoader::Grok, &[], Some("1.0.92"), &empty),
            None
        );
    }

    #[test]
    fn omp_loads_plugin_dirs_except_in_the_window_that_skips_their_skills() {
        let roots = vec![
            root("visuals", "/opt/visuals", false),
            root("team-repo", "/bot/linked", true),
        ];
        let empty = BTreeMap::new();
        // OMP loads with an unknown version too, links or not.
        let launch = load_skill_roots(SkillRootsLoader::Omp, &roots, None, &empty).unwrap();
        assert_eq!(
            launch.plugin_dirs,
            vec![PathBuf::from("/opt/visuals"), PathBuf::from("/bot/linked")]
        );
        assert_eq!(launch.loaded, roots);
        for version in ["18.1.4", "18.1.9", "18.2.0", "17.0.5"] {
            assert!(
                load_skill_roots(SkillRootsLoader::Omp, &roots, Some(version), &empty).is_some(),
                "{version}"
            );
        }
        for version in ["18.1.5", "18.1.6", "18.1.8"] {
            assert_eq!(
                load_skill_roots(SkillRootsLoader::Omp, &roots, Some(version), &empty),
                None,
                "{version} accepts plugin-dir but skips its skills"
            );
        }
        assert_eq!(
            load_skill_roots(SkillRootsLoader::Omp, &[], Some("18.2.0"), &empty),
            None
        );
    }

    #[test]
    fn opencode_extends_each_skills_shape_and_refuses_what_it_cannot_keep() {
        let empty = BTreeMap::new();
        let roots = vec![root("team-repo", "/bot/linked", true)];
        // 1.x replaces user skill paths, so nothing is loaded before 2.0.14.
        assert_eq!(
            load_skill_roots(SkillRootsLoader::OpenCode, &roots, None, &empty),
            None
        );
        assert_eq!(
            load_skill_roots(SkillRootsLoader::OpenCode, &roots, Some("2.0.13"), &empty),
            None
        );
        assert_eq!(
            load_skill_roots(SkillRootsLoader::OpenCode, &[], Some("2.0.14"), &empty),
            None
        );
        let config = env(&[("OPENCODE_CONFIG_CONTENT", r#"{"model":"x"}"#)]);
        let launch =
            load_skill_roots(SkillRootsLoader::OpenCode, &roots, Some("2.0.14"), &config).unwrap();
        assert_eq!(launch.loaded, roots);
        assert!(launch.plugin_dirs.is_empty());
        assert_eq!(
            sorted(&launch.env["OPENCODE_CONFIG_CONTENT"]),
            json!({"model": "x", "skills": {"paths": ["/bot/linked/skills"]}})
        );
        // Content that cannot be preserved leaves the roots to the instructions.
        let jsonc = env(&[(
            "OPENCODE_CONFIG_CONTENT",
            "{ // comment\n \"model\": \"x\" }",
        )]);
        assert_eq!(
            load_skill_roots(SkillRootsLoader::OpenCode, &roots, Some("2.0.14"), &jsonc),
            None
        );

        let paths = vec![PathBuf::from("/a"), PathBuf::from("/b")];
        // No `skills` key: a paths object is added.
        assert_eq!(
            with_opencode_skills_paths(Some(r#"{"instructions":["AGENTS.md"]}"#), &paths)
                .map(|content| sorted(&content))
                .unwrap(),
            json!({"instructions": ["AGENTS.md"], "skills": {"paths": ["/a", "/b"]}})
        );
        assert_eq!(
            with_opencode_skills_paths(None, &paths)
                .map(|content| sorted(&content))
                .unwrap(),
            json!({"skills": {"paths": ["/a", "/b"]}})
        );
        assert_eq!(
            with_opencode_skills_paths(Some("  \n"), &paths)
                .map(|content| sorted(&content))
                .unwrap(),
            json!({"skills": {"paths": ["/a", "/b"]}})
        );
        // A bare list (2.x): appended.
        assert_eq!(
            with_opencode_skills_paths(Some(r#"{"skills":["/keep","https://x/skills"]}"#), &paths)
                .map(|content| sorted(&content))
                .unwrap(),
            json!({"skills": ["/keep", "https://x/skills", "/a", "/b"]})
        );
        // An object: its paths are extended and its other keys kept.
        assert_eq!(
            with_opencode_skills_paths(
                Some(r#"{"skills":{"paths":["/keep"],"urls":["https://u"]}}"#),
                &paths
            )
            .map(|content| sorted(&content))
            .unwrap(),
            json!({"skills": {"paths": ["/keep", "/a", "/b"], "urls": ["https://u"]}})
        );
        assert_eq!(
            with_opencode_skills_paths(Some(r#"{"skills":{"urls":[]}}"#), &paths)
                .map(|content| sorted(&content))
                .unwrap(),
            json!({"skills": {"urls": [], "paths": ["/a", "/b"]}})
        );
        // Values a rewrite would lose.
        for content in [
            r#"{"skills":"x"}"#,
            r#"{"skills":3}"#,
            r#"{"skills":null}"#,
            r#"{"skills":true}"#,
            r#"{"skills":{"paths":"x"}}"#,
            r#"{"skills":{"paths":null}}"#,
            "{broken",
            "[1, 2]",
            "null",
            "\"text\"",
            "{ // c\n }",
        ] {
            assert_eq!(
                with_opencode_skills_paths(Some(content), &paths),
                None,
                "{content}"
            );
        }
        // Existing content is kept verbatim where JSON allows (numbers, nesting).
        assert_eq!(
            with_opencode_skills_paths(Some(r#"{"a":{"b":[1,2.5,null]},"skills":[]}"#), &paths)
                .map(|content| sorted(&content))
                .unwrap(),
            json!({"a": {"b": [1, 2.5, null]}, "skills": ["/a", "/b"]})
        );
        // Compact JSON, as OpenCode's environment variable expects.
        let written = with_opencode_skills_paths(Some(r#"{"z":1}"#), &paths).unwrap();
        assert!(!written.contains(": "), "{written}");
        assert!(!written.contains(", "), "{written}");
    }

    #[test]
    fn copilot_takes_a_comma_list_and_skips_roots_with_a_comma() {
        let roots = vec![
            root("a", "/roots/a", true),
            root("comma", "/roots/with,comma", true),
            root("b", "/roots/b", false),
        ];
        let launch = load_skill_roots(
            SkillRootsLoader::Copilot,
            &roots,
            None,
            &env(&[("COPILOT_SKILLS_DIRS", "  /inherited/x  ")]),
        )
        .unwrap();
        assert_eq!(
            launch.loaded,
            vec![root("a", "/roots/a", true), root("b", "/roots/b", false)]
        );
        assert!(launch.plugin_dirs.is_empty());
        assert_eq!(
            launch.env["COPILOT_SKILLS_DIRS"],
            "/inherited/x,/roots/a/skills,/roots/b/skills"
        );
        // An inherited list is kept ahead of the new roots; none means the list alone.
        let launch = load_skill_roots(
            SkillRootsLoader::Copilot,
            &roots,
            Some("1.0.88"),
            &BTreeMap::new(),
        )
        .unwrap();
        assert_eq!(
            launch.env["COPILOT_SKILLS_DIRS"],
            "/roots/a/skills,/roots/b/skills"
        );
        let blank = env(&[("COPILOT_SKILLS_DIRS", "   ")]);
        let launch = load_skill_roots(SkillRootsLoader::Copilot, &roots, None, &blank).unwrap();
        assert_eq!(
            launch.env["COPILOT_SKILLS_DIRS"],
            "/roots/a/skills,/roots/b/skills"
        );
        // Only roots with a comma: nothing can be passed.
        let commas = vec![root("comma", "/roots/with,comma", true)];
        assert_eq!(
            load_skill_roots(SkillRootsLoader::Copilot, &commas, None, &BTreeMap::new()),
            None
        );
        assert_eq!(
            load_skill_roots(SkillRootsLoader::Copilot, &[], None, &BTreeMap::new()),
            None
        );
    }

    #[test]
    fn auggie_takes_each_folder_as_a_skill_flag() {
        let roots = vec![root("a", "/roots/a", true), root("b", "/roots/b", false)];
        let launch = load_skill_roots(
            SkillRootsLoader::Auggie,
            &roots,
            Some("1.2.0"),
            &BTreeMap::new(),
        )
        .unwrap();
        assert_eq!(launch.loaded, roots);
        assert!(launch.plugin_dirs.is_empty());
        assert!(launch.env.is_empty());
        assert_eq!(
            launch.args,
            vec!["--skill", "/roots/a/skills", "--skill", "/roots/b/skills"]
        );
        assert_eq!(
            load_skill_roots(SkillRootsLoader::Auggie, &[], None, &BTreeMap::new()),
            None
        );
    }
}
