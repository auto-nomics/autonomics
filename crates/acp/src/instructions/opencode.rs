//! OpenCode's two instruction channels. Ports Orca's
//! `src/main/opencode/opencode-inline-config.ts` (`readOpenCodeInlineConfig`,
//! `withOpenCodeInstructionsFile`) and `src/main/opencode/opencode-instructions-config-dir.ts`
//! (`openCodeTakesConfigDirInstructions`, `openCodeSourceConfigDirectory`,
//! `writeOpenCodeInstructionsConfigDir`). The forks of OpenCode 1.x (Kilo, MiMo Code) take the
//! inline channel too. `resolveOpenCodeConfigDirectory` (`shared/agent-launch/plugins/opencode/
//! opencode-config-directory.ts`) is outside the Orca checkout this port was made from; the XDG
//! rule its callers rely on is what is implemented.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use super::fs_util::{PRIVATE_FILE_MODE, read_dir_names, storage_error, write_private_exclusive};
use crate::error::Result;
use crate::version::has_reached;

const GLOBAL_INSTRUCTIONS_FILE: &str = "AGENTS.md";

/// The first release line that drops config `instructions` and reads its config folder's
/// `AGENTS.md`.
pub const OPENCODE_CONFIG_DIR_INSTRUCTIONS_FIRST_VERSION: &str = "2.0.0";

/// Whether OpenCode `version` reads standing instructions from its config folder: 2.0.0 and
/// later. A version that could not be read is taken to be 1.x, whose inline channel is the one
/// that can be verified. Ports Orca `openCodeTakesConfigDirInstructions`.
pub fn open_code_takes_config_dir_instructions(version: Option<&str>) -> bool {
    version
        .is_some_and(|version| has_reached(version, OPENCODE_CONFIG_DIR_INSTRUCTIONS_FIRST_VERSION))
}

