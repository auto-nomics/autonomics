//! Gateway-owned package runners. A version stays active until a verified
//! replacement is atomically selected.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use arc_swap::ArcSwap;
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::adapter_version::{AdapterRunner, stable_version};
use crate::deployment::BinaryArtifact;
use crate::error::{AcpError, Result};
use crate::types::HarnessInput;
use crate::version::probe_cli_version;

const NODE_INDEX: &str = "https://nodejs.org/dist/index.json";
const UV_LATEST: &str = "https://api.github.com/repos/astral-sh/uv/releases/latest";
const CACHE_TTL: Duration = Duration::from_secs(300);
const RUNNERS: [AdapterRunner; 2] = [AdapterRunner::Npx, AdapterRunner::Uvx];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct RunnerStatus {
    pub runner: AdapterRunner,
    pub supported: bool,
    pub system_available: bool,
    pub installed: Option<RunnerVersion>,
    pub previous: Option<RunnerVersion>,
    pub revision: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct RunnerVersion {
    /// The Node.js or uv distribution release.
    pub release: String,
    /// The version actually reported by npx or uvx.
    pub runner_version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct RunnerOffer {
    pub current: RunnerStatus,
    pub release: String,
    pub update_available: bool,
}

#[derive(Clone, Serialize, Deserialize)]
struct Install {
    version: RunnerVersion,
    program: PathBuf,
}

#[derive(Default, Clone, Serialize, Deserialize)]
struct Selection {
    active: Option<Install>,
    previous: Option<Install>,
    revision: u64,
}

#[derive(Clone)]
struct Release {
    version: String,
    artifact: BinaryArtifact,
}

pub struct RunnerManager {
    root: PathBuf,
    selection: ArcSwap<BTreeMap<AdapterRunner, Selection>>,
    changes: Mutex<()>,
    offers: Mutex<BTreeMap<AdapterRunner, (Instant, Release)>>,
    http: reqwest::Client,
}

impl RunnerManager {
    pub(crate) fn new(root: PathBuf) -> Result<Self> {
        let selection = match std::fs::read(root.join("selection.json")) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(state_error)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(error) => return Err(state_error(error)),
        };
        let http = reqwest::Client::builder()
            .user_agent(concat!("autonomics-acp/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(15))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(release_error)?;
        Ok(Self {
            root,
            selection: ArcSwap::from_pointee(selection),
            changes: Mutex::new(()),
            offers: Mutex::default(),
            http,
        })
    }

    pub(crate) fn supported(runner: AdapterRunner) -> bool {
        platform(runner).is_some()
    }

    pub(crate) fn available(&self, runner: AdapterRunner) -> bool {
        self.active(runner).is_some() || system_runner(runner)
    }

    fn usable(&self, runner: AdapterRunner, install: &Install) -> bool {
        install.program.starts_with(&self.root)
            && install.program.is_file()
            && match runner {
                AdapterRunner::Npx => npx_entry(&install.program).is_file(),
                AdapterRunner::Uvx => uv_entry(&install.program).is_file(),
            }
    }

    fn active(&self, runner: AdapterRunner) -> Option<Install> {
        self.selection
            .load()
            .get(&runner)?
            .active
            .as_ref()
            .filter(|install| self.usable(runner, install))
            .cloned()
    }

    pub fn status(&self, runner: AdapterRunner) -> RunnerStatus {
        let selection = self.selection.load();
        let selected = selection.get(&runner);
        let version = |install: Option<&Install>| {
            install
                .filter(|install| self.usable(runner, install))
                .map(|install| install.version.clone())
        };
        RunnerStatus {
            runner,
            supported: Self::supported(runner),
            system_available: system_runner(runner),
            installed: version(selected.and_then(|item| item.active.as_ref())),
            previous: version(selected.and_then(|item| item.previous.as_ref())),
            revision: selected.map_or(0, |item| item.revision),
        }
    }

    pub fn list(&self) -> Vec<RunnerStatus> {
        RUNNERS
            .into_iter()
            .map(|runner| self.status(runner))
            .collect()
    }

    pub async fn check(&self, runner: AdapterRunner) -> Result<RunnerOffer> {
        let release = self.latest(runner).await?;
        let current = self.status(runner);
        let update_available = current
            .installed
            .as_ref()
            .and_then(|installed| stable_version(&installed.release))
            .is_none_or(|installed| {
                stable_version(&release.version).is_some_and(|version| version > installed)
            });
        Ok(RunnerOffer {
            current,
            release: release.version,
            update_available,
        })
    }

    pub async fn install(
        &self,
        runner: AdapterRunner,
        revision: u64,
        version: &str,
    ) -> Result<RunnerStatus> {
        if stable_version(version).is_none() {
            return Err(AcpError::InvalidConfig(
                "expected an exact stable runner release".into(),
            ));
        }
        let _guard = self.changes.lock().await;
        let current = self.status(runner);
        if current
            .installed
            .as_ref()
            .is_some_and(|installed| installed.release == version)
        {
            return Ok(current);
        }
        if current.revision != revision {
            return Err(stale());
        }
        let release = self.latest(runner).await?;
        if release.version != version
            || current.installed.as_ref().is_some_and(|installed| {
                stable_version(&installed.release) >= stable_version(version)
            })
        {
            return Err(AcpError::Conflict(
                "runner release changed; check again".into(),
            ));
        }
        self.select(runner, release, revision).await
    }

    pub(crate) async fn ensure(&self, input: &HarnessInput) -> Result<()> {
        let Some(runner) = AdapterRunner::from_command(&input.command) else {
            return Ok(());
        };
        if self.available(runner) {
            return Ok(());
        }
        let _guard = self.changes.lock().await;
        if !self.available(runner) {
            let release = self.latest(runner).await?;
            let revision = self.status(runner).revision;
            self.select(runner, release, revision).await?;
        }
        Ok(())
    }

    async fn select(
        &self,
        runner: AdapterRunner,
        release: Release,
        revision: u64,
    ) -> Result<RunnerStatus> {
        let program = release
            .artifact
            .install(&self.root, runner.command(), &release.version)
            .await?;
        let version = verify(runner, &program, &release.version).await?;
        self.save(
            runner,
            Selection {
                active: Some(Install { version, program }),
                previous: self.active(runner),
                revision: revision + 1,
            },
        )?;
        Ok(self.status(runner))
    }

    pub async fn restore(&self, runner: AdapterRunner, revision: u64) -> Result<RunnerStatus> {
        let _guard = self.changes.lock().await;
        let selection = self.selection.load_full();
        let selected = selection.get(&runner).ok_or_else(stale)?;
        if selected.revision != revision {
            return Err(stale());
        }
        let previous = selected
            .previous
            .as_ref()
            .filter(|install| self.usable(runner, install))
            .ok_or_else(|| AcpError::Conflict("no previous runner release is available".into()))?;
        let version = verify(runner, &previous.program, &previous.version.release).await?;
        self.save(
            runner,
            Selection {
                active: Some(Install {
                    version,
                    program: previous.program.clone(),
                }),
                previous: None,
                revision: revision + 1,
            },
        )?;
        Ok(self.status(runner))
    }

    fn save(&self, runner: AdapterRunner, selected: Selection) -> Result<()> {
        use std::io::Write;
        let mut next = self.selection.load().as_ref().clone();
        next.insert(runner, selected);
        std::fs::create_dir_all(&self.root).map_err(state_error)?;
        let mut file = tempfile::NamedTempFile::new_in(&self.root).map_err(state_error)?;
        serde_json::to_writer(file.as_file_mut(), &next).map_err(state_error)?;
        file.as_file_mut().flush().map_err(state_error)?;
        file.as_file().sync_all().map_err(state_error)?;
        file.persist(self.root.join("selection.json"))
            .map_err(state_error)?;
        self.selection.store(Arc::new(next));
        Ok(())
    }

    /// Resolve only bare runner commands. Existing absolute executables are
    /// explicitly chosen by the harness configuration.
    pub(crate) fn prepare(&self, input: &mut HarnessInput) -> Result<()> {
        let Some(runner) = AdapterRunner::from_command(&input.command) else {
            return Ok(());
        };
        let Some(install) = self.active(runner) else {
            if cfg!(windows)
                && let Some(program) = system_runner_path(runner)
            {
                input.command = program
                    .into_os_string()
                    .into_string()
                    .map_err(|_| AcpError::InvalidConfig("runner path is not UTF-8".into()))?;
            }
            return Ok(());
        };
        let directory = install
            .program
            .parent()
            .ok_or_else(|| AcpError::InvalidConfig("missing runner program directory".into()))?;
        let is_path = |key: &str| {
            if cfg!(windows) {
                key.eq_ignore_ascii_case("PATH")
            } else {
                key == "PATH"
            }
        };
        let path_key = input
            .env
            .keys()
            .find(|key| is_path(key))
            .cloned()
            .unwrap_or_else(|| "PATH".into());
        let inherited = if let Some(path) = input.env.get(&path_key) {
            Some(std::ffi::OsString::from(path))
        } else if input.env_remove.iter().any(|key| is_path(key)) {
            None
        } else {
            std::env::var_os("PATH")
        };
        let paths = std::iter::once(directory.to_path_buf()).chain(
            inherited
                .as_ref()
                .into_iter()
                .flat_map(std::env::split_paths),
        );
        let path = std::env::join_paths(paths)
            .map_err(|error| AcpError::InvalidConfig(error.to_string()))?;
        let utf8 = |path: &Path| {
            path.to_str()
                .map(str::to_owned)
                .ok_or_else(|| AcpError::InvalidConfig("runner path is not UTF-8".into()))
        };
        if runner == AdapterRunner::Npx {
            input.args.insert(0, utf8(&npx_entry(&install.program))?);
        }
        input.command = utf8(&install.program)?;
        input.env.insert(path_key, utf8(Path::new(&path))?);
        Ok(())
    }

    async fn latest(&self, runner: AdapterRunner) -> Result<Release> {
        let target = platform(runner).ok_or_else(|| {
            AcpError::InvalidConfig("runner has no managed release for this platform".into())
        })?;
        if let Some((time, release)) = self.offers.lock().await.get(&runner)
            && time.elapsed() < CACHE_TTL
        {
            return Ok(release.clone());
        }
        let release = match runner {
            AdapterRunner::Npx => self.node_release(target).await?,
            AdapterRunner::Uvx => self.uv_release(target).await?,
        };
        self.offers
            .lock()
            .await
            .insert(runner, (Instant::now(), release.clone()));
        Ok(release)
    }

    async fn get(&self, url: &str) -> Result<reqwest::Response> {
        let response = self.http.get(url).send().await.map_err(release_error)?;
        if !response.status().is_success() {
            return Err(AcpError::Process(format!(
                "runner release source returned HTTP {}",
                response.status().as_u16()
            )));
        }
        Ok(response)
    }

    async fn node_release(&self, target: &str) -> Result<Release> {
        let index: Vec<NodeRelease> = self
            .get(NODE_INDEX)
            .await?
            .json()
            .await
            .map_err(release_error)?;
        let (version, root, archive) =
            node_candidate(&index, target).ok_or_else(missing_release)?;
        let url = format!("https://nodejs.org/dist/v{version}");
        let checksums = self
            .get(&format!("{url}/SHASUMS256.txt"))
            .await?
            .text()
            .await
            .map_err(release_error)?;
        let digest = find_checksum(&checksums, &archive).ok_or_else(missing_release)?;
        let executable = if cfg!(windows) {
            format!("{root}/node.exe")
        } else {
            format!("{root}/bin/node")
        };
        release(
            version,
            &format!("{url}/{archive}"),
            digest,
            &executable,
            !cfg!(windows),
        )
    }

    async fn uv_release(&self, target: &str) -> Result<Release> {
        let published: UvRelease = self
            .get(UV_LATEST)
            .await?
            .json()
            .await
            .map_err(release_error)?;
        let version = published
            .tag_name
            .strip_prefix('v')
            .unwrap_or(&published.tag_name);
        if stable_version(version).is_none() {
            return Err(missing_release());
        }
        let root = format!("uv-{target}");
        let suffix = if cfg!(windows) { "zip" } else { "tar.gz" };
        let archive = format!("{root}.{suffix}");
        let url = format!(
            "https://github.com/astral-sh/uv/releases/download/{}/{archive}",
            published.tag_name
        );
        let asset = published
            .assets
            .iter()
            .find(|asset| asset.name == archive && asset.browser_download_url == url)
            .ok_or_else(missing_release)?;
        let executable = if cfg!(windows) {
            "uvx.exe".to_owned()
        } else {
            format!("{root}/uvx")
        };
        release(
            version,
            &url,
            asset.digest.as_deref().ok_or_else(missing_release)?,
            &executable,
            false,
        )
    }
}

fn system_runner(runner: AdapterRunner) -> bool {
    system_runner_path(runner).is_some()
}

fn system_runner_path(runner: AdapterRunner) -> Option<PathBuf> {
    let executable = if cfg!(windows) {
        match runner {
            AdapterRunner::Npx => "npx.cmd",
            AdapterRunner::Uvx => "uvx.exe",
        }
    } else {
        runner.command()
    };
    crate::presets::resolve_executable(executable)
}

fn uv_entry(uvx: &Path) -> PathBuf {
    uvx.with_file_name(if cfg!(windows) { "uv.exe" } else { "uv" })
}

fn npx_entry(node: &Path) -> PathBuf {
    let directory = node.parent().unwrap_or(node);
    if cfg!(windows) {
        directory.join("node_modules/npm/bin/npx-cli.js")
    } else {
        directory.join("../lib/node_modules/npm/bin/npx-cli.js")
    }
}

async fn verify(
    runner: AdapterRunner,
    program: &Path,
    expected_release: &str,
) -> Result<RunnerVersion> {
    let env = BTreeMap::new();
    let cwd = program.parent().unwrap_or(Path::new("."));
    let release = probe_cli_version(program, &[], cwd, &env).await;
    if release.as_deref() != Some(expected_release) {
        return Err(AcpError::Process(
            "runtime reported an unexpected release version".into(),
        ));
    }
    let runner_version = match runner {
        AdapterRunner::Npx => {
            let entry = npx_entry(program);
            if !entry.is_file() {
                return Err(AcpError::Protocol(
                    "Node.js release lacks the npm npx entry point".into(),
                ));
            }
            probe_cli_version(program, &[entry.to_string_lossy().into_owned()], cwd, &env).await
        }
        AdapterRunner::Uvx => {
            if !uv_entry(program).is_file() {
                return Err(AcpError::Protocol(
                    "uv release lacks the companion uv executable".into(),
                ));
            }
            release
        }
    }
    .ok_or_else(|| AcpError::Process("package runner failed its version check".into()))?;
    Ok(RunnerVersion {
        release: expected_release.to_owned(),
        runner_version,
    })
}

fn platform(runner: AdapterRunner) -> Option<&'static str> {
    let platform = (std::env::consts::OS, std::env::consts::ARCH);
    match (runner, platform) {
        (AdapterRunner::Npx, ("linux", "x86_64")) if cfg!(target_env = "musl") => {
            Some("linux-x64-musl")
        }
        (AdapterRunner::Npx, ("linux", "x86_64")) => Some("linux-x64"),
        (AdapterRunner::Npx, ("linux", "aarch64")) if !cfg!(target_env = "musl") => {
            Some("linux-arm64")
        }
        (AdapterRunner::Npx, ("macos", "aarch64")) => Some("darwin-arm64"),
        (AdapterRunner::Npx, ("macos", "x86_64")) => Some("darwin-x64"),
        (AdapterRunner::Npx, ("windows", "aarch64")) => Some("win-arm64"),
        (AdapterRunner::Npx, ("windows", "x86_64")) => Some("win-x64"),
        (AdapterRunner::Uvx, ("linux", "x86_64")) if cfg!(target_env = "musl") => {
            Some("x86_64-unknown-linux-musl")
        }
        (AdapterRunner::Uvx, ("linux", "aarch64")) if cfg!(target_env = "musl") => {
            Some("aarch64-unknown-linux-musl")
        }
        (AdapterRunner::Uvx, ("linux", "x86_64")) => Some("x86_64-unknown-linux-gnu"),
        (AdapterRunner::Uvx, ("linux", "aarch64")) => Some("aarch64-unknown-linux-gnu"),
        (AdapterRunner::Uvx, ("macos", "x86_64")) => Some("x86_64-apple-darwin"),
        (AdapterRunner::Uvx, ("macos", "aarch64")) => Some("aarch64-apple-darwin"),
        (AdapterRunner::Uvx, ("windows", "x86_64")) => Some("x86_64-pc-windows-msvc"),
        (AdapterRunner::Uvx, ("windows", "aarch64")) => Some("aarch64-pc-windows-msvc"),
        _ => None,
    }
}

#[derive(Deserialize)]
struct NodeRelease {
    version: String,
    lts: serde_json::Value,
    files: BTreeSet<String>,
}

fn node_candidate<'a>(index: &'a [NodeRelease], target: &str) -> Option<(&'a str, String, String)> {
    let platform = if let Some(arch) = target.strip_prefix("darwin-") {
        format!("osx-{arch}-tar")
    } else if target.starts_with("win-") {
        format!("{target}-zip")
    } else {
        target.to_owned()
    };
    let version = index
        .iter()
        .filter(|entry| entry.lts.is_string() && entry.files.contains(&platform))
        .filter_map(|entry| {
            let version = entry.version.strip_prefix('v')?;
            Some((stable_version(version)?, version))
        })
        .max_by_key(|(version, _)| *version)?
        .1;
    let root = format!("node-v{version}-{target}");
    let extension = if target.starts_with("win-") {
        "zip"
    } else {
        "tar.gz"
    };
    let archive = format!("{root}.{extension}");
    Some((version, root, archive))
}

fn find_checksum<'a>(manifest: &'a str, filename: &str) -> Option<&'a str> {
    manifest.lines().find_map(|line| {
        let mut fields = line.split_whitespace();
        let digest = fields.next()?;
        (fields.next()?.trim_start_matches('*') == filename
            && fields.next().is_none()
            && digest.len() == 64
            && digest.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then_some(digest)
    })
}

