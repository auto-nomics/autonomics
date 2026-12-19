//! Skill packages shipped with Autonomics.

use serde::Serialize;

#[derive(Serialize)]
pub struct SystemSkill {
    pub id: &'static str,
    pub version: &'static str,
    pub required_tools: &'static [&'static str],
    #[serde(skip)]
    pub(crate) markdown: &'static str,
}

pub static SYSTEM_SKILLS: &[SystemSkill] = &[SystemSkill {
    id: "autonomics-evidence",
    version: "1.0.0",
    required_tools: &[
        "wiki_search",
        "wiki_get",
        "bib_resolve_citekeys",
        "bib_get_article",
    ],
    markdown: include_str!("../../managed-skills/autonomics-evidence/SKILL.md"),
}];
