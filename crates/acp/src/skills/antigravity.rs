//! Antigravity's isolated chat home: the user's skill folders linked into it.
//!
//! Port of Orca's `main/antigravity/antigravity-chat-user-skills.ts`. A chat
//! of `agy acp` runs on a private `GEMINI_HOME` that isolates its sign-in, so
//! the user-wide skills it would read from `~/.gemini` are linked into that
//! home; agy reads user-wide rules from its home's `GEMINI.md`, which a copy
//! brings over where a file link cannot be made.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use serde::{Deserialize, Serialize};

use super::fsutil::{PathState, inspect_path, is_definitive_absence, make_symlink, remove_tree};
use super::linked::links_to;

/// The app-data folder agy runs in under its home (Orca
/// `ANTIGRAVITY_ACP_HOME`, `shared/agent-session/…/antigravity-session-origin`).
pub const ANTIGRAVITY_ACP_HOME: &str = "antigravity-acp";

/// A skill folder of the chat home, and the user's folder it links to.
pub type SkillFolder = (&'static [&'static str], &'static [&'static str]);

/// The server reads user-wide skills from these folders under `GEMINI_HOME`.
pub const SERVER_SKILL_FOLDERS: &[SkillFolder] = &[
    (&["config", "skills"], &["config", "skills"]),
    (
        &["antigravity-cli", "skills"],
        &["antigravity-cli", "skills"],
    ),
];

/// agy on a home it is given reads skills from `config/skills`, `skills` and
/// its app data folder's `skills` (`antigravity-acp` there, `antigravity-cli`
/// in `~/.gemini`).
pub const AGY_HOME_SKILL_FOLDERS: &[SkillFolder] = &[
    (&["config", "skills"], &["config", "skills"]),
    (&["skills"], &["skills"]),
    (
        &[ANTIGRAVITY_ACP_HOME, "skills"],
        &["antigravity-cli", "skills"],
    ),
];

/// What [`link_antigravity_user_skills`] did: it never fails a launch, so a
/// folder it could not link is reported with why.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct AntigravitySkillLinks {
    /// The links in place afterwards.
    #[cfg_attr(feature = "schema", schema(value_type = Vec<String>))]
    pub linked: Vec<PathBuf>,
    /// A folder left unlinked, and the error.
    pub skipped: Vec<UnlinkedFolder>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct UnlinkedFolder {
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub link: PathBuf,
    pub error: String,
}

/// The home the server's Python `expanduser` resolves, where `~/.gemini`
/// lives (Orca `antigravityUserHome`). `os_home` stands in for the OS home
/// directory when the environment names none.
pub fn antigravity_user_home(env: &BTreeMap<String, String>, os_home: &Path) -> PathBuf {
    if cfg!(windows) {
        if let Some(profile) = env.get("USERPROFILE").filter(|value| !value.is_empty()) {
            return PathBuf::from(profile);
        }
        if let (Some(drive), Some(path)) = (env.get("HOMEDRIVE"), env.get("HOMEPATH"))
            && !drive.is_empty()
            && !path.is_empty()
        {
            return PathBuf::from(format!("{drive}{path}"));
        }
        return os_home.to_path_buf();
    }
    match env.get("HOME").filter(|value| !value.is_empty()) {
        Some(home) => PathBuf::from(home),
        None => os_home.to_path_buf(),
    }
}

