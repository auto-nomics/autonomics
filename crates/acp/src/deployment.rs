//! Install catalog-provided native harnesses into private version directories.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

use flate2::read::GzDecoder;
use reqwest::Url;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

use crate::error::{AcpError, Result};

pub(crate) const DIRECTORY: &str = "acp-deployments";
const MAX_DOWNLOAD: u64 = 512 * 1024 * 1024;
const MAX_EXPANDED: u64 = 2 * 1024 * 1024 * 1024;
const MAX_MEMBERS: usize = 30_000;

#[derive(Debug, Clone)]
pub(crate) struct BinaryArtifact {
    url: Url,
    digest: String,
    executable: PathBuf,
    node_layout: bool,
}

impl BinaryArtifact {
    pub(crate) fn from_registry(value: &Value, executable: &str) -> Option<Self> {
        let url = Url::parse(value.get("archive")?.as_str()?).ok()?;
        let digest = value.get("sha256")?.as_str()?;
        Self::new(url, digest, executable, false)
    }

    pub(crate) fn new(url: Url, digest: &str, executable: &str, node_layout: bool) -> Option<Self> {
        let digest = digest.strip_prefix("sha256:").unwrap_or(digest);
        let executable = relative_path(&executable.replace('\\', "/")).ok()?;
        if executable.as_os_str().is_empty()
            || !allowed_url(&url)
            || digest.len() != 64
            || !digest.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return None;
        }
        Some(Self {
            url,
            digest: digest.to_ascii_lowercase(),
            executable,
            node_layout,
        })
    }

    pub(crate) fn digest(&self) -> &str {
        &self.digest
    }

    pub(crate) async fn install(&self, state: &Path, id: &str, version: &str) -> Result<PathBuf> {
        if ![id, version].into_iter().all(is_label) {
            return Err(AcpError::InvalidConfig(
                "invalid registry release identity".into(),
            ));
        }
        let base = state.join(DIRECTORY).join(id);
        tokio::fs::create_dir_all(&base).await.map_err(io_error)?;
        let release = base.join(format!("{version}-{}", &self.digest));
        let executable = release.join(&self.executable);
        if executable.is_file() {
            return Ok(executable);
        }
        let stage = tempfile::Builder::new()
            .prefix(".install-")
            .tempdir_in(&base)
            .map_err(io_error)?;
        let archive = stage.path().join("download");
        let payload = stage.path().join("payload");
        self.download(&archive).await?;
        let staged_executable = payload.join(&self.executable);
        let extracted_executable = staged_executable.clone();
        let payload_to_extract = payload.clone();
        let node_root = self.node_layout.then(|| {
            self.executable
                .components()
                .next()
                .expect("valid Node archive root")
                .as_os_str()
                .to_owned()
        });
        tokio::task::spawn_blocking(move || {
            unpack(
                &archive,
                &payload_to_extract,
                &extracted_executable,
                node_root.as_deref().map(Path::new),
            )
        })
        .await
        .map_err(|error| AcpError::Process(error.to_string()))?
        .map_err(io_error)?;
        if !staged_executable.is_file() {
            return Err(AcpError::Protocol(
                "registry artifact lacks the declared executable".into(),
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            tokio::fs::set_permissions(&staged_executable, fs::Permissions::from_mode(0o700))
                .await
                .map_err(io_error)?;
        }
        match tokio::fs::rename(payload, release).await {
            Ok(()) => Ok(executable),
            Err(_) if executable.is_file() => Ok(executable),
            Err(error) => Err(io_error(error)),
        }
    }

    async fn download(&self, destination: &Path) -> Result<()> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(180))
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                if attempt.previous().len() < 8 && allowed_url(attempt.url()) {
                    attempt.follow()
                } else {
                    attempt.error("unsupported download redirect")
                }
            }))
            .build()
            .map_err(download_error)?;
        let mut response = client
            .get(self.url.clone())
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(download_error)?;
        let mut output = tokio::fs::File::create(destination)
            .await
            .map_err(io_error)?;
        let mut hash = Sha256::new();
        let mut size = 0;
        while let Some(chunk) = response.chunk().await.map_err(download_error)? {
            size += chunk.len() as u64;
            if size > MAX_DOWNLOAD {
                return Err(AcpError::Protocol(
                    "registry artifact exceeds the download limit".into(),
                ));
            }
            hash.update(&chunk);
            output.write_all(&chunk).await.map_err(io_error)?;
        }
        output.flush().await.map_err(io_error)?;
        if format!("{:x}", hash.finalize()) != self.digest {
            return Err(AcpError::Protocol(
                "registry artifact checksum mismatch".into(),
            ));
        }
        Ok(())
    }
}

