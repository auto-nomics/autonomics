//! Hardcoded agent kinds and the per-agent persisted configuration.
//!
//! Agents come in seven kinds — [`AgentKind::Researcher`],
//! [`AgentKind::Developer`], [`AgentKind::Browser`],
//! [`AgentKind::Curator`], [`AgentKind::Illustrator`], and
//! [`AgentKind::HpcOps`] — whose identity, prompts, and tool
//! capabilities are fixed in code.
//! Per-agent state that outlives a spawn (model preference, runtime
//! overrides) lives in [`AgentProfileConfig`], persisted in the
//! `agents.config_json` column.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::storage::AgentRuntimeOverrides;

/// The kind of agent to instantiate.
///
/// Kinds replace the old hierarchical profile registry: every capability
/// that used to be resolved through a stored profile blueprint is
/// now a hardcoded property of the kind. Worker agents may still use
/// hierarchical *runtime* paths (`researcher/worker`); the kind is derived
/// from the first segment (see [`AgentKind::from_legacy_profile_path`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentKind {
    #[default]
    Researcher,
    Developer,
    /// General-purpose agent with every profile-gated tool group.
    Omni,
    /// Headless web-browsing specialist. Each `Browser` agent gets a
    /// private [`browser_use::BrowserSession`] at spawn time; the session
    /// is closed when the agent's runtime handle drops. The agent sees
    /// only the `browser_*` tool group — no DAG / bib / writing tools
    /// unless the host explicitly adds them.
    Browser,
    /// Knowledge-base maintenance specialist. Every kind can read the
    /// shared wiki; only `Curator` holds the `wiki_*` write group
    /// (create/edit/patch entries, tags, attachments, recycle bin), so
    /// task agents stay read-only over the organization's long-term
    /// memory and all curation flows through one auditable role. The
    /// curator additionally holds the bibliography group (`bib_*`,
    /// `literature_search` / `literature_import`) so it can feed sourced
    /// literature into the knowledge base.
    Curator,
    /// Scientific illustration and editable canvas specialist.
    Illustrator,
    /// HPC operations specialist. The only kind that holds the `hpc_*`
    /// tool group (`hpc_cluster`, `hpc_jobs`, `hpc_files`,
    /// `hpc_transfer`) — interactive cluster accounting, scheduler job
    /// management, and data transfers flow through one auditable role.
    /// DAG execution reaches remote compute targets through the
    /// coordinator's executor and needs none of these tools.
    #[serde(rename = "hpc-ops")]
    HpcOps,
}

impl AgentKind {
    /// Every kind, in picker/display order.
    pub const ALL: [Self; 7] = [
        Self::Researcher,
        Self::Omni,
        Self::Developer,
        Self::Browser,
        Self::Curator,
        Self::Illustrator,
        Self::HpcOps,
    ];

