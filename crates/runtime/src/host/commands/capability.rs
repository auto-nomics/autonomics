//! Capability metadata for the unified agent template.

use agentik_core::AGENT_DESCRIPTION;

/// Build [`AgentInfo`](crate::control::AgentInfo) for an agent instantiated
/// from the unified template.
pub(in crate::host) fn agent_capability(name: &str, path: &str) -> crate::control::AgentInfo {
    crate::control::AgentInfo {
        name: name.into(),
        path: path.into(),
        agent_id: None,
        summary: AGENT_DESCRIPTION.into(),
        tags: vec![
            "research".into(),
            "literature".into(),
            "bibliography".into(),
            "writing".into(),
            "latex".into(),
            "manuscript".into(),
            "gwas".into(),
            "genetics".into(),
            "drug-targets".into(),
            "gwas-catalog".into(),
            "chembl".into(),
            "pdb".into(),
            "structural-biology".into(),
            "protein-networks".into(),
            "kegg".into(),
            "wiki".into(),
            "knowledge".into(),
            "knowledge-base".into(),
            "curation".into(),
            "note-taking".into(),
            "browser".into(),
            "web".into(),
            "web-browsing".into(),
        ],
        expertise: vec![
            "scientific-interpretation".into(),
            "literature-search".into(),
            "citation-management".into(),
            "document-editing".into(),
            "citation-insertion".into(),
            "latex-compilation".into(),
            "gwas-analysis".into(),
            "target-identification".into(),
            "variant-lookup".into(),
            "bioactivity-data".into(),
            "protein-structure-lookup".into(),
            "structural-biology-analysis".into(),
            "string-analysis".into(),
            "pathway-analysis".into(),
            "knowledge-lookup".into(),
            "knowledge-management".into(),
            "wiki-curation".into(),
            "documentation".into(),
            "web-navigation".into(),
            "web-extraction".into(),
            "web-interaction".into(),
        ],
        tools: Vec::new(), // populated at runtime if needed
        status: agentik_types::AgentLifecycleStatus::Idle,
        last_event: None,
        model: None,
        context_length: None,
    }
}
