//! External CLI version parsing, comparison, and probing.
//!
//! Ports Orca's `app-version` helpers (`compareAppVersions`,
//! `hasReachedAppVersion`), its per-agent release-line floors
//! (`agentCliMinimumVersion`), and the `agent-cli-version-probe` that gates
//! launch-time behavior — dynamic skill roots, an own-MCP loader, an
//! instruction channel — on the installed CLI's version.
//!
//! CLI `--version` output is loosely formatted (`v1.2.3`, `1.5.30-nightly`,
//! `devin 3000.14.30821`, Cursor's calendar builds `2026.10.21`), so parsing
//! is tolerant; every gate *fails closed*: a version that cannot be read
//! never enables a feature that requires a minimum release.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::sync::Mutex;

/// How long a `<cli> --version` probe may take (`npx`-shimmed CLIs can be slow).
pub const VERSION_PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// A parsed CLI version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliVersion {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    /// Prerelease tag (`rc.5`, `beta.1`); a prerelease sorts before its release.
    pub pre: Option<String>,
    /// The version text as first read from the CLI, without a leading `v`.
    pub raw: String,
}

impl CliVersion {
    /// Parse a version out of `raw`: an optional `v`, two to four numeric
    /// components, and an optional `-prerelease`. Surrounding text is
    /// ignored, so `codex-cli 0.48.0` and `1.5.30-nightly` both read; a bare
    /// number (`24`) does not, since a `--version` line often carries others.
    pub fn parse(raw: &str) -> Option<Self> {
        let text = raw.trim().trim_start_matches(['v', 'V']);
        let mut parts = text.split(['-', '+']);
        let numbers = parts.next()?;
        let mut pieces = numbers.split('.');
        let mut nums = [0u64; 3];
        let mut count = 0;
        for slot in &mut nums {
            let Some(piece) = pieces.next() else {
                break;
            };
            if piece.is_empty() || !piece.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            *slot = piece.parse().ok()?;
            count += 1;
        }
        if count < 2 {
            return None;
        }
        // A fourth component (`1.2.3.4`) decides nothing: the first three do,
        // but it must be numeric for the text to be a version at all.
        if pieces
            .next()
            .is_some_and(|piece| !piece.is_empty() && !piece.bytes().all(|b| b.is_ascii_digit()))
        {
            return None;
        }
        let pre = text
            .split_once('-')
            .map(|(_, rest)| rest.split('+').next().unwrap_or(rest).to_string())
            .filter(|pre| !pre.is_empty());
        Some(Self {
            major: nums[0],
            minor: nums[1],
            patch: nums[2],
            pre,
            raw: text.split('+').next().unwrap_or(text).to_string(),
        })
    }

    fn compare_pre(&self, other: &Self) -> Ordering {
        match (&self.pre, &other.pre) {
            (None, None) => Ordering::Equal,
            // A prerelease sorts before the release it leads up to.
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (Some(left), Some(right)) => compare_prerelease(left, right),
        }
    }
}

impl PartialOrd for CliVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for CliVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| self.compare_pre(other))
    }
}

/// Semver prerelease ordering: dot-separated identifiers, numeric ones
/// compare numerically and sort below alphanumeric ones, a shorter prefix
/// sorts first.
fn compare_prerelease(left: &str, right: &str) -> Ordering {
    let mut left_parts = left.split('.');
    let mut right_parts = right.split('.');
    loop {
        match (left_parts.next(), right_parts.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(a), Some(b)) => {
                let ordering = match (a.parse::<u64>(), b.parse::<u64>()) {
                    (Ok(x), Ok(y)) => x.cmp(&y),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => a.cmp(b),
                };
                if ordering != Ordering::Equal {
                    return ordering;
                }
            }
        }
    }
}

/// Order two version strings; `None` when either does not read as a version.
pub fn compare_versions(left: &str, right: &str) -> Option<Ordering> {
    Some(CliVersion::parse(left)?.cmp(&CliVersion::parse(right)?))
}