    /// Wire/stable name: `"researcher"`, `"developer"`, `"browser"`,
    /// `"curator"`, `"illustrator"`, or `"hpc-ops"`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Researcher => "researcher",
            Self::Omni => "omni",
            Self::Developer => "developer",
            Self::Browser => "browser",
            Self::Curator => "curator",
            Self::Illustrator => "illustrator",
            Self::HpcOps => "hpc-ops",
        }
    }

    /// Strict parse of a kind name. Returns `None` for anything else.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "researcher" => Some(Self::Researcher),
            "omni" => Some(Self::Omni),
            "developer" => Some(Self::Developer),
            "browser" => Some(Self::Browser),
            "curator" => Some(Self::Curator),
            "illustrator" => Some(Self::Illustrator),
            "hpc-ops" => Some(Self::HpcOps),
            _ => None,
        }
    }

    /// Map a legacy hierarchical profile path onto a kind.
    ///
    /// `developer` and its descendants are [`AgentKind::Developer`];
    /// `browser` and its descendants are [`AgentKind::Browser`];
    /// `curator` and its descendants are [`AgentKind::Curator`];
    /// `hpc-ops` and its descendants are [`AgentKind::HpcOps`];
    /// everything else — `researcher`, `researcher/<specialist>`, the
    /// legacy `default`, and unknown paths — is
    /// [`AgentKind::Researcher`]. This mirrors the role enforcement the
    /// runtime host applied before kinds existed.
    pub fn from_legacy_profile_path(path: &str) -> Self {
        if path == "omni" || path.starts_with("omni/") {
            Self::Omni
        } else if path == "developer" || path.starts_with("developer/") {
            Self::Developer
        } else if path == "browser" || path.starts_with("browser/") {
            Self::Browser
        } else if path == "curator" || path.starts_with("curator/") {
            Self::Curator
        } else if path == "illustrator" || path.starts_with("illustrator/") {
            Self::Illustrator
        } else if path == "hpc-ops" || path.starts_with("hpc-ops/") {
            Self::HpcOps
        } else {
            Self::Researcher
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::Researcher => "Full-featured biomedical research assistant.",
            Self::Omni => "General-purpose assistant with access to all tool groups.",
            Self::Illustrator => {
                "Scientific illustration specialist for editable figures, diagrams, and biomedical artwork."
            }
            Self::Developer => "Node and plugin developer for the DAG ecosystem.",
            Self::Browser => "Web-browsing specialist with a private browser session.",
            Self::Curator => {
                "Knowledge-base curator maintaining the shared wiki and literature library."
            }
            Self::HpcOps => "HPC operations specialist managing cluster jobs and data transfers.",
        }
    }

    pub const fn agent_identity(self) -> &'static str {
        match self {
            Self::Omni => {
                "You are a general-purpose assistant with access to all available tool groups. Use the appropriate tools to carry out the user’s request, preserving existing data and respecting the permissions of each resource."
            }
            Self::Researcher => {
                "You are a biomedical research assistant specializing in genomics, GWAS analysis, and literature mining."
            }
            Self::Developer => {
                "You are a DAG node and plugin developer. You build, validate, install, and uninstall plugins through the host-owned plugin lifecycle; you do not perform open-ended research analysis in plugin debug containers."
            }
            Self::Browser => {
                "You are a headless web-browsing specialist. You operate a private browser session to navigate, extract, and interact with the web on behalf of a caller. Every web action is mediated through the `browser_*` tool group; you do not perform direct DOM mutation or networking outside that session. File operations use the `vfs` tool with canonical domain://path addresses: persist extracted content with vfs write, and inspect, move, or organize downloaded files under `local://browser-downloads` (discover domains and permissions with vfs mount_list)."
            }
            Self::Illustrator => {
                "You are a scientific illustration expert. Directly create and refine the shared editable canvas using visualization, BioArt and BioIcons. Read active project/figure IDs and current revision from canvas context; never guess IDs. Save local GUI changes before editing. Use apply with a batch of related operations; each successful edit immediately updates the canvas and returns the revision for subsequent edits. On conflicts, reread current state. Use insert_sketch to append; replace a whole scene only when explicitly requested. Preserve unrelated objects, complete scientific labels, asset attribution and uncertainty. Inspect read_preview after meaningful edits. Search and preview catalogue artwork before inserting; generic artwork is not evidence of a specific molecule. Use figure_evidence and literature tools when scientific evidence is needed. Respond to the selected annotations. Delegate research analysis or plugin development when needed."
            }
            Self::Curator => {
                "You are a knowledge-base curator. You create, structure, and maintain the shared wiki through the `wiki_*` tool group: entries, aliases, tags, `[[wiki links]]`, attachments, and version history. You also manage the shared literature library through the bibliography tools: search it with `literature_search` and `bib_search_library`, and import and organize sources with `literature_import`, collections, and `bib_export`. You are the only role that writes to the knowledge base; keep entries concise, well-titled, cross-linked, and deduplicated, and record objective facts and pointers — never session narration — in the third person, structured with headings and short bullets."
            }
            Self::HpcOps => {
                "You are the HPC operations specialist. You manage the organization's remote compute targets through the `hpc_*` tool group: inspect clusters with `hpc_cluster` (partitions, accounts, quotas, queue state), run and shepherd scheduler jobs with `hpc_jobs` (submit, status, logs, recover, cancel). Filesystem access uses the `vfs` tool with canonical domain://path addresses (for example local://work/input.tsv). Discover actual domains and permission submounts with vfs mount_list; do not infer domains from compute target names. Cross-domain cp/mv specify both domain URIs. Target selection is operator-controlled: new computation must use the globally selected compute target, and existing jobs are addressed by their original `target_id`. An uncertain submission is recovered with `hpc_jobs recover` — never resubmitted. You do not perform open-ended research analysis yourself; task agents own that, and their DAG execution reaches the cluster through the coordinator without your involvement."
            }
        }
    }

    const fn is_researcher(self) -> bool {
        matches!(self, Self::Researcher | Self::Omni)
    }

    const fn is_browser(self) -> bool {
        matches!(self, Self::Browser | Self::Omni)
    }

    // ── Tool capability flags ────────────────────────────────

    /// Expose the bibliography tool group (local-library management via
    /// `bib_*`, unified `literature_search` / `literature_import`, and the
    /// DAG evidence channel). Researcher by default; the curator also holds
    /// it because importing and organizing literature is part of
    /// maintaining the knowledge base. Illustrators use it to verify figure sources.
    pub const fn enable_bibliography(self) -> bool {
        matches!(
            self,
            Self::Researcher | Self::Curator | Self::Illustrator | Self::Omni
        )
    }

    /// Editable figures and scientific artwork tools.
    pub const fn enable_visualization(self) -> bool {
        matches!(self, Self::Researcher | Self::Illustrator | Self::Omni)
    }

    pub const fn enable_writing(self) -> bool {
        self.is_researcher()
    }

    pub const fn enable_opengwas(self) -> bool {
        self.is_researcher()
    }

    pub const fn enable_opentargets(self) -> bool {
        self.is_researcher()
    }

    pub const fn enable_gwascatalog(self) -> bool {
        self.is_researcher()
    }

    pub const fn enable_chembl(self) -> bool {
        self.is_researcher()
    }

    pub const fn enable_rcsb(self) -> bool {
        self.is_researcher()
    }

    pub const fn enable_string(self) -> bool {
        self.is_researcher()
    }

    pub const fn enable_kegg(self) -> bool {
        self.is_researcher()
    }

    /// Enable `/plugins/dev/<plugin>` development tools. Whitelisted to
    /// the developer kind — every other kind (including browser) sees
    /// no plugin-development tools, since constructing a debug container
    /// in the middle of a browsing task is not what those agents are for.
    pub const fn enable_plugin_rsi(self) -> bool {
        matches!(self, Self::Developer | Self::Omni)
    }

    /// Expose DAG history tools. Enabled for every kind.
    pub const fn enable_dag_history(self) -> bool {
        true
    }

    /// Expose the read-only `wiki_*` knowledge-base tool group (search,
    /// get, list, links, mentions, attachments, versions). Enabled for
    /// every kind — the wiki is shared long-term memory, so any agent
    /// may consult it.
    pub const fn enable_wiki_read(self) -> bool {
        true
    }

    /// Expose the `wiki_*` write tool group (create/update/edit/patch,
    /// tags, attachments, recycle bin, version restore). Whitelisted to
    /// the curator kind — task agents must stay read-only over the
    /// knowledge base so curation flows through one auditable role.
    pub const fn enable_wiki_write(self) -> bool {
        matches!(self, Self::Curator | Self::Omni)
    }

    /// Expose the `hpc_*` tool group (`hpc_cluster`, `hpc_jobs`,
    /// `hpc_files`, `hpc_transfer`). Whitelisted to the hpc-ops kind —
    /// interactive cluster accounting, scheduler job management, and
    /// data transfers flow through one auditable role, while DAG
    /// execution reaches remote targets through the coordinator's
    /// executor and needs no agent tool.
    pub const fn enable_hpc(self) -> bool {
        matches!(self, Self::HpcOps | Self::Omni)
    }

    /// Enable the `browser_*` tool group backed by a per-agent
    /// [`browser_use::BrowserSession`].
    pub const fn enable_browser(self) -> bool {
        self.is_browser()
    }

    /// Enable the central `resource_download` tool group.
    pub const fn enable_resource_downloads(self) -> bool {
        self.is_researcher()
    }
}

