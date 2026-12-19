//! Resolve trusted native ACP releases from vendor manifests and release assets.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use reqwest::Url;
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::adapter_version::stable_version;
use crate::deployment::BinaryArtifact;
use crate::error::{AcpError, Result};
use crate::presets::{builtin_presets, resolve_executable};
use crate::registry::{AcpRegistryClient, host_registry_target};
use crate::types::RegistryAgentEntry;

const TTL: Duration = Duration::from_secs(300);
const ANTE_RELEASE: &str = "https://api.github.com/repos/AntigmaLabs/ante/releases/latest";
const DEVIN_MANIFEST: &str = "https://static.devin.ai/cli/current/manifest.json";
const OMP_RELEASE: &str = "https://api.github.com/repos/can1357/oh-my-pi/releases/latest";
const MAX_METADATA: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct NativeCliOffer {
    pub id: String,
    pub version: String,
    pub digest: String,
    pub source: String,
    pub configured_version: Option<String>,
    pub update_available: bool,
}

#[derive(Clone)]
pub(crate) struct NativeRelease {
    pub(crate) entry: RegistryAgentEntry,
    pub(crate) source: String,
}

pub(crate) struct VendorNativeClient {
    http: reqwest::Client,
    cache: Mutex<BTreeMap<String, (Instant, NativeRelease)>>,
}

pub(crate) fn known_preset(id: &str) -> bool {
    matches!(
        id,
        "ante"
            | "cursor"
            | "devin"
            | "omp"
            | "antigravity"
            | "goose"
            | "opencode"
            | "opencode2"
            | "kiro"
            | "junie"
            | "autohand"
            | "mistral-vibe"
            | "amp"
            | "muse"
    )
}