/// Whether `version` has reached `floor`. False when either cannot be read,
/// so an unreadable version never satisfies a gate.
pub fn has_reached(version: &str, floor: &str) -> bool {
    compare_versions(version, floor).is_some_and(|ordering| ordering != Ordering::Less)
}

/// Why a CLI is too old to launch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TooOld {
    pub installed: String,
    pub floor: String,
}

/// The floor an installed release must reach, given per-release-line floors
/// (Orca's `agentCliMinimumVersion`).
///
/// Floors name verified releases; the one on the installed version's major
/// line applies (`['1.18.31', '2.0.14']`: a 1.x needs 1.18.31, a 2.x needs
/// 2.0.14). A newer line with no floor passes; a version older than every
/// floor's line is held to the lowest one.
pub fn release_line_floor<'a>(
    installed: &str,
    floors: &[&'a str],
) -> Result<Option<&'a str>, TooOld> {
    if floors.is_empty() {
        return Ok(None);
    }
    let Some(installed_version) = CliVersion::parse(installed) else {
        // Unknown: the launch gate has nothing to compare, so nothing is refused.
        return Ok(None);
    };
    let parsed: Vec<(&'a str, CliVersion)> = floors
        .iter()
        .filter_map(|floor| Some((*floor, CliVersion::parse(floor)?)))
        .collect();
    let on_line = parsed
        .iter()
        .filter(|(_, version)| version.major == installed_version.major)
        .max_by_key(|(_, version)| (version.minor, version.patch));
    match on_line {
        Some((floor, floor_version)) => {
            if installed_version < *floor_version {
                Err(TooOld {
                    installed: installed.to_string(),
                    floor: floor.to_string(),
                })
            } else {
                Ok(Some(floor))
            }
        }
        None => {
            let lowest = parsed.iter().min_by_key(|(_, version)| version.major);
            match lowest {
                // A newer release line than any floor names.
                Some((_, version)) if version.major < installed_version.major => Ok(None),
                Some((floor, _)) => Err(TooOld {
                    installed: installed.to_string(),
                    floor: floor.to_string(),
                }),
                None => Ok(None),
            }
        }
    }
}

/// The first `major.minor[.patch][-pre]` in a `--version` output line.
///
/// A bare number (`Node 24`) is not a version; at least two components must
/// follow each other.
pub fn extract_version_text(output: &str) -> Option<&str> {
    let bytes = output.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        if !bytes[at].is_ascii_digit() {
            at += 1;
            continue;
        }
        // A digit run that is part of a word (`x1`, `beta2`) is not a version;
        // a leading `v` (`v1.2.3`) is.
        if at > 0
            && (bytes[at - 1].is_ascii_alphanumeric() || bytes[at - 1] == b'_')
            && !(matches!(bytes[at - 1], b'v' | b'V')
                && (at == 1 || !(bytes[at - 2].is_ascii_alphanumeric() || bytes[at - 2] == b'_')))
        {
            at += 1;
            continue;
        }
        let mut end = at;
        let mut components = 0;
        loop {
            while end < bytes.len() && bytes[end].is_ascii_digit() {
                end += 1;
            }
            components += 1;
            if end < bytes.len()
                && bytes[end] == b'.'
                && bytes.get(end + 1).is_some_and(|b| b.is_ascii_digit())
            {
                end += 1;
            } else {
                break;
            }
        }
        if components >= 2 {
            // An optional prerelease (`-rc.5`) belongs to the version.
            if end < bytes.len() && bytes[end] == b'-' {
                let mut pre_end = end + 1;
                while pre_bytes_contains(bytes.get(pre_end)) {
                    pre_end += 1;
                }
                if pre_end > end + 1 {
                    end = pre_end;
                }
            }
            return Some(&output[at..end]);
        }
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            end += 1;
        }
        at = end.max(at + 1);
    }
    None
}

fn pre_bytes_contains(byte: Option<&u8>) -> bool {
    byte.is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'.' || *b == b'_')
}