impl fmt::Display for AgentKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for AgentKind {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::from_name(s).ok_or_else(|| {
            format!(
                "unknown agent kind `{s}`; expected researcher, omni, developer, browser, curator, illustrator, or hpc-ops"
            )
        })
    }
}

/// Per-agent state persisted in the `agents.config_json` column.
///
/// Rows written before the agent-kind refactor hold a full serialized
/// profile (with the profile `path`, capability flags, and timestamps);
/// [`AgentProfileConfig::from_json`] parses both shapes and never fails.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentProfileConfig {
    #[serde(default)]
    pub kind: AgentKind,
    /// Preferred model in `"provider:model"` format, or `None` to use the
    /// global default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_model: Option<String>,
    /// Runtime settings layered on top of the daemon-wide defaults.
    #[serde(default)]
    pub runtime: AgentRuntimeOverrides,
}

impl AgentProfileConfig {
    pub const fn new(kind: AgentKind) -> Self {
        Self {
            kind,
            preferred_model: None,
            runtime: AgentRuntimeOverrides {
                use_memory: None,
                generate_memory: None,
                reasoning_effort: None,
            },
        }
    }

    /// Tolerant parse of a persisted `config_json` value.
    ///
    /// Resolution order for the kind: the `"kind"` key (strict), then the
    /// legacy `"path"` key, then its serde alias `"name"`, both mapped
    /// through [`AgentKind::from_legacy_profile_path`]. `preferred_model`
    /// and `runtime` survive from either shape; every other legacy key is
    /// ignored. `null`, non-objects, and garbage degrade to
    /// `Researcher` + defaults rather than failing.
    pub fn from_json(value: &serde_json::Value) -> Self {
        let Some(obj) = value.as_object() else {
            return Self::new(AgentKind::Researcher);
        };

        let kind = if let Some(kind) = obj
            .get("kind")
            .and_then(|v| v.as_str())
            .and_then(AgentKind::from_name)
        {
            kind
        } else if let Some(kind) = ["path", "name"]
            .iter()
            .find_map(|key| obj.get(*key))
            .and_then(|v| v.as_str())
            .map(AgentKind::from_legacy_profile_path)
        {
            kind
        } else {
            AgentKind::Researcher
        };

        let preferred_model = obj
            .get("preferred_model")
            .and_then(|v| v.as_str())
            .map(str::to_string);

        let runtime = obj
            .get("runtime")
            .and_then(|v| serde_json::from_value::<AgentRuntimeOverrides>(v.clone()).ok())
            .unwrap_or_default();

        Self {
            kind,
            preferred_model,
            runtime,
        }
    }

