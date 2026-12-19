//! Skill packages shipped with Autonomics.

use serde::Serialize;

#[derive(Serialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct SystemSkill {
    pub id: &'static str,
    pub version: &'static str,
    pub required_tools: &'static [&'static str],
    #[serde(skip)]
    pub(crate) markdown: &'static str,
}

pub const EVIDENCE_SKILL_ID: &str = "autonomics-evidence";

pub static SYSTEM_SKILLS: &[SystemSkill] = &[SystemSkill {
    id: EVIDENCE_SKILL_ID,
    version: "1.1.0",
    required_tools: &[
        "wiki_search",
        "wiki_get",
        "bib_resolve_citekeys",
        "bib_get_article",
    ],
    markdown: include_str!("../../managed-skills/autonomics-evidence/SKILL.md"),
}];

/// Request to change a workspace's enabled harnesses or restore its last version.
#[derive(serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct SystemSkillChange {
    pub skill_id: String,
    pub harness_ids: Vec<String>,
    pub action: SystemSkillAction,
    pub version: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub enum SystemSkillAction {
    Set,
    Rollback,
}

#[derive(Clone, Debug, Default, Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct SystemSkillState {
    pub skill_id: String,
    pub version: Option<String>,
    pub previous_version: Option<String>,
    pub revision: Option<String>,
    pub harness_ids: Vec<String>,
}

#[derive(Serialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct SystemSkillPreview {
    pub current: SystemSkillState,
    pub version: Option<String>,
    pub placements: Vec<SystemSkillPlacement>,
    pub conflicts: Vec<String>,
}

#[derive(Serialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct SystemSkillPlacement {
    pub provider: String,
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub path: std::path::PathBuf,
    pub action: SystemPlacementAction,
    pub conflict: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub enum SystemPlacementAction {
    Install,
    Keep,
    Update,
    Remove,
}

pub(crate) fn package_markdown(id: &str, version: &str) -> Option<&'static str> {
    SYSTEM_SKILLS
        .iter()
        .find(|skill| skill.id == id && skill.version == version)
        .map(|skill| skill.markdown)
        .or(match (id, version) {
            ("autonomics-evidence", "1.0.0") => Some(include_str!(
                "../../managed-skills/autonomics-evidence/1.0.0.md"
            )),
            _ => None,
        })
}