impl VendorNativeClient {
    pub(crate) fn new() -> Result<Self> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(12))
            .user_agent(concat!("autonomics-acp/", env!("CARGO_PKG_VERSION")))
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                let same_api = attempt.url().scheme() == "https"
                    && attempt.url().host_str() == Some("api.github.com")
                    && attempt.url().port().is_none()
                    && attempt
                        .previous()
                        .iter()
                        .all(|previous| previous.host_str() == Some("api.github.com"));
                if same_api && attempt.previous().len() < 4 {
                    attempt.follow()
                } else {
                    attempt.error("untrusted release metadata redirect")
                }
            }))
            .build()
            .map_err(fetch_error)?;
        Ok(Self {
            http,
            cache: Mutex::default(),
        })
    }

    pub(crate) async fn lookup(
        &self,
        registry: &AcpRegistryClient,
        id: &str,
        refresh: bool,
    ) -> Result<NativeRelease> {
        if !refresh
            && let Some((fetched, release)) = self.cache.lock().await.get(id)
            && fetched.elapsed() < TTL
        {
            return Ok(release.clone());
        }
        let release = match id {
            "ante" => self.ante().await?,
            "devin" => self.devin().await?,
            "omp" => self.omp().await?,
            _ => {
                self.catalog_release(registry.native_entry(id, refresh).await?)
                    .await?
            }
        };
        let mut cache = self.cache.lock().await;
        cache.retain(|_, (fetched, _)| fetched.elapsed() < TTL);
        cache.insert(id.to_owned(), (Instant::now(), release.clone()));
        Ok(release)
    }

    async fn catalog_release(&self, mut entry: RegistryAgentEntry) -> Result<NativeRelease> {
        let archive = entry.archive_url.as_deref().ok_or_else(|| {
            AcpError::InvalidConfig(
                "native release is unavailable for this Gateway platform".into(),
            )
        })?;
        let mut source = "ACP Registry".to_owned();
        if entry.binary_artifact.is_none() {
            let mut url = Url::parse(archive).map_err(fetch_error)?;
            let entrypoint = entry
                .binary_entrypoint
                .as_deref()
                .ok_or_else(missing_digest)?;
            let digest = if entry.id == "cursor" && cursor_archive(&url) {
                source = "Cursor CDN".into();
                let filename = url
                    .path_segments()
                    .and_then(Iterator::last)
                    .ok_or_else(missing_digest)?;
                let checksums = self.bytes(&format!("{url}.sha256")).await?;
                let text = std::str::from_utf8(&checksums).map_err(fetch_error)?;
                artifact_checksum(text, filename)
                    .ok_or_else(missing_digest)?
                    .to_owned()
            } else if let Some((endpoint, tag, asset_name)) = github_asset(&url) {
                source = "GitHub Releases".into();
                let release: GithubRelease = self.json(endpoint.as_str()).await?;
                if release.tag_name != tag {
                    return Err(missing_digest());
                }
                let asset = release
                    .assets
                    .iter()
                    .find(|asset| asset.name == asset_name)
                    .ok_or_else(missing_digest)?;
                let published = Url::parse(&asset.browser_download_url).map_err(fetch_error)?;
                let (_, published_tag, published_name) =
                    github_asset(&published).ok_or_else(missing_digest)?;
                if published_tag != tag || published_name != asset_name {
                    return Err(missing_digest());
                }
                url = published;
                asset
                    .digest
                    .as_deref()
                    .ok_or_else(missing_digest)?
                    .to_owned()
            } else {
                return Err(missing_digest());
            };
            entry.archive_url = Some(url.to_string());
            entry.binary_artifact = BinaryArtifact::new(url, &digest, entrypoint, false);
            entry.installable = entry.binary_artifact.is_some();
        }
        if entry.binary_artifact.is_none() {
            return Err(missing_digest());
        }
        if entry.id == "cursor" {
            let native = builtin_presets()
                .into_iter()
                .find(|preset| preset.id == "cursor");
            if let Some(preset) = native {
                entry.args = preset.args;
            }
        }
        Ok(NativeRelease { entry, source })
    }

    async fn ante(&self) -> Result<NativeRelease> {
        let release: GithubRelease = self.json(ANTE_RELEASE).await?;
        let version = release.tag_name.trim_start_matches('v');
        if stable_version(version).is_none() {
            return Err(AcpError::Protocol(
                "Ante vendor release has an invalid version".into(),
            ));
        }
        let target = match host_registry_target() {
            "linux-aarch64" => "linux-arm64-musl",
            "darwin-aarch64" => "darwin-arm64",
            "linux-x86_64" => "linux-x86_64-musl",
            "darwin-x86_64" => "darwin-x86_64",
            _ => return Err(unsupported()),
        };
        let name = format!("ante-acp-{version}-{target}.tar.gz");
        let url = format!(
            "https://github.com/AntigmaLabs/ante/releases/download/{}/{name}",
            release.tag_name
        );
        let artifact = github_release_artifact(&release, &name, &url, "ante-acp")?;
        let mut native = from_preset("ante", version, &url, artifact, "Antigma GitHub Releases")?;
        // The official ACP archive includes a dedicated server next to the vendor CLI.
        native.entry.args.clear();
        Ok(native)
    }

    async fn devin(&self) -> Result<NativeRelease> {
        let manifest: DevinManifest = self.json(DEVIN_MANIFEST).await?;
        let target = devin_target(host_registry_target()).ok_or_else(unsupported)?;
        let asset = manifest.platforms.get(target).ok_or_else(unsupported)?;
        let executable = if cfg!(windows) {
            "bin/devin.exe"
        } else {
            "bin/devin"
        };
        let url = Url::parse(&asset.url).map_err(fetch_error)?;
        if url.host_str() != Some("static.devin.ai")
            || !url
                .path()
                .starts_with(&format!("/cli/{}/", manifest.version))
        {
            return Err(missing_digest());
        }
        let artifact = BinaryArtifact::new(url, &asset.sha256, executable, false)
            .ok_or_else(missing_digest)?;
        from_preset(
            "devin",
            &manifest.version,
            &asset.url,
            artifact,
            "Cognition release manifest",
        )
    }

    async fn omp(&self) -> Result<NativeRelease> {
        let release: GithubRelease = self.json(OMP_RELEASE).await?;
        let version = release.tag_name.trim_start_matches('v');
        if stable_version(version).is_none() {
            return Err(AcpError::Protocol(
                "OMP vendor release has an invalid version".into(),
            ));
        }
        let name =
            omp_asset(host_registry_target(), cfg!(target_env = "musl")).ok_or_else(unsupported)?;
        let url = format!(
            "https://github.com/can1357/oh-my-pi/releases/download/{}/{name}",
            release.tag_name
        );
        let executable = if cfg!(windows) { "omp.exe" } else { "omp" };
        let artifact = github_release_artifact(&release, name, &url, executable)?;
        from_preset("omp", version, &url, artifact, "GitHub Releases")
    }

    async fn bytes(&self, url: &str) -> Result<Vec<u8>> {
        let mut response = self
            .http
            .get(url)
            .send()
            .await
            .map_err(fetch_error)?
            .error_for_status()
            .map_err(fetch_error)?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(fetch_error)? {
            if bytes.len() + chunk.len() > MAX_METADATA {
                return Err(AcpError::Protocol(
                    "native release metadata exceeds the limit".into(),
                ));
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }

    async fn json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T> {
        serde_json::from_slice(&self.bytes(url).await?).map_err(fetch_error)
    }
}

fn github_release_artifact(
    release: &GithubRelease,
    name: &str,
    url: &str,
    executable: &str,
) -> Result<BinaryArtifact> {
    let asset = release
        .assets
        .iter()
        .find(|asset| asset.name == name && asset.browser_download_url == url)
        .ok_or_else(unsupported)?;
    BinaryArtifact::new(
        url.parse().map_err(fetch_error)?,
        asset.digest.as_deref().ok_or_else(missing_digest)?,
        executable,
        false,
    )
    .ok_or_else(missing_digest)
}

fn from_preset(
    id: &str,
    version: &str,
    url: &str,
    artifact: BinaryArtifact,
    source: &str,
) -> Result<NativeRelease> {
    if stable_version(version).is_none() {
        return Err(AcpError::Protocol(
            "vendor release has an invalid version".into(),
        ));
    }
    let preset = builtin_presets()
        .into_iter()
        .find(|preset| preset.id == id)
        .ok_or_else(|| AcpError::NotFound(format!("native preset `{id}` not found")))?;
    Ok(NativeRelease {
        source: source.to_owned(),
        entry: RegistryAgentEntry {
            id: id.into(),
            preset: preset.id,
            name: preset.name,
            version: version.into(),
            description: preset.description,
            repository: None,
            distribution: "binary".into(),
            runnable: resolve_executable(&preset.command).is_some(),
            command: Some(preset.command),
            args: preset.args,
            env: preset.env,
            archive_url: Some(url.into()),
            installable: true,
            has_native_release: true,
            binary_entrypoint: None,
            binary_artifact: Some(artifact),
        },
    })
}

fn cursor_archive(url: &Url) -> bool {
    url.scheme() == "https"
        && url.host_str() == Some("downloads.cursor.com")
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
        && url.path().starts_with("/lab/")
        && (url.path().ends_with("/agent-cli-package.tar.gz")
            || url.path().ends_with("/agent-cli-package.zip"))
}

fn artifact_checksum<'a>(manifest: &'a str, archive: &str) -> Option<&'a str> {
    manifest.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        let digest = words.next()?;
        let filename = words.next()?;
        (filename.trim_start_matches('*') == archive
            && words.next().is_none()
            && digest.len() == 64
            && digest.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then_some(digest)
    })
}