/// Bring one link in line with its target (Orca `linkAntigravityFolder`). An
/// unreadable target changes nothing; only a missing one removes the link.
pub fn link_antigravity_folder(link: &Path, target: &Path) -> io::Result<()> {
    let entry = inspect_path(link);
    if matches!(entry, PathState::Unreadable) {
        return Ok(());
    }
    let target_exists = match std::fs::metadata(target) {
        Ok(found) => found.is_dir(),
        // An unreadable target changes nothing; only a missing one removes the link.
        Err(error) if is_definitive_absence(&error) => false,
        Err(_) => return Ok(()),
    };
    match entry {
        PathState::Present(meta) if meta.file_type().is_symlink() => {
            if target_exists && links_to(link, target) {
                return Ok(());
            }
            // The harness creates this folder itself, and its mkdir fails on a dangling link.
            std::fs::remove_file(link)?;
        }
        PathState::Present(meta) => {
            if !target_exists || !meta.is_dir() {
                return Ok(());
            }
            // An empty folder is the harness's placeholder; rmdir refuses one with content, which stays.
            std::fs::remove_dir(link)?;
        }
        PathState::Missing | PathState::Unreadable => {}
    }
    if !target_exists {
        return Ok(());
    }
    if let Some(parent) = link.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match make_symlink(target, link, true) {
        Ok(()) => Ok(()),
        Err(error) => {
            if links_to(link, target) {
                return Ok(());
            }
            // A running chat's harness may have recreated its placeholder meanwhile.
            if matches!(inspect_path(link), PathState::Present(meta) if meta.is_dir() && !meta.file_type().is_symlink())
            {
                std::fs::remove_dir(link)?;
                return make_symlink(target, link, true);
            }
            Err(error)
        }
    }
}

/// One chat home is linked by one launch at a time; another waits and then
/// finds the links (Orca's `linking` map, serialized here).
static LINKING: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

/// Link the chat's private home's skill folders to `~/.gemini`'s so skills
/// installed for Antigravity reach the chat (Orca `linkAntigravityUserSkills`
/// around `linkSkillFolders`). Never fails: a folder that cannot be linked is
/// reported.
pub fn link_antigravity_user_skills(
    chat_home: &Path,
    user_home: &Path,
    folders: &[SkillFolder],
) -> AntigravitySkillLinks {
    let _one_at_a_time = LINKING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut outcome = AntigravitySkillLinks::default();
    for (link_segments, target_segments) in folders {
        let link = link_segments
            .iter()
            .fold(chat_home.to_path_buf(), |path, segment| path.join(segment));
        let target = target_segments
            .iter()
            .fold(user_home.join(".gemini"), |path, segment| {
                path.join(segment)
            });
        match link_antigravity_folder(&link, &target) {
            Ok(()) => {
                if links_to(&link, &target) {
                    outcome.linked.push(link);
                }
            }
            Err(error) => {
                tracing::warn!(
                    target: "acp::skills",
                    "user skills not linked into the chat home: {}: {error}",
                    link.display()
                );
                outcome.skipped.push(UnlinkedFolder {
                    link,
                    error: error.to_string(),
                });
            }
        }
    }
    outcome
}