fn is_label(label: &str) -> bool {
    label.len() <= 120
        && label
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && label
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_' | b'+'))
}

fn allowed_url(url: &Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && matches!(url.host(), Some(url::Host::Domain(domain)) if domain.contains('.') && !domain.ends_with(".localhost") && !domain.ends_with(".local"))
}

fn relative_path(path: &str) -> io::Result<PathBuf> {
    let path = path
        .strip_prefix("./")
        .unwrap_or(path)
        .trim_end_matches('/');
    if path.is_empty() || path == "." {
        return Ok(PathBuf::new());
    }
    crate::skills::install::validate_skill_package_path(path)
        .map_err(|_| io::Error::other("unsafe path in registry artifact"))?;
    Ok(PathBuf::from(path))
}

fn unpack(
    archive: &Path,
    payload: &Path,
    executable: &Path,
    node_root: Option<&Path>,
) -> io::Result<()> {
    fs::create_dir(payload)?;
    let mut magic = [0; 4];
    let read = File::open(archive)?.read(&mut magic)?;
    match &magic[..read] {
        [0x1f, 0x8b, ..] => unpack_tar(GzDecoder::new(File::open(archive)?), payload, node_root),
        [b'B', b'Z', b'h', ..] => unpack_tar(
            bzip2::read::BzDecoder::new(File::open(archive)?),
            payload,
            node_root,
        ),
        b"PK\x03\x04" => unpack_zip(File::open(archive)?, payload),
        _ => {
            if let Some(parent) = executable.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(archive, executable)?;
            Ok(())
        }
    }
}

fn unpack_tar(reader: impl Read, payload: &Path, node_root: Option<&Path>) -> io::Result<()> {
    let mut bytes_left = MAX_EXPANDED;
    let mut node_links = Vec::new();
    for (index, entry) in tar::Archive::new(reader).entries()?.enumerate() {
        let mut entry = entry?;
        let kind = entry.header().entry_type();
        if kind == tar::EntryType::XGlobalHeader {
            continue;
        }
        let raw = entry.path_bytes();
        let raw = std::str::from_utf8(&raw).map_err(io::Error::other)?;
        let member = relative_path(raw)?;
        let target = payload.join(&member);
        if index >= MAX_MEMBERS {
            return Err(io::Error::other("too many archive members"));
        }
        if kind.is_dir() {
            fs::create_dir_all(target)?;
        } else if kind.is_file() {
            let size = entry.size();
            let mode = entry.header().mode()?;
            write_member(&target, &mut entry, size, mode, &mut bytes_left)?;
        } else if kind.is_symlink() && node_root.is_some() {
            let root = node_root.expect("checked Node archive root");
            let expected = match member.strip_prefix(root).ok().and_then(Path::to_str) {
                Some("bin/npm") => "../lib/node_modules/npm/bin/npm-cli.js",
                Some("bin/npx") => "../lib/node_modules/npm/bin/npx-cli.js",
                Some("bin/corepack") => "../lib/node_modules/corepack/dist/corepack.js",
                _ => return Err(io::Error::other("unexpected link in Node archive")),
            };
            if entry.link_name()?.as_deref() != Some(Path::new(expected)) {
                return Err(io::Error::other("invalid Node launcher link target"));
            }
            node_links.push((target, expected));
        } else {
            return Err(io::Error::other("unsupported archive member type"));
        }
    }
    for (link, target) in node_links {
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, link)?;
        #[cfg(not(unix))]
        return Err(io::Error::other(format!(
            "unsupported launcher link {link:?} -> {target}"
        )));
    }
    Ok(())
}