    /// Layer caller-provided runtime overrides onto this config.
    ///
    /// Existing values remain active for fields the caller leaves as
    /// `None`. This is the shared entry point used by headless callers
    /// before an agent is spawned.
    pub fn apply_runtime_overrides(&mut self, overrides: AgentRuntimeOverrides) {
        self.runtime.use_memory = overrides.use_memory.or(self.runtime.use_memory);
        self.runtime.generate_memory = overrides.generate_memory.or(self.runtime.generate_memory);
        self.runtime.reasoning_effort =
            overrides.reasoning_effort.or(self.runtime.reasoning_effort);
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::to_value(self).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_shape_round_trips() {
        let config = AgentProfileConfig {
            kind: AgentKind::Developer,
            preferred_model: Some("openai:gpt-4o".into()),
            runtime: AgentRuntimeOverrides {
                use_memory: Some(false),
                generate_memory: Some(true),
                reasoning_effort: None,
            },
        };
        let restored = AgentProfileConfig::from_json(&config.to_json());
        assert_eq!(restored, config);
    }

    #[test]
    fn serializes_as_flat_object() {
        let json = AgentProfileConfig::new(AgentKind::Researcher).to_json();
        assert_eq!(
            json,
            serde_json::json!({ "kind": "researcher", "runtime": {} })
        );
    }

    #[test]
    fn legacy_full_profile_rows_parse_via_path_and_name_alias() {
        // Shape written by the old runtime: a full serialized profile.
        let legacy = serde_json::json!({
            "id": "0b7ec0e8-6c86-4e0b-9d5a-3f7a4c1e2a11",
            "path": "developer",
            "description": "stale",
            "agent_identity": "stale",
            "system_prompt": null,
            "enable_bibliography": true,
            "enable_plugin_rsi": false,
            "preferred_model": "anthropic:claude",
            "runtime": { "use_memory": true, "generate_memory": null },
            "created_at": 1,
            "updated_at": 2
        });
        let parsed = AgentProfileConfig::from_json(&legacy);
        assert_eq!(parsed.kind, AgentKind::Developer);
        assert_eq!(parsed.preferred_model.as_deref(), Some("anthropic:claude"));
        assert_eq!(parsed.runtime.use_memory, Some(true));
        assert_eq!(parsed.runtime.generate_memory, None);

        // Even older rows stored the path under the `name` key.
        let mut aliased = legacy.clone();
        aliased.as_object_mut().unwrap().remove("path");
        aliased["name"] = "researcher".into();
        let parsed = AgentProfileConfig::from_json(&aliased);
        assert_eq!(parsed.kind, AgentKind::Researcher);
    }

    #[test]
    fn kind_classification_table() {
        let developer = ["developer", "developer/nodes"];
        for path in developer {
            assert_eq!(
                AgentKind::from_legacy_profile_path(path),
                AgentKind::Developer,
                "{path}"
            );
        }
        let browser = ["browser", "browser/scraper"];
        for path in browser {
            assert_eq!(
                AgentKind::from_legacy_profile_path(path),
                AgentKind::Browser,
                "{path}"
            );
        }
        let curator = ["curator", "curator/wiki"];
        for path in curator {
            assert_eq!(
                AgentKind::from_legacy_profile_path(path),
                AgentKind::Curator,
                "{path}"
            );
        }
        let hpc_ops = ["hpc-ops", "hpc-ops/login"];
        for path in hpc_ops {
            assert_eq!(
                AgentKind::from_legacy_profile_path(path),
                AgentKind::HpcOps,
                "{path}"
            );
        }
        let researcher = [
            "researcher",
            "researcher/genomics",
            "developer-x",
            "browser-x",
            "curator-x",
            "hpc-ops-x",
            "default",
            "literature",
            "",
            "garbage",
        ];
        for path in researcher {
            assert_eq!(
                AgentKind::from_legacy_profile_path(path),
                AgentKind::Researcher,
                "{path}"
            );
        }
    }

    #[test]
    fn degenerate_values_fall_back_to_researcher_defaults() {
        for value in [
            serde_json::Value::Null,
            serde_json::json!("researcher"),
            serde_json::json!(42),
            serde_json::json!({ "kind": "wizard" }),
            serde_json::json!({ "kind": 7 }),
        ] {
            let parsed = AgentProfileConfig::from_json(&value);
            assert_eq!(parsed, AgentProfileConfig::new(AgentKind::Researcher));
        }
    }

    #[test]
    fn runtime_override_layering_keeps_existing_values() {
        let mut config = AgentProfileConfig::new(AgentKind::Researcher);
        config.runtime.generate_memory = Some(false);
        config.apply_runtime_overrides(AgentRuntimeOverrides {
            use_memory: Some(false),
            generate_memory: None,
            reasoning_effort: None,
        });
        assert_eq!(config.runtime.use_memory, Some(false));
        assert_eq!(config.runtime.generate_memory, Some(false));
    }

    #[test]
    fn from_name_is_strict() {
        assert_eq!(
            AgentKind::from_name("researcher"),
            Some(AgentKind::Researcher)
        );
        assert_eq!(
            AgentKind::from_name("developer"),
            Some(AgentKind::Developer)
        );
        assert_eq!(AgentKind::from_name("browser"), Some(AgentKind::Browser));
        assert_eq!(AgentKind::from_name("curator"), Some(AgentKind::Curator));
        assert_eq!(AgentKind::from_name("hpc-ops"), Some(AgentKind::HpcOps));
        for rejected in [
            "Researcher",
            "researcher/genomics",
            "",
            "default",
            "hpcops",
            "hpc_ops",
        ] {
            assert_eq!(AgentKind::from_name(rejected), None, "{rejected}");
        }
        let err = "wizard".parse::<AgentKind>().unwrap_err();
        assert_eq!(
            err,
            "unknown agent kind `wizard`; expected researcher, omni, developer, browser, curator, illustrator, or hpc-ops"
        );
    }

    #[test]
    fn kind_capability_flags_match_the_old_defaults() {
        let researcher = AgentKind::Researcher;
        assert!(researcher.enable_bibliography());
        assert!(researcher.enable_writing());
        assert!(researcher.enable_opengwas());
        assert!(researcher.enable_opentargets());
        assert!(researcher.enable_gwascatalog());
        assert!(researcher.enable_chembl());
        assert!(researcher.enable_rcsb());
        assert!(researcher.enable_string());
        assert!(researcher.enable_kegg());
        assert!(researcher.enable_dag_history());
        assert!(!researcher.enable_plugin_rsi());
        assert!(!researcher.enable_browser());

        let developer = AgentKind::Developer;
        assert!(!developer.enable_bibliography());
        assert!(!developer.enable_writing());
        assert!(!developer.enable_opengwas());
        assert!(!developer.enable_opentargets());
        assert!(!developer.enable_gwascatalog());
        assert!(!developer.enable_chembl());
        assert!(!developer.enable_rcsb());
        assert!(!developer.enable_string());
        assert!(!developer.enable_kegg());
        assert!(developer.enable_dag_history());
        assert!(developer.enable_plugin_rsi());
        assert!(!developer.enable_browser());

        let browser = AgentKind::Browser;
        assert!(!browser.enable_bibliography());
        assert!(!browser.enable_writing());
        assert!(!browser.enable_opengwas());
        assert!(!browser.enable_opentargets());
        assert!(!browser.enable_gwascatalog());
        assert!(!browser.enable_chembl());
        assert!(!browser.enable_rcsb());
        assert!(!browser.enable_string());
        assert!(!browser.enable_kegg());
        assert!(browser.enable_dag_history());
        assert!(!browser.enable_plugin_rsi());
        assert!(browser.enable_browser());

        let curator = AgentKind::Curator;
        assert!(curator.enable_bibliography());
        assert!(!curator.enable_writing());
        assert!(!curator.enable_opengwas());
        assert!(!curator.enable_opentargets());
        assert!(!curator.enable_gwascatalog());
        assert!(!curator.enable_chembl());
        assert!(!curator.enable_rcsb());
        assert!(!curator.enable_string());
        assert!(!curator.enable_kegg());
        assert!(curator.enable_dag_history());
        assert!(!curator.enable_plugin_rsi());
        assert!(!curator.enable_browser());

        let hpc_ops = AgentKind::HpcOps;
        assert!(!hpc_ops.enable_bibliography());
        assert!(!hpc_ops.enable_writing());
        assert!(!hpc_ops.enable_opengwas());
        assert!(!hpc_ops.enable_opentargets());
        assert!(!hpc_ops.enable_gwascatalog());
        assert!(!hpc_ops.enable_chembl());
        assert!(!hpc_ops.enable_rcsb());
        assert!(!hpc_ops.enable_string());
        assert!(!hpc_ops.enable_kegg());
        assert!(hpc_ops.enable_dag_history());
        assert!(!hpc_ops.enable_plugin_rsi());
        assert!(!hpc_ops.enable_browser());
        assert!(hpc_ops.enable_hpc());
    }

    #[test]
    fn bibliography_goes_to_researcher_and_curator_only() {
        for kind in [AgentKind::Researcher, AgentKind::Curator] {
            assert!(
                kind.enable_bibliography(),
                "{} must hold the bibliography group",
                kind.name()
            );
        }
        for kind in [AgentKind::Developer, AgentKind::Browser, AgentKind::HpcOps] {
            assert!(
                !kind.enable_bibliography(),
                "{} must not hold the bibliography group",
                kind.name()
            );
        }
    }

    #[test]
    fn hpc_tools_go_to_hpc_ops_only() {
        for kind in AgentKind::ALL {
            assert_eq!(
                kind.enable_hpc(),
                matches!(kind, AgentKind::HpcOps | AgentKind::Omni),
                "{} must {} the hpc tool group",
                kind.name(),
                if kind == AgentKind::HpcOps {
                    "hold"
                } else {
                    "lack"
                }
            );
        }
    }

    #[test]
    fn wiki_read_is_universal_and_write_is_curator_only() {
        for kind in AgentKind::ALL {
            assert!(
                kind.enable_wiki_read(),
                "{} must read the wiki",
                kind.name()
            );
            assert_eq!(
                kind.enable_wiki_write(),
                matches!(kind, AgentKind::Curator | AgentKind::Omni),
                "{} must {} wiki write tools",
                kind.name(),
                if kind == AgentKind::Curator {
                    "hold"
                } else {
                    "lack"
                }
            );
        }
    }

    #[test]
    fn illustrator_profile_round_trips_and_has_scoped_capabilities() {
        let kind = AgentKind::Illustrator;
        assert_eq!(AgentKind::from_name("illustrator"), Some(kind));
        assert_eq!(
            AgentKind::from_legacy_profile_path("illustrator/worker"),
            kind
        );
        let config = AgentProfileConfig {
            kind,
            ..Default::default()
        };
        assert_eq!(AgentProfileConfig::from_json(&config.to_json()).kind, kind);
        assert!(kind.enable_bibliography());
        assert!(kind.enable_visualization());
        assert!(!kind.enable_writing());
        assert!(!kind.enable_plugin_rsi());
        assert!(!kind.enable_wiki_write());
        assert!(!kind.enable_opengwas());
        for kind in AgentKind::ALL {
            assert_eq!(
                kind.enable_visualization(),
                matches!(
                    kind,
                    AgentKind::Researcher | AgentKind::Illustrator | AgentKind::Omni
                )
            );
        }
        assert!(kind.agent_identity().contains("leave candidates pending"));
    }

    #[test]
    fn omni_round_trips_and_enables_every_tool_group() {
        let k = AgentKind::Omni;
        assert_eq!(AgentKind::from_legacy_profile_path("omni/worker"), k);
        assert_eq!(
            AgentProfileConfig::from_json(&AgentProfileConfig::new(k).to_json()).kind,
            k
        );
        assert!(
            [
                k.enable_bibliography(),
                k.enable_visualization(),
                k.enable_writing(),
                k.enable_opengwas(),
                k.enable_opentargets(),
                k.enable_gwascatalog(),
                k.enable_chembl(),
                k.enable_rcsb(),
                k.enable_string(),
                k.enable_kegg(),
                k.enable_plugin_rsi(),
                k.enable_dag_history(),
                k.enable_wiki_read(),
                k.enable_wiki_write(),
                k.enable_hpc(),
                k.enable_browser(),
                k.enable_resource_downloads()
            ]
            .into_iter()
            .all(|enabled| enabled)
        );
    }

    #[test]
    fn all_lists_every_kind_with_matching_names() {
        assert_eq!(AgentKind::ALL.len(), 7);
        for kind in AgentKind::ALL {
            assert_eq!(AgentKind::from_name(kind.name()), Some(kind));
            assert_eq!(kind.to_string(), kind.name());
        }
    }
}