/// An environment value that names a folder: trimmed, and unset when that leaves nothing.
fn env_dir(env: &BTreeMap<String, String>, name: &str) -> Option<PathBuf> {
    env.get(name)
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// The config folder the child would read without Autonomics: its own `OPENCODE_CONFIG_DIR`,
/// else the XDG one. `HOME` comes from `env`; with neither, there is no folder to link.
/// Ports Orca `openCodeSourceConfigDirectory`.
pub fn open_code_source_config_directory(env: &BTreeMap<String, String>) -> Option<PathBuf> {
    env_dir(env, "OPENCODE_CONFIG_DIR").or_else(|| {
        let config_home = env_dir(env, "XDG_CONFIG_HOME")
            .or_else(|| env_dir(env, "HOME").map(|home| home.join(".config")))?;
        Some(config_home.join("opencode"))
    })
}

/// The plain-JSON object in the named inline `*_CONFIG_CONTENT`; `None` for JSONC, malformed or
/// non-object content, which a rewrite would lose. Empty content is an empty config. Ports Orca
/// `readOpenCodeInlineConfig`, whose `JSON.parse` is strict on purpose: comments make the content
/// one Autonomics must not rewrite, so this is not a job for the crate's JSONC reader.
pub fn read_inline_config(content: Option<&str>) -> Option<Map<String, Value>> {
    let config: Value = match content {
        Some(content) if !content.trim().is_empty() => serde_json::from_str(content).ok()?,
        _ => Value::Object(Map::new()),
    };
    match config {
        Value::Object(config) => Some(config),
        _ => None,
    }
}

/// Appends `file` to the inline `instructions`, after any the user listed; `None` when that
/// cannot be done without losing their configuration. Ports Orca `withOpenCodeInstructionsFile`.
pub fn with_inline_instructions_file(content: Option<&str>, file: &str) -> Option<String> {
    let mut config = read_inline_config(content)?;
    let listed = config.get("instructions").cloned();
    if listed.as_ref().is_some_and(|listed| !listed.is_array()) {
        return None;
    }
    let mut instructions = match listed {
        Some(Value::Array(listed)) => listed,
        _ => Vec::new(),
    };
    instructions.push(Value::String(file.to_owned()));
    config.insert("instructions".to_owned(), Value::Array(instructions));
    serde_json::to_string(&Value::Object(config)).ok()
}

/// Links a user's entry, never copying through a link of theirs: as `mirrorEntry`, without
/// blocking. Ports Orca `linkEntry`.
fn link_entry(source: &Path, target: &Path) -> io::Result<()> {
    let stats = std::fs::symlink_metadata(source)?;
    #[cfg(not(windows))]
    {
        // Node's `symlink(source, target, directory ? 'dir' : 'file')`: on a POSIX system the
        // type hint decides nothing.
        let _ = stats;
        std::os::unix::fs::symlink(source, target)
    }
    #[cfg(windows)]
    {
        // Orca makes a junction for a folder, which needs no privilege; std cannot, so a folder
        // entry is a symbolic link here, which does.
        let directory = !stats.file_type().is_symlink() && stats.is_dir();
        if directory {
            std::os::windows::fs::symlink_dir(source, target)
        } else {
            std::fs::hard_link(source, target)
        }
    }
}

/// Fills the empty `folder` with links to `source`'s entries and an `AGENTS.md` holding the
/// user's own global instructions, then `text`. Links keep the user's edits live and send
/// OpenCode's own writes to their files. Ports Orca `writeOpenCodeInstructionsConfigDir`.
pub async fn write_instructions_config_dir(
    folder: &Path,
    source: Option<&Path>,
    text: &str,
) -> Result<()> {
    let folder = folder.to_path_buf();
    let source = source.map(ToOwned::to_owned);
    let text = text.to_owned();
    let worker_folder = folder.clone();
    let written = tokio::task::spawn_blocking(move || {
        write_config_dir(&worker_folder, source.as_deref(), &text)
    })
    .await
    .map_err(|error| storage_error(io::Error::other(error), &folder))?;
    written.map_err(|error| storage_error(error, &folder))
}

fn write_config_dir(folder: &Path, source: Option<&Path>, text: &str) -> io::Result<()> {
    // Followed: a dotfiles setup often links the whole config folder.
    let source = source.filter(|source| std::fs::metadata(source).is_ok_and(|info| info.is_dir()));
    let own = match source {
        Some(source) => std::fs::read(source.join(GLOBAL_INSTRUCTIONS_FILE))
            .ok()
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned()),
        None => None,
    };
    let combined = [own.as_deref().map(str::trim), Some(text)]
        .into_iter()
        .flatten()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    // Written before any link: an entry whose name folds onto it (`agents.md` on a
    // case-insensitive volume) then collides instead of sending this write into the user's file.
    write_private_exclusive(
        &folder.join(GLOBAL_INSTRUCTIONS_FILE),
        format!("{combined}\n").as_bytes(),
    )?;
    let Some(source) = source else {
        return Ok(());
    };
    for name in read_dir_names(source)? {
        if name == GLOBAL_INSTRUCTIONS_FILE {
            continue;
        }
        let error = match link_entry(&source.join(&name), &folder.join(&name)) {
            Ok(()) => continue,
            Err(error) => error,
        };
        let collides = error.kind() == io::ErrorKind::AlreadyExists;
        // Only the case-folded collision foreseen above is let through.
        let folds_onto_global = name.to_string_lossy().to_lowercase() == "agents.md";
        if !collides || !folds_onto_global {
            return Err(error);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn mode_of(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn the_config_folder_gate_flips_at_the_first_2_0() {
        assert!(!open_code_takes_config_dir_instructions(None));
        assert!(!open_code_takes_config_dir_instructions(Some("")));
        assert!(!open_code_takes_config_dir_instructions(Some("garbage")));
        assert!(!open_code_takes_config_dir_instructions(Some("1.18.31")));
        assert!(!open_code_takes_config_dir_instructions(Some("1.999.9")));
        assert!(!open_code_takes_config_dir_instructions(Some("2.0.0-rc.1")));
        assert!(open_code_takes_config_dir_instructions(Some("2.0.0")));
        assert!(open_code_takes_config_dir_instructions(Some("2.4.3")));
    }

    #[test]
    fn the_source_folder_is_the_users_own_then_the_xdg_one() {
        let env = |pairs: &[(&str, &str)]| {
            pairs
                .iter()
                .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                .collect::<BTreeMap<_, _>>()
        };
        assert_eq!(open_code_source_config_directory(&env(&[])), None);
        assert_eq!(
            open_code_source_config_directory(&env(&[("HOME", "/home/u")])).unwrap(),
            PathBuf::from("/home/u/.config/opencode")
        );
        assert_eq!(
            open_code_source_config_directory(&env(&[
                ("HOME", "/home/u"),
                ("XDG_CONFIG_HOME", "/xdg")
            ]))
            .unwrap(),
            PathBuf::from("/xdg/opencode")
        );
        // An empty one is no override.
        assert_eq!(
            open_code_source_config_directory(&env(&[
                ("HOME", "/home/u"),
                ("XDG_CONFIG_HOME", "  ")
            ]))
            .unwrap(),
            PathBuf::from("/home/u/.config/opencode")
        );
        assert_eq!(
            open_code_source_config_directory(&env(&[
                ("HOME", "/home/u"),
                ("OPENCODE_CONFIG_DIR", " /own/config ")
            ]))
            .unwrap(),
            PathBuf::from("/own/config")
        );
    }

    #[test]
    fn inline_config_is_read_as_strict_json_or_not_at_all() {
        assert_eq!(read_inline_config(None), Some(Map::new()));
        assert_eq!(read_inline_config(Some(" \n")), Some(Map::new()));
        assert_eq!(
            read_inline_config(Some(r#"{"model": "x", "instructions": []}"#)).unwrap()["model"],
            Value::String("x".to_string())
        );
        // JSONC, malformed or non-object content would be lost by a rewrite.
        for content in [
            "// comments\n{}",
            "{ \"a\": 1, }",
            "{ \"a\": 1",
            "[]",
            "null",
            "42",
            "\"text\"",
        ] {
            assert_eq!(read_inline_config(Some(content)), None, "{content:?}");
        }
    }

    #[test]
    fn the_instructions_file_goes_after_the_users_own_without_dropping_anything() {
        let file = "/data/acp-instructions/chat.md";
        assert_eq!(
            with_inline_instructions_file(None, file).unwrap(),
            r#"{"instructions":["/data/acp-instructions/chat.md"]}"#
        );
        let content =
            "{\"model\":\"x\",\"instructions\":[\"/u/own.md\",{\"nested\":true}],\"retries\":3}";
        let written: Value =
            serde_json::from_str(&with_inline_instructions_file(Some(content), file).unwrap())
                .unwrap();
        assert_eq!(
            written,
            serde_json::json!({
                "model": "x",
                "retries": 3,
                "instructions": ["/u/own.md", {"nested": true}, file],
            })
        );
        assert_eq!(
            with_inline_instructions_file(Some("{\"instructions\": []}"), file).unwrap(),
            r#"{"instructions":["/data/acp-instructions/chat.md"]}"#
        );
        // What cannot take the file without losing the user's configuration.
        assert_eq!(
            with_inline_instructions_file(Some("{\"instructions\": \"own.md\"}"), file),
            None
        );
        assert_eq!(
            with_inline_instructions_file(Some("{\"instructions\": null}"), file),
            None
        );
        assert_eq!(with_inline_instructions_file(Some("{ } // x"), file), None);
    }

    #[tokio::test]
    async fn a_private_config_folder_holds_the_users_global_instructions_then_the_text() {
        let home = tempfile::tempdir().unwrap();
        let source = home.path().join(".config").join("opencode");
        std::fs::create_dir_all(source.join("plugins")).unwrap();
        std::fs::write(source.join("AGENTS.md"), "  User global instructions.\n\n").unwrap();
        std::fs::write(source.join("opencode.json"), "{\"autoupdate\":false}").unwrap();
        std::fs::write(source.join("plugins").join("own.js"), "// plugin").unwrap();

        let data = tempfile::tempdir().unwrap();
        let folder = data
            .path()
            .join("acp-instructions-folders")
            .join("chat-launch");
        std::fs::create_dir_all(&folder).unwrap();
        write_instructions_config_dir(&folder, Some(&source), "PREAMBLE")
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(folder.join("AGENTS.md")).unwrap(),
            "User global instructions.\n\nPREAMBLE\n"
        );
        assert_eq!(mode_of(&folder.join("AGENTS.md")), PRIVATE_FILE_MODE);
        // Links to the rest of the user's own config: their edits stay live, and OpenCode's
        // writes reach their files.
        let names = read_dir_names(&folder).unwrap();
        assert_eq!(names.len(), 3, "{names:?}");
        assert_eq!(
            std::fs::read_link(folder.join("opencode.json")).unwrap(),
            source.join("opencode.json")
        );
        assert_eq!(
            std::fs::read_to_string(folder.join("opencode.json")).unwrap(),
            "{\"autoupdate\":false}"
        );
        std::fs::write(folder.join("plugins").join("own.js"), "// OpenCode's write").unwrap();
        assert_eq!(
            std::fs::read_to_string(source.join("plugins").join("own.js")).unwrap(),
            "// OpenCode's write"
        );
        // The user's own global instructions are untouched.
        assert_eq!(
            std::fs::read_to_string(source.join("AGENTS.md")).unwrap(),
            "  User global instructions.\n\n"
        );

        // Without a source folder there is only the instructions.
        let bare = data.path().join("bare");
        std::fs::create_dir_all(&bare).unwrap();
        write_instructions_config_dir(&bare, None, "PREAMBLE")
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(bare.join("AGENTS.md")).unwrap(),
            "PREAMBLE\n"
        );
        assert_eq!(
            read_dir_names(&bare).unwrap(),
            vec![OsString::from("AGENTS.md")]
        );
        // A source folder that is not there is no source.
        std::fs::create_dir_all(data.path().join("gone")).unwrap();
        write_instructions_config_dir(
            &data.path().join("gone"),
            Some(&data.path().join("nope")),
            "PREAMBLE",
        )
        .await
        .unwrap();
        assert_eq!(
            read_dir_names(&data.path().join("gone")).unwrap(),
            vec![OsString::from("AGENTS.md")]
        );
        // A user's global instructions that are blank add nothing.
        let blank = home.path().join("blank-source");
        std::fs::create_dir_all(&blank).unwrap();
        std::fs::write(blank.join("AGENTS.md"), "  \n\n").unwrap();
        std::fs::create_dir_all(data.path().join("blank")).unwrap();
        write_instructions_config_dir(&data.path().join("blank"), Some(&blank), "PREAMBLE")
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(data.path().join("blank").join("AGENTS.md")).unwrap(),
            "PREAMBLE\n"
        );
        // A folder that is not there to be filled is an error, and nothing is made for it.
        assert!(
            write_instructions_config_dir(
                &data.path().join("never").join("x"),
                Some(&source),
                "PREAMBLE"
            )
            .await
            .is_err()
        );
        assert!(!data.path().join("never").exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn only_a_case_folded_collision_is_tolerated() {
        let home = tempfile::tempdir().unwrap();
        let source = home.path().join("opencode");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("agents.md"), "folds onto AGENTS.md").unwrap();
        std::fs::write(source.join("opencode.json"), "{}").unwrap();
        let data = tempfile::tempdir().unwrap();
        let folder = data.path().join("launch");
        std::fs::create_dir_all(&folder).unwrap();
        write_instructions_config_dir(&folder, Some(&source), "text")
            .await
            .unwrap();
        assert!(folder.join("agents.md").symlink_metadata().is_ok());

        // A name that took another entry's place is not the foreseen collision.
        std::fs::create_dir_all(data.path().join("taken")).unwrap();
        std::fs::write(data.path().join("taken").join("opencode.json"), "mine").unwrap();
        let error =
            write_instructions_config_dir(&data.path().join("taken"), Some(&source), "text")
                .await
                .unwrap_err();
        assert!(
            matches!(error, crate::error::AcpError::Storage(_)),
            "{error:?}"
        );
        assert_eq!(
            std::fs::read_to_string(data.path().join("taken").join("opencode.json")).unwrap(),
            "mine"
        );
        // The case-folded one is let through where the entry really collides.
        let folded = data.path().join("folded");
        std::fs::create_dir_all(&folded).unwrap();
        std::fs::write(folded.join("agents.md"), "mine too").unwrap();
        write_instructions_config_dir(&folded, Some(&source), "text")
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(folded.join("agents.md")).unwrap(),
            "mine too"
        );
        assert_eq!(
            std::fs::read_link(folded.join("opencode.json")).unwrap(),
            source.join("opencode.json")
        );
    }
}
