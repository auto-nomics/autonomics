//! Skill management for external ACP harnesses: where each harness reads
//! skills, which skills it reads, how a launch hands it extra skill folders,
//! and how skills are installed for it and removed again.
//!
//! A port of Orca's (`stablyai/orca`) skill management, module by module:
//!
//! | Module | Orca source |
//! |---|---|
//! | [`providers`] | `skill-install-providers.ts`, `skill-provider-destinations.ts`, `skill-provider-runtime-roots.ts` |
//! | [`profiles`] | `native-chat-agent-profiles.ts`, `native-chat-skill-visibility.ts` |
//! | [`discovery`] | `main/skills/discovery/*`, `shared/skills/discovery/*`; [`plugins`] holds the plugin sources |
//! | [`launch`] | `acp-skill-roots.ts`, `native-chat-skill-roots.ts`, `opencode-inline-config.ts` |
//! | [`linked`] | `native-chat-skill-roots.ts` (the linked index), `bot-turn-linked-skills.ts`, `bot-skill-projects.ts`, `bot-own-skills*.ts` |
//! | [`antigravity`] | `antigravity-chat-user-skills.ts` |
//! | [`install`] | `skill-install-contract.ts`, `skill-package-manifest.ts`, `skill-path-containment.ts`, `deletion/*` |
//!
//! Each public function's documentation names the Orca file it came from and
//! any adaptation. Orca's agent ids are the harness preset ids
//! ([`crate::presets`]) except Orca's `claude`, which is `claude-code` here.
//!
//! Two modules each have a `SkillScope`: discovery's says where a found skill
//! sits (the user's, a workspace's, or a session's linked folder) and
//! install's says where to install (the user's home or a workspace), so both
//! stay module-qualified; the discovery one is re-exported as
//! [`DiscoveryScope`].

pub mod antigravity;
pub mod discovery;
pub mod install;
pub mod launch;
pub mod linked;
pub mod plugins;
pub mod profiles;
pub mod providers;
pub mod system;
pub mod types;

pub(crate) mod frontmatter;
pub(crate) mod fsutil;
pub(crate) mod home_copies;

pub use antigravity::{
    AGY_HOME_SKILL_FOLDERS, SERVER_SKILL_FOLDERS, antigravity_user_home,
    copy_antigravity_user_rules, link_antigravity_folder, link_antigravity_user_skills,
};
pub use discovery::{
    SkillScanRequest, clear_skill_scan_cache, declared_skill_metadata, is_skill_deletable,
    parse_skill_frontmatter, scan_skills, scan_skills_with, scanned_commands,
    skill_deletion_eligibility, summarize_skill_markdown,
};
pub use install::{
    ConflictResolution, InstallSkillRequest, InstallState, ManagedSkillInstall, PlacementMode,
    SkillInstallOutcome, SkillInstallSource, SkillInstallStatus, SkillPlacement,
    SkillPlacementSkip, install_skill, install_skill_resolving, is_valid_skill_name,
    list_installed, recover_stale_staging, uninstall_skill, uninstall_skill_resolving,
    validate_skill_package_path,
};
pub use launch::{
    SkillRoot, SkillRootsLaunch, SkillRootsLoader, load_skill_roots, skill_roots_loader_for,
    with_opencode_skills_paths,
};
pub use linked::{
    INDEX_MAX_CHARS, LinkedProjectSkill, LinkedSkillProject, OwnSkill, SkillHomeFolder,
    SkillHomeFolderMode, SkillHomeKept, SkillHomeLinks, link_skill_home, linked_skills_delta,
    linked_skills_fingerprint, linked_skills_section, linked_skills_section_with,
    scan_linked_skill_project, scan_skill_project, sync_linked_skills_folder,
};
pub use profiles::{
    SkillProfile, is_skill_folder_owner_others_read, reads_skill_source, skill_profile_for,
    skill_visible_to,
};
pub use providers::{
    SkillProvider, SkillProviderDestination, canonical_skills_root, is_skill_install_provider_id,
    is_usable_provider_home, provider_for, resolve_skill_provider_destinations, skill_providers,
};
pub use types::{
    DiscoveredSkill, Frontmatter, FrontmatterValue, SkillProviderTag, SkillReaders,
    SkillScanSource, SkillScope as DiscoveryScope, SkillSourceInfo, SkillSourceKind,
    SkillSourceOwner, SkippedReason,
};