/// One cached probe: what was read, and of which binary.
#[derive(Debug, Clone)]
struct CachedProbe {
    /// The binary's modification time and size; a reinstalled CLI is probed again.
    stamp: Option<(i64, u64)>,
    args: Vec<String>,
    version: Option<String>,
}

/// Cache of `--version` answers keyed by resolved program path.
///
/// Launches that need a version to decide skill roots or an own-MCP loader
/// would otherwise start the CLI twice per session; the binary's mtime and
/// size invalidate the answer when it is upgraded.
#[derive(Default)]
pub struct VersionCache {
    probes: Mutex<HashMap<PathBuf, CachedProbe>>,
}

impl VersionCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Forget every cached answer (a new daemon run, or after `PATH` changed).
    pub async fn clear(&self) {
        self.probes.lock().await.clear();
    }

    /// Read the CLI's version, probing at most once per binary build.
    ///
    /// `args` precede `--version` (Hermes answers `hermes acp --version`);
    /// `env` overlays the daemon's environment, as the harness spawn does.
    pub async fn version_of(
        &self,
        program: &Path,
        args: &[String],
        cwd: &Path,
        env: &std::collections::BTreeMap<String, String>,
    ) -> Option<String> {
        let stamp = std::fs::metadata(program).ok().and_then(|meta| {
            meta.modified()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|since| (since.as_secs() as i64, meta.len()))
        });
        {
            let probes = self.probes.lock().await;
            if let Some(cached) = probes.get(program)
                && cached.args == args
                && cached.stamp == stamp
            {
                return cached.version.clone();
            }
        }
        let version = probe_cli_version(program, args, cwd, env).await;
        self.probes.lock().await.insert(
            program.to_path_buf(),
            CachedProbe {
                stamp,
                args: args.to_vec(),
                version: version.clone(),
            },
        );
        version
    }
}

