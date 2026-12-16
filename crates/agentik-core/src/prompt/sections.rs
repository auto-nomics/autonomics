//! System-prompt section constants and the unified prompt assembler.
//! Merged from the former runtime::config::prompt — see crate::prompt for the
//! full module story.

// ---------------------------------------------------------------------------
// System-prompt section constants
// ---------------------------------------------------------------------------

const PROMPT_HEADER: &str = include_str!("system_prompt/sections/header.md");

const PROMPT_BIBLIOGRAPHY: &str =
    concat!("\n", include_str!("system_prompt/sections/bibliography.md"));

const PROMPT_OPENGWAS: &str = concat!("\n", include_str!("system_prompt/sections/opengwas.md"));

const PROMPT_OPENTARGETS: &str =
    concat!("\n", include_str!("system_prompt/sections/opentargets.md"));

const PROMPT_GWASCATALOG: &str =
    concat!("\n", include_str!("system_prompt/sections/gwascatalog.md"));

const PROMPT_CHEMBL: &str = concat!("\n", include_str!("system_prompt/sections/chembl.md"));

const PROMPT_RCSB: &str = include_str!("system_prompt/sections/rcsb.md");

const PROMPT_STRING: &str = concat!("\n", include_str!("system_prompt/sections/string.md"));
const PROMPT_KEGG: &str = concat!("\n", include_str!("system_prompt/sections/kegg.md"));

const PROMPT_BIOMEDICAL_RESOURCES: &str = concat!(
    "\n",
    include_str!("system_prompt/sections/biomedical_resources.md")
);

const PROMPT_WIKI_READ: &str = concat!("\n", include_str!("system_prompt/sections/wiki_read.md"));

const PROMPT_WIKI_WRITE: &str = concat!("\n", include_str!("system_prompt/sections/wiki_write.md"));

/// Shared rules for Wiki entry titles, content, citations, and structure.
const PROMPT_WIKI_ENTRY_RULES: &str = concat!(
    "\n",
    include_str!("system_prompt/sections/wiki_entry_rules.md")
);

const PROMPT_RESOURCE_DOWNLOADS: &str = concat!(
    "\n",
    include_str!("system_prompt/sections/resource_downloads.md")
);

const PROMPT_BROWSER: &str = concat!("\n", include_str!("system_prompt/sections/browser.md"));

const PROMPT_FILESYSTEM: &str = concat!("\n", include_str!("system_prompt/sections/filesystem.md"));

const PROMPT_ACP_ORCHESTRATION: &str = concat!(
    "\n",
    include_str!("system_prompt/sections/acp_orchestration.md")
);

const PROMPT_GENERAL: &str = concat!("\n", include_str!("system_prompt/sections/general.md"));

/// Build the unified system prompt covering every tool group exposed by the
/// single agent template.
pub fn system_prompt() -> String {
    assemble_system_prompt(false)
}

/// [`system_prompt`] plus the external ACP harness orchestration section.
///
/// Only use this when an ACP manager is installed on the runtime so agents
/// never see `acp_*` guidance without the matching tools.
pub fn system_prompt_with_acp() -> String {
    assemble_system_prompt(true)
}

fn assemble_system_prompt(acp: bool) -> String {
    let mut sections = vec![
        PROMPT_HEADER,
        PROMPT_BIBLIOGRAPHY,
        PROMPT_OPENGWAS,
        PROMPT_OPENTARGETS,
        PROMPT_GWASCATALOG,
        PROMPT_CHEMBL,
        PROMPT_RCSB,
        PROMPT_STRING,
        PROMPT_KEGG,
        PROMPT_BIOMEDICAL_RESOURCES,
        PROMPT_RESOURCE_DOWNLOADS,
        PROMPT_WIKI_READ,
        PROMPT_WIKI_WRITE,
        PROMPT_WIKI_ENTRY_RULES,
        PROMPT_FILESYSTEM,
        PROMPT_BROWSER,
    ];
    if acp {
        sections.push(PROMPT_ACP_ORCHESTRATION);
    }
    sections.push(PROMPT_GENERAL);
    sections.concat()
}

/// Alias for [`system_prompt`].
pub fn default_system_prompt() -> String {
    system_prompt()
}

#[cfg(test)]
mod filesystem_prompt_tests {
    #[test]
    fn unified_prompt_includes_local_workspace_filesystem_guidance() {
        let prompt = super::system_prompt();
        assert!(prompt.contains("### Workspace Filesystem"));
        assert!(prompt.contains("work/input.tsv"));
        assert!(prompt.contains("browser-downloads/<filename>"));
        assert!(!prompt.contains("mount_list"));
        assert!(!prompt.contains("ht://"));
        assert!(!prompt.contains("over `vfs://` paths"));
        assert!(!prompt.contains("`/browser-downloads"));
        assert!(!prompt.contains("Collaboration Boundary"));
    }
}

#[cfg(test)]
mod wiki_entry_content_tests {
    const RULES: [&str; 10] = [
        "### Entry rules",
        "Titles name the concept",
        "Facts and pointers, not a work log",
        "No first person",
        "One entry, one topic",
        "Link where the entity is mentioned",
        "Correct in place",
        "Every knowledge claim requires stored, cited evidence",
        "Structure carries the hierarchy",
        "Skills are ordinary entries",
    ];

    /// Every agent maintains Wiki entries under the same rules.
    #[test]
    fn entry_rules_appear_exactly_once() {
        let prompt = super::system_prompt();
        for rule in RULES {
            assert_eq!(
                prompt.matches(rule).count(),
                1,
                "rule {rule:?} must appear exactly once\n{prompt}"
            );
        }
    }

    /// A title must not carry an occasion marker, and a newer state must
    /// not become a second entry.
    #[test]
    fn title_rule_excludes_years_and_versions() {
        let prompt = super::system_prompt();
        let rule = prompt
            .find("Titles name the concept")
            .map(|at| prompt[at..].split("\n- **").next().unwrap())
            .expect("title rule");
        assert!(rule.contains("no year, date, version, edition, or release marker"));
        assert!(rule.contains("never a reason to create a second entry"));
        assert!(rule.contains("as aliases"));
    }

    /// Links belong on the mention, never in a trailing block.
    #[test]
    fn link_rule_forbids_trailing_link_piles() {
        let prompt = super::system_prompt();
        let rule = prompt
            .find("Link where the entity is mentioned")
            .map(|at| prompt[at..].split("\n- **").next().unwrap())
            .expect("link rule");
        assert!(rule.contains("inside the sentence or bullet"));
        assert!(rule.contains("Never pile links at the end of an entry"));
        assert!(rule.contains("See also"));
    }

    #[test]
    fn unified_prompt_includes_wiki_write_guidance() {
        let prompt = super::system_prompt();
        assert!(prompt.contains("### Knowledge Base (Curation)"));
    }

    /// ACP orchestration is opt-in: the unified prompt stays stable, and the
    /// section is appended exactly once when requested.
    #[test]
    fn acp_orchestration_guidance_is_opt_in() {
        let plain = super::system_prompt();
        assert!(!plain.contains("### External Execution Harnesses (ACP Orchestration)"));

        let with_acp = super::system_prompt_with_acp();
        assert_eq!(
            with_acp
                .matches("### External Execution Harnesses (ACP Orchestration)")
                .count(),
            1
        );
        // The ACP section sits before the general guidelines, like every other
        // tool-group section.
        let acp_at = with_acp.find("### External Execution Harnesses").unwrap();
        let general_at = with_acp.find("## Guidelines").unwrap();
        assert!(acp_at < general_at);
    }
}