fn github_asset(url: &Url) -> Option<(Url, &str, &str)> {
    if url.scheme() != "https"
        || url.host_str() != Some("github.com")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let parts: Vec<_> = url.path_segments()?.collect();
    let [owner, repo, "releases", "download", tag, asset] = parts.as_slice() else {
        return None;
    };
    let valid = |part: &str| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && part.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'+')
            })
    };
    if ![*owner, *repo, *tag, *asset].into_iter().all(valid) {
        return None;
    }
    let mut endpoint = Url::parse("https://api.github.com").ok()?;
    endpoint
        .path_segments_mut()
        .ok()?
        .extend(["repos", owner, repo, "releases", "tags", tag]);
    Some((endpoint, tag, asset))
}

fn devin_target(target: &str) -> Option<&'static str> {
    Some(match target {
        "linux-x86_64" => "x86_64-unknown-linux",
        "linux-aarch64" => "aarch64-unknown-linux",
        "darwin-x86_64" => "x86_64-apple-darwin",
        "darwin-aarch64" => "aarch64-apple-darwin",
        "windows-x86_64" => "x86_64-pc-windows",
        "windows-aarch64" => "aarch64-pc-windows",
        _ => return None,
    })
}

fn omp_asset(target: &str, musl: bool) -> Option<&'static str> {
    Some(match (target, musl) {
        ("linux-x86_64", true) => "omp-linux-musl-x64",
        ("linux-aarch64", true) => "omp-linux-musl-arm64",
        ("linux-x86_64", false) => "omp-linux-x64",
        ("linux-aarch64", false) => "omp-linux-arm64",
        ("darwin-x86_64", _) => "omp-darwin-x64",
        ("darwin-aarch64", _) => "omp-darwin-arm64",
        ("windows-x86_64", _) => "omp-windows-x64.exe",
        ("windows-aarch64", _) => "omp-windows-arm64.exe",
        _ => return None,
    })
}