/// agy reads user-wide rules from its home's `GEMINI.md`; a copy (Windows
/// cannot link a file without privileges) brings `~/.gemini/GEMINI.md` to
/// chats on a home the session owns. A fresh name, created exclusively, then
/// renamed over the copy: a link planted at either name is replaced rather
/// than written through, and a concurrent start never reads half a file.
/// Rules removed from `~/.gemini` stop applying here too; any other failure
/// keeps the rules the home already has (Orca `copyAntigravityUserRules`).
pub fn copy_antigravity_user_rules(chat_home: &Path, user_home: &Path) -> io::Result<()> {
    let rules = chat_home.join("GEMINI.md");
    let source = user_home.join(".gemini").join("GEMINI.md");
    let temporary = chat_home.join(format!(
        ".GEMINI.md.{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    let copy = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .and_then(|mut out| {
            std::io::copy(&mut std::fs::File::open(&source)?, &mut out)?;
            std::fs::rename(&temporary, &rules)
        });
    match copy {
        Ok(_) => Ok(()),
        Err(error) => {
            let _ = std::fs::remove_file(&temporary);
            let source_gone =
                matches!(std::fs::metadata(&source), Err(e) if is_definitive_absence(&e));
            if source_gone {
                return remove_tree(&rules);
            }
            tracing::warn!(
                target: "acp::skills",
                "user rules not copied into the chat home: {error}"
            );
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn env(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect()
    }

    #[cfg(unix)]
    #[test]
    fn user_skill_folders_are_linked_into_an_isolated_home() {
        let base = tempfile::tempdir().unwrap();
        let user = base.path().join("user");
        let chat = base.path().join("chat");
        // No `~/.gemini` yet: nothing is made in the chat home.
        let outcome = link_antigravity_user_skills(&chat, &user, SERVER_SKILL_FOLDERS);
        assert!(
            outcome.linked.is_empty() && outcome.skipped.is_empty(),
            "{outcome:?}"
        );
        assert!(!chat.exists());

        write(
            &user.join(".gemini/config/skills/triage/SKILL.md"),
            "---\nname: triage\ndescription: d\n---\n",
        );
        write(
            &user.join(".gemini/antigravity-cli/skills/cli/SKILL.md"),
            "---\nname: cli\ndescription: d\n---\n",
        );
        let outcome = link_antigravity_user_skills(&chat, &user, SERVER_SKILL_FOLDERS);
        assert_eq!(outcome.linked.len(), 2, "{outcome:?}");
        assert!(outcome.skipped.is_empty());
        for (link, target) in [
            (
                chat.join("config/skills"),
                user.join(".gemini/config/skills"),
            ),
            (
                chat.join("antigravity-cli/skills"),
                user.join(".gemini/antigravity-cli/skills"),
            ),
        ] {
            assert!(
                std::fs::symlink_metadata(&link)
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );
            assert_eq!(
                std::fs::canonicalize(&link).unwrap(),
                std::fs::canonicalize(&target).unwrap()
            );
        }
        assert!(chat.join("config/skills/triage/SKILL.md").exists());

        // The harness's own placeholder folder gives way to the link.
        write(&chat.join("antigravity-cli/skills/placeholder.txt"), "x");
        std::fs::remove_file(chat.join("antigravity-cli/skills")).unwrap();
        std::fs::create_dir_all(chat.join("antigravity-cli/skills")).unwrap();
        let outcome = link_antigravity_user_skills(&chat, &user, SERVER_SKILL_FOLDERS);
        assert_eq!(outcome.linked.len(), 2, "{outcome:?}");
        assert!(
            std::fs::symlink_metadata(chat.join("antigravity-cli/skills"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        // An empty placeholder is removed; one with content stays, and the folder is skipped.
        std::fs::remove_file(chat.join("antigravity-cli/skills")).unwrap();
        std::fs::create_dir_all(chat.join("antigravity-cli/skills")).unwrap();
        write(&chat.join("antigravity-cli/skills/kept.txt"), "x");
        let outcome = link_antigravity_user_skills(&chat, &user, SERVER_SKILL_FOLDERS);
        assert_eq!(outcome.linked.len(), 1);
        assert_eq!(outcome.skipped.len(), 1);
        assert_eq!(
            std::fs::read_to_string(chat.join("antigravity-cli/skills/kept.txt")).unwrap(),
            "x"
        );
        // A dangling link the harness would trip over is replaced.
        std::fs::remove_dir_all(chat.join("antigravity-cli/skills")).unwrap();
        std::os::unix::fs::symlink(
            base.path().join("nowhere"),
            chat.join("antigravity-cli/skills"),
        )
        .unwrap();
        let outcome = link_antigravity_user_skills(&chat, &user, SERVER_SKILL_FOLDERS);
        assert_eq!(outcome.linked.len(), 2, "{outcome:?}");
        // Only a missing target removes a link; a target that is gone takes the link with it.
        std::fs::remove_dir_all(user.join(".gemini/antigravity-cli")).unwrap();
        let outcome = link_antigravity_user_skills(&chat, &user, SERVER_SKILL_FOLDERS);
        assert!(std::fs::symlink_metadata(chat.join("antigravity-cli/skills")).is_err());
        assert_eq!(outcome.linked.len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn agy_on_a_home_it_is_given_reads_three_folders() {
        let base = tempfile::tempdir().unwrap();
        let user = base.path().join("user");
        let agy_home = base.path().join("agy-home");
        write(
            &user.join(".gemini/config/skills/a/SKILL.md"),
            "---\nname: a\ndescription: d\n---\n",
        );
        write(
            &user.join(".gemini/skills/b/SKILL.md"),
            "---\nname: b\ndescription: d\n---\n",
        );
        write(
            &user.join(".gemini/antigravity-cli/skills/c/SKILL.md"),
            "---\nname: c\ndescription: d\n---\n",
        );
        let outcome = link_antigravity_user_skills(&agy_home, &user, AGY_HOME_SKILL_FOLDERS);
        assert!(outcome.skipped.is_empty(), "{outcome:?}");
        assert_eq!(
            outcome.linked,
            vec![
                agy_home.join("config/skills"),
                agy_home.join("skills"),
                agy_home.join(ANTIGRAVITY_ACP_HOME).join("skills"),
            ]
        );
        for (link, target) in [
            (agy_home.join("skills"), user.join(".gemini/skills")),
            (
                agy_home.join(ANTIGRAVITY_ACP_HOME).join("skills"),
                user.join(".gemini/antigravity-cli/skills"),
            ),
        ] {
            assert_eq!(
                std::fs::canonicalize(&link).unwrap(),
                std::fs::canonicalize(&target).unwrap()
            );
        }
        assert!(agy_home.join("antigravity-acp/skills/c/SKILL.md").exists());
        assert!(agy_home.join("skills/b/SKILL.md").exists());
    }
    #[cfg(unix)]
    #[test]
    fn user_rules_are_copied_removed_and_never_written_through_a_link() {
        let base = tempfile::tempdir().unwrap();
        let user = base.path().join("user");
        let chat = base.path().join("chat");
        std::fs::create_dir_all(&chat).unwrap();
        // No rules of the user's: nothing to do.
        copy_antigravity_user_rules(&chat, &user).unwrap();
        assert!(!chat.join("GEMINI.md").exists());
        write(&user.join(".gemini/GEMINI.md"), "# Rules v1\n");
        copy_antigravity_user_rules(&chat, &user).unwrap();
        assert_eq!(
            std::fs::read_to_string(chat.join("GEMINI.md")).unwrap(),
            "# Rules v1\n"
        );
        write(&user.join(".gemini/GEMINI.md"), "# Rules v2\n");
        copy_antigravity_user_rules(&chat, &user).unwrap();
        assert_eq!(
            std::fs::read_to_string(chat.join("GEMINI.md")).unwrap(),
            "# Rules v2\n"
        );
        assert_eq!(
            std::fs::read_dir(&chat).unwrap().count(),
            1,
            "no temporary left behind"
        );
        // A link planted at the rules' name is replaced, not written through.
        let outside = base.path().join("outside.md");
        write(&outside, "outside");
        std::fs::remove_file(chat.join("GEMINI.md")).unwrap();
        std::os::unix::fs::symlink(&outside, chat.join("GEMINI.md")).unwrap();
        copy_antigravity_user_rules(&chat, &user).unwrap();
        assert!(
            !std::fs::symlink_metadata(chat.join("GEMINI.md"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "outside");
        // Rules removed from `~/.gemini` stop applying here too.
        std::fs::remove_file(user.join(".gemini/GEMINI.md")).unwrap();
        copy_antigravity_user_rules(&chat, &user).unwrap();
        assert!(!chat.join("GEMINI.md").exists());
    }

    #[test]
    fn the_user_home_follows_the_platform_environment() {
        let os_home = Path::new("/os/home");
        let home = env(&[("HOME", "/env/home"), ("USERPROFILE", "/env/profile")]);
        if cfg!(windows) {
            assert_eq!(
                antigravity_user_home(&home, os_home),
                PathBuf::from("/env/profile")
            );
            assert_eq!(
                antigravity_user_home(
                    &env(&[("HOMEDRIVE", "C:"), ("HOMEPATH", "\\Users\\u")]),
                    os_home
                ),
                PathBuf::from("C:\\Users\\u")
            );
        } else {
            assert_eq!(
                antigravity_user_home(&home, os_home),
                PathBuf::from("/env/home")
            );
            assert_eq!(
                antigravity_user_home(&env(&[("HOME", "")]), os_home),
                os_home
            );
        }
        assert_eq!(antigravity_user_home(&BTreeMap::new(), os_home), os_home);
        assert_eq!(AGY_HOME_SKILL_FOLDERS.len(), 3);
        assert_eq!(
            AGY_HOME_SKILL_FOLDERS[2].0,
            &["antigravity-acp", "skills"][..]
        );
        assert_eq!(
            AGY_HOME_SKILL_FOLDERS[2].1,
            &["antigravity-cli", "skills"][..]
        );
    }
}