fn unpack_zip(file: File, payload: &Path) -> io::Result<()> {
    let mut archive = zip::ZipArchive::new(file)?;
    if archive.len() > MAX_MEMBERS {
        return Err(io::Error::other("too many archive members"));
    }
    let mut bytes_left = MAX_EXPANDED;
    for index in 0..archive.len() {
        let mut member = archive.by_index(index)?;
        let target = payload.join(relative_path(&member.name()?)?);
        if member.is_symlink() {
            return Err(io::Error::other(
                "links are unsupported in registry archives",
            ));
        }
        if member.is_dir() {
            fs::create_dir_all(target)?;
        } else {
            let size = member.size();
            let mode = member.unix_mode().unwrap_or(0o600);
            write_member(&target, &mut member, size, mode, &mut bytes_left)?;
        }
    }
    Ok(())
}

fn write_member(
    target: &Path,
    data: &mut impl Read,
    size: u64,
    _mode: u32,
    bytes_left: &mut u64,
) -> io::Result<()> {
    *bytes_left = bytes_left
        .checked_sub(size)
        .ok_or_else(|| io::Error::other("expanded archive exceeds the limit"))?;
    fs::create_dir_all(
        target
            .parent()
            .ok_or_else(|| io::Error::other("missing archive directory"))?,
    )?;
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(target)?;
    if io::copy(&mut data.take(size + 1), &mut file)? != size {
        return Err(io::Error::other("invalid archive member size"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600 | (_mode & 0o100)))?;
    }
    Ok(())
}

fn io_error(error: io::Error) -> AcpError {
    AcpError::Storage(format!("ACP deployment: {error}"))
}

fn download_error(error: reqwest::Error) -> AcpError {
    if error.is_timeout() {
        AcpError::Timeout("ACP deployment download timed out".into())
    } else {
        AcpError::Process("ACP deployment download failed".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn binary_install_requires_a_checksum_and_a_safe_entry_point() {
        let mut manifest = json!({"archive": "https://example.com/harness.tar.gz"});
        assert!(BinaryArtifact::from_registry(&manifest, "./bin/agent").is_none());
        manifest["sha256"] = json!("a".repeat(64));
        assert!(BinaryArtifact::from_registry(&manifest, "./bin/agent").is_some());
        for path in ["../agent", "/bin/agent", "bin/../../agent", "c:\\agent"] {
            assert!(BinaryArtifact::from_registry(&manifest, path).is_none());
        }
        manifest["archive"] = json!("http://example.com/harness.tar.gz");
        assert!(BinaryArtifact::from_registry(&manifest, "./bin/agent").is_none());
    }

    #[test]
    fn extracts_a_regular_file_at_the_declared_archive_path() {
        let contents = b"agent";
        let mut archive = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        header.set_mode(0o755);
        header.set_size(contents.len() as u64);
        archive
            .append_data(&mut header, "bin/agent", contents.as_slice())
            .unwrap();
        let data = archive.into_inner().unwrap();
        let target = tempfile::tempdir().unwrap();
        unpack_tar(data.as_slice(), target.path(), None).unwrap();
        assert_eq!(fs::read(target.path().join("bin/agent")).unwrap(), contents);
    }

    #[test]
    fn archive_rejects_link_members() {
        let mut archive = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_mode(0o755);
        header.set_size(0);
        archive.append_link(&mut header, "bin", "/tmp").unwrap();
        let data = archive.into_inner().unwrap();
        let target = tempfile::tempdir().unwrap();
        assert!(unpack_tar(data.as_slice(), target.path(), None).is_err());
        assert!(!target.path().join("bin").exists());
    }
}