#[derive(Deserialize)]
struct DevinManifest {
    version: String,
    platforms: BTreeMap<String, ChecksumAsset>,
}

#[derive(Deserialize)]
struct ChecksumAsset {
    url: String,
    sha256: String,
}

#[derive(Deserialize)]
struct GithubRelease {
    tag_name: String,
    assets: Vec<GithubAsset>,
}

#[derive(Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
    digest: Option<String>,
}

fn unsupported() -> AcpError {
    AcpError::InvalidConfig("vendor release is unavailable for the Gateway host platform".into())
}

fn missing_digest() -> AcpError {
    AcpError::Protocol("no usable publisher checksum was found for this native artifact".into())
}

fn fetch_error(error: impl std::fmt::Display) -> AcpError {
    AcpError::Process(format!("native CLI release lookup: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_checksum_lookup_is_bound_to_a_specific_release_asset() {
        let binary = Url::parse(
            "https://github.com/JetBrains/junie-acp-release/releases/download/4327.8/junie.zip",
        )
        .unwrap();
        let (api, tag, name) = github_asset(&binary).unwrap();
        assert_eq!(tag, "4327.8");
        assert_eq!(
            api.as_str(),
            "https://api.github.com/repos/JetBrains/junie-acp-release/releases/tags/4327.8"
        );
        assert_eq!(name, "junie.zip");
        for invalid in [
            "https://github.com.example.org/o/r/releases/download/v1/file",
            "https://github.com/o/r/archive/v1.tar.gz",
            "https://github.com/o/r/releases/download/v1/file?redirect=yes",
        ] {
            assert!(github_asset(&Url::parse(invalid).unwrap()).is_none());
        }
    }

    #[test]
    fn cursor_checksum_requires_the_exact_archive_filename() {
        let digest = "a".repeat(64);
        assert_eq!(
            artifact_checksum(
                &format!("{digest}  agent-cli-package.tar.gz"),
                "agent-cli-package.tar.gz"
            ),
            Some(digest.as_str())
        );
        assert!(
            artifact_checksum(
                &format!("{digest}  other.tar.gz"),
                "agent-cli-package.tar.gz"
            )
            .is_none()
        );
        assert!(cursor_archive(
            &Url::parse(
                "https://downloads.cursor.com/lab/release/linux/x64/agent-cli-package.tar.gz"
            )
            .unwrap()
        ));
        assert!(!cursor_archive(&Url::parse("https://downloads.cursor.com.example.org/lab/release/linux/x64/agent-cli-package.tar.gz").unwrap()));
        assert_eq!(
            omp_asset("linux-aarch64", true),
            Some("omp-linux-musl-arm64")
        );
        assert_eq!(devin_target("windows-x86_64"), Some("x86_64-pc-windows"));
    }
}
