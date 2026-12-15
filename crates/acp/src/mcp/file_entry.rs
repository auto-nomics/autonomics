//! The entry Autonomics keeps for one of its servers in a harness's own MCP
//! file (Orca `mcp-agent-file-entry`): this app's CLI by absolute path,
//! running `autonomics mcp connect`, pinned to this Autonomics's state folder
//! so a second install (or a development build beside the installed one)
//! answers for its own list.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sha2::Digest;

/// The env var that pins an entry to one Autonomics install: its state folder.
/// The bridge resolves the daemon's address and token from it.
pub const INSTANCE_ENV: &str = "AUTONOMICS_STATE_DIR";

/// The env var a wrapped Antigravity stdio server's target arrives in.
pub const MCP_STDIO_TARGET_ENV: &str = "AUTONOMICS_MCP_STDIO_TARGET";

/// The entry Orca — here Autonomics — keeps in a harness's MCP file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
}

/// The Autonomics instance the entries belong to: its state folder and its
/// CLI launcher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileInstance {
    pub state_dir: PathBuf,
    /// The absolute path of the `autonomics` binary; `None` when it cannot be
    /// found, so no entry can be written.
    pub launcher: Option<PathBuf>,
}

impl FileInstance {
    /// The entry for the host-list server `server_id`, on for `agent`.
    pub fn entry(&self, server_id: &str, agent: &str, windows_cmd_shim: bool) -> FileEntry {
        let args = vec![
            "mcp".to_string(),
            "connect".to_string(),
            server_id.to_string(),
            "--agent".to_string(),
            agent.to_string(),
        ];
        let env = BTreeMap::from([(
            INSTANCE_ENV.to_string(),
            self.state_dir.display().to_string(),
        )]);
        let launcher = self
            .launcher
            .as_ref()
            .map(|launcher| launcher.display().to_string())
            .unwrap_or_default();
        // A development build's launcher may be a `.cmd` script, which the
        // agents can only start through cmd.
        if windows_cmd_shim {
            FileEntry {
                command: "cmd".into(),
                args: [
                    "/c".to_string(),
                    launcher,
                    args[0].clone(),
                    args[1].clone(),
                    args[2].clone(),
                    args[3].clone(),
                    args[4].clone(),
                ]
                .to_vec(),
                env,
            }
        } else {
            FileEntry {
                command: launcher,
                args,
                env,
            }
        }
    }
}

fn instance_hash(state_dir: &Path) -> String {
    let digest = sha2::Sha256::digest(state_dir.to_string_lossy().as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// The entry's name: the server's, then this Autonomics's state folder by
/// name and a short hash of its full path (`linear-autonomics-3f2a1c`), so
/// two installs on one machine never claim one name, even two whose folders
/// are both called `autonomics`.
pub fn entry_name(server_name: &str, state_dir: &Path) -> String {
    format!("{server_name}{}", entry_suffix(state_dir))
}

fn entry_suffix(state_dir: &Path) -> String {
    let folder: String = state_dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
        .to_lowercase()
        .chars()
        .map(|ch| {
            if ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_' || ch == '-' {
                ch
            } else {
                '-'
            }
        })
        .collect();
    let folder: String = folder.chars().take(24).collect();
    format!(
        "-{}-{}",
        if folder.is_empty() {
            "autonomics"
        } else {
            &folder
        },
        instance_hash(state_dir).chars().take(6).collect::<String>()
    )
}

/// The host server an entry this Autonomics wrote stands for, by name; `None`
/// for anyone else's entry.
pub fn host_server_name_of_entry(
    entry_name: &str,
    entry_env: Option<&BTreeMap<String, String>>,
    state_dir: &Path,
) -> Option<String> {
    let pinned = entry_env.and_then(|env| env.get(INSTANCE_ENV))?;
    if pinned != &state_dir.to_string_lossy() {
        return None;
    }
    let suffix = entry_suffix(state_dir);
    entry_name.strip_suffix(&suffix).map(ToOwned::to_owned)
}

/// Where this Autonomics holds a harness's file while it decides whether it
/// can delete it.
pub fn held_path(path: &Path, state_dir: &Path) -> PathBuf {
    let tag: String = instance_hash(state_dir).chars().take(12).collect();
    PathBuf::from(format!("{}.autonomics-held-{tag}", path.display()))
}

/// The marker lines around this Autonomics's block in a TOML file.
pub fn toml_markers(state_dir: &Path) -> (String, String) {
    let tag: String = instance_hash(state_dir).chars().take(12).collect();
    (
        format!("# BEGIN AUTONOMICS MCP SERVERS {tag}"),
        format!("# END AUTONOMICS MCP SERVERS {tag}"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_names_pin_one_install_and_map_back_to_their_server() {
        let home = Path::new("/home/u/.autonomics");
        let dev = Path::new("/home/u/.autonomics-dev");
        let name = entry_name("linear", home);
        // As Orca's: a dot-folder's name keeps its leading dash.
        assert!(name.starts_with("linear--autonomics-"), "{name}");
        assert!(entry_name("linear", Path::new("/state")).starts_with("linear-state-"));
        let other = entry_name("linear", dev);
        assert_ne!(name, other);
        let env = BTreeMap::from([(INSTANCE_ENV.to_string(), home.display().to_string())]);
        assert_eq!(
            host_server_name_of_entry(&name, Some(&env), home),
            Some("linear".into())
        );
        // Another install's entry, or one renamed by the user, is not this one's.
        assert_eq!(host_server_name_of_entry(&other, Some(&env), home), None);
        assert_eq!(host_server_name_of_entry(&name, None, home), None);
        let foreign_env = BTreeMap::from([(INSTANCE_ENV.to_string(), dev.display().to_string())]);
        assert_eq!(
            host_server_name_of_entry(&name, Some(&foreign_env), home),
            None
        );
        assert_eq!(
            entry_name("x", Path::new("/")).split('-').count(),
            3,
            "a state folder with no name of its own still reads `<server>-autonomics-<hash>`"
        );
    }

    #[test]
    fn an_entry_runs_this_installs_cli_with_its_state_folder() {
        let instance = FileInstance {
            state_dir: PathBuf::from("/state"),
            launcher: Some(PathBuf::from("/usr/bin/autonomics")),
        };
        let entry = instance.entry("abcd1234", "grok", false);
        assert_eq!(entry.command, "/usr/bin/autonomics");
        assert_eq!(
            entry.args,
            ["mcp", "connect", "abcd1234", "--agent", "grok"]
        );
        assert_eq!(
            entry.env.get(INSTANCE_ENV).map(String::as_str),
            Some("/state")
        );
        let shim = instance.entry("abcd1234", "grok", true);
        assert_eq!(shim.command, "cmd");
        assert_eq!(&shim.args[..3], &["/c", "/usr/bin/autonomics", "mcp"]);
        let (start, end) = toml_markers(Path::new("/state"));
        assert!(start.starts_with("# BEGIN AUTONOMICS MCP SERVERS "));
        assert!(end.starts_with("# END AUTONOMICS MCP SERVERS "));
        assert_ne!(start, toml_markers(Path::new("/other")).0);
    }
}