#[derive(Deserialize)]
struct UvRelease {
    tag_name: String,
    assets: Vec<UvAsset>,
}

#[derive(Deserialize)]
struct UvAsset {
    name: String,
    digest: Option<String>,
    browser_download_url: String,
}

fn release(
    version: &str,
    url: &str,
    digest: &str,
    executable: &str,
    node_layout: bool,
) -> Result<Release> {
    let artifact = BinaryArtifact::new(
        url.parse().map_err(release_error)?,
        digest,
        executable,
        node_layout,
    )
    .ok_or_else(missing_release)?;
    Ok(Release {
        version: version.to_owned(),
        artifact,
    })
}

fn missing_release() -> AcpError {
    AcpError::Protocol("no matching checksummed runner release was published".into())
}

fn state_error(error: impl std::fmt::Display) -> AcpError {
    AcpError::Storage(format!("runner selection: {error}"))
}

fn release_error(error: impl std::fmt::Display) -> AcpError {
    AcpError::Process(format!("runner release lookup: {error}"))
}

fn stale() -> AcpError {
    AcpError::Conflict("runner selection changed; reload and retry".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn node_offer_uses_the_newest_lts_with_the_exact_platform() {
        let index: Vec<NodeRelease> = serde_json::from_value(json!([
            {"version": "v27.0.0", "lts": false, "files": ["linux-x64"]},
            {"version": "v26.1.0", "lts": "LTS", "files": ["linux-arm64"]},
            {"version": "v24.8.1", "lts": "LTS", "files": ["linux-x64", "osx-arm64-tar", "win-x64-zip"]},
            {"version": "v24.8.2", "lts": "LTS", "files": ["linux-x64"]}
        ])).unwrap();
        assert_eq!(
            node_candidate(&index, "linux-x64").unwrap().2,
            "node-v24.8.2-linux-x64.tar.gz"
        );
        assert_eq!(
            node_candidate(&index, "darwin-arm64").unwrap().2,
            "node-v24.8.1-darwin-arm64.tar.gz"
        );
        assert_eq!(
            node_candidate(&index, "win-x64").unwrap().2,
            "node-v24.8.1-win-x64.zip"
        );
        let digest = "a".repeat(64);
        let manifest = format!("{digest}  other-node.tar.gz\n{digest} *node.tar.gz\n");
        assert_eq!(
            find_checksum(&manifest, "node.tar.gz"),
            Some(digest.as_str())
        );
        assert!(find_checksum(&manifest, "missing.tar.gz").is_none());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn restores_verified_runners_after_reopening_selection() {
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().unwrap();
        let manager = RunnerManager::new(root.path().to_owned()).unwrap();
        let fixture = |version: &str| {
            let dir = root.path().join(version);
            std::fs::create_dir(&dir).unwrap();
            let program = dir.join("uvx");
            std::fs::write(&program, format!("#!/bin/sh\nprintf 'uvx {version}\\n'\n")).unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
            std::fs::write(dir.join("uv"), "").unwrap();
            Install {
                version: RunnerVersion {
                    release: version.into(),
                    runner_version: version.into(),
                },
                program,
            }
        };
        let previous = fixture("1.2.3");
        let current = fixture("1.2.4");
        manager
            .save(
                AdapterRunner::Uvx,
                Selection {
                    active: Some(current),
                    previous: Some(previous.clone()),
                    revision: 2,
                },
            )
            .unwrap();
        drop(manager);

        let manager = RunnerManager::new(root.path().to_owned()).unwrap();
        assert!(matches!(
            manager.restore(AdapterRunner::Uvx, 1).await,
            Err(AcpError::Conflict(_))
        ));
        let restored = manager.restore(AdapterRunner::Uvx, 2).await.unwrap();
        assert_eq!(restored.revision, 3);
        assert_eq!(restored.installed.unwrap().release, "1.2.3");
        assert!(restored.previous.is_none());
        let mut input: HarnessInput = serde_json::from_value(json!({
            "name": "fixture", "command": "uvx", "args": ["fake==1.0.0"], "env": {"PATH": "/usr/bin"}
        })).unwrap();
        manager.prepare(&mut input).unwrap();
        assert_eq!(Path::new(&input.command), previous.program);
        assert_eq!(input.args, ["fake==1.0.0"]);
        assert_eq!(
            std::env::split_paths(&input.env["PATH"]).next().as_deref(),
            previous.program.parent()
        );
    }

    #[tokio::test]
    #[ignore = "downloads public Node.js and uv releases"]
    async fn installs_and_runs_the_official_runners_in_an_isolated_directory() {
        let root = tempfile::tempdir().unwrap();
        let manager = RunnerManager::new(root.path().to_owned()).unwrap();
        for runner in RUNNERS
            .into_iter()
            .filter(|runner| RunnerManager::supported(*runner))
        {
            let offer = manager.check(runner).await.unwrap();
            let installed = manager
                .install(runner, offer.current.revision, &offer.release)
                .await
                .unwrap();
            let version = installed.installed.unwrap();
            let mut input: HarnessInput = serde_json::from_value(json!({
                "name": "fixture", "command": runner.command(),
            }))
            .unwrap();
            manager.prepare(&mut input).unwrap();
            assert!(Path::new(&input.command).starts_with(root.path()));
            let output = probe_cli_version(
                Path::new(&input.command),
                &input.args,
                root.path(),
                &input.env,
            )
            .await;
            assert_eq!(output.as_deref(), Some(version.runner_version.as_str()));
            println!(
                "{} {} from release {}",
                runner.command(),
                version.runner_version,
                version.release
            );
        }
    }
}