/// Run `<program> [args] --version` and read the version it prints.
///
/// `env` overlays the daemon's own environment, exactly as a harness launch
/// does, so a CLI answered under one `HOME` is probed under the same.
pub async fn probe_cli_version(
    program: &Path,
    args: &[String],
    cwd: &Path,
    env: &std::collections::BTreeMap<String, String>,
) -> Option<String> {
    let work_dir = if cwd.is_dir() { cwd } else { Path::new(".") };
    let mut command = tokio::process::Command::new(program);
    command
        .args(args)
        .arg("--version")
        .current_dir(work_dir)
        .env_remove("AUTONOMICS_STRUCTURED_SESSION")
        .env_remove("AUTONOMICS_ACP_DIRECT_MCP_AGENT")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for (key, value) in env {
        command.env(key, value);
    }
    let output = tokio::time::timeout(VERSION_PROBE_TIMEOUT, command.output()).await;
    let output = match output {
        Ok(Ok(output)) => output,
        _ => return None,
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    extract_version_text(&stdout)
        .or_else(|| extract_version_text(&stderr))
        .map(ToOwned::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tolerant_cli_versions() {
        let strict = CliVersion::parse("1.5.30").unwrap();
        assert_eq!((strict.major, strict.minor, strict.patch), (1, 5, 30));
        assert_eq!(
            CliVersion::parse("v0.68.0"),
            Some(CliVersion::parse("0.68.0").unwrap())
        );
        assert_eq!(CliVersion::parse("3000.14.30821").unwrap().major, 3000);
        assert_eq!(CliVersion::parse("2026.10.21").unwrap().major, 2026);
        let pre = CliVersion::parse("0.2.2-rc.5").unwrap();
        assert_eq!(pre.pre.as_deref(), Some("rc.5"));
        assert!(
            CliVersion::parse("24").is_none(),
            "a bare number is not a version"
        );
        assert!(CliVersion::parse("").is_none());
        assert!(CliVersion::parse("nightly").is_none());
    }

    #[test]
    fn compares_like_orca_app_version() {
        assert!(has_reached("1.0.44", "1.0.44"));
        assert!(has_reached("1.0.92", "1.0.44"));
        assert!(!has_reached("1.0.43", "1.0.44"));
        assert!(has_reached("2.0.14", "2.0.14"));
        assert!(!has_reached("2.0.9", "2.0.14"));
        // A prerelease of the floor release has not reached it.
        assert!(!has_reached("2.0.14-rc.1", "2.0.14"));
        assert!(has_reached("2.0.15-beta", "2.0.14"));
        // Unreadable versions fail closed.
        assert!(!has_reached("", "1.0.0"));
        assert!(!has_reached("1.0.0", "later"));
        // Calendar and four-component builds compare numerically.
        assert!(has_reached("2026.10.22", "2026.10.21"));
        assert!(has_reached("3.1.2", "3.1"));
    }

    #[test]
    fn omp_plugin_skill_window_is_half_open() {
        // OMP 18.1.5–18.1.8 accept `--plugin-dir` but skip its skills.
        let skipped =
            |version: &str| has_reached(version, "18.1.5") && !has_reached(version, "18.1.9");
        assert!(!skipped("18.1.4"));
        assert!(skipped("18.1.5"));
        assert!(skipped("18.1.8"));
        assert!(!skipped("18.1.9"));
        assert!(!skipped("18.2.0"));
    }

    #[test]
    fn release_line_floor_applies_per_major() {
        let floors = ["1.18.31", "2.0.14"];
        assert_eq!(release_line_floor("1.18.31", &floors), Ok(Some("1.18.31")));
        assert_eq!(release_line_floor("1.19.0", &floors), Ok(Some("1.18.31")));
        assert_eq!(release_line_floor("2.0.14", &floors), Ok(Some("2.0.14")));
        assert_eq!(release_line_floor("3.1.0", &floors), Ok(None));
        assert_eq!(
            release_line_floor("1.18.30", &floors),
            Err(TooOld {
                installed: "1.18.30".into(),
                floor: "1.18.31".into()
            })
        );
        // Below every named line: held to the lowest floor.
        assert_eq!(
            release_line_floor("0.9.0", &floors),
            Err(TooOld {
                installed: "0.9.0".into(),
                floor: "1.18.31".into()
            })
        );
        // opencode2 accepts only the 2.x line.
        assert!(release_line_floor("1.20.0", &["2.0.14"]).is_err());
        // Nothing to check against.
        assert_eq!(release_line_floor("garbage", &floors), Ok(None));
        assert_eq!(release_line_floor("0.0.1", &[]), Ok(None));
    }

    #[test]
    fn extracts_version_from_version_output() {
        assert_eq!(extract_version_text("1.5.30\n"), Some("1.5.30"));
        assert_eq!(extract_version_text("codex-cli 0.48.0"), Some("0.48.0"));
        assert_eq!(
            extract_version_text("v2.1.0-beta.3\n"),
            Some("2.1.0-beta.3")
        );
        assert_eq!(
            extract_version_text("devin version 3000.14.30821"),
            Some("3000.14.30821")
        );
        assert_eq!(extract_version_text("Node 24\n1.2.3"), Some("1.2.3"));
        assert_eq!(extract_version_text("build42 x1"), None);
        assert_eq!(extract_version_text(""), None);
    }

    #[tokio::test]
    async fn probes_a_real_binary_and_caches_it() {
        let cache = VersionCache::new();
        let env = std::collections::BTreeMap::new();
        let dir = tempfile::tempdir().unwrap();
        // `sh --version` prints "Bash version x.y.z" (or bash's own version) on stderr.
        let sh = PathBuf::from("/bin/sh");
        if !sh.exists() {
            return;
        }
        let first = cache.version_of(&sh, &[], dir.path(), &env).await;
        let second = cache.version_of(&sh, &[], dir.path(), &env).await;
        assert_eq!(first, second);
        if let Some(version) = first {
            assert!(CliVersion::parse(&version).is_some(), "read `{version}`");
        }
        // A missing binary answers nothing, and is not cached as a version.
        assert!(
            cache
                .version_of(Path::new("/nonexistent/cli-x"), &[], dir.path(), &env)
                .await
                .is_none()
        );
    }
}
