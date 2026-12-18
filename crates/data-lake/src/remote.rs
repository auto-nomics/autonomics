//! Lightweight host `ssh` / `rsync` probes and replica transfer.
//!
//! No third-party SSH library: authentication, ProxyJump and ControlMaster
//! all come from the user's normal `~/.ssh/config` and ssh-agent.

use std::path::{Path, PathBuf};

use serde_json::json;
use tokio::process::Command;

use crate::error::{Error, Result};
use crate::types::{PathProfile, ProbeResult, RemoteFileEntry, StorageLocation, StorageMode};

const PROBE_TIMEOUT_SECS: u64 = 15;
const MAX_PROFILE_FILES: usize = 50;
const HEADER_LINES: usize = 6;
const HASH_LIMIT: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct RemoteTools {
    pub ssh: PathBuf,
    pub rsync: PathBuf,
    pub timeout_secs: u64,
}

impl Default for RemoteTools {
    fn default() -> Self {
        Self {
            ssh: PathBuf::from("ssh"),
            rsync: PathBuf::from("rsync"),
            timeout_secs: PROBE_TIMEOUT_SECS,
        }
    }
}

pub fn expand_tilde(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("~/")
        && let Ok(home) = std::env::var("HOME")
    {
        return PathBuf::from(home).join(rest);
    }
    if trimmed == "~"
        && let Ok(home) = std::env::var("HOME")
    {
        return PathBuf::from(home);
    }
    PathBuf::from(trimmed)
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn ssh_host(location: &StorageLocation) -> Result<&str> {
    location
        .ssh_host
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Error::InvalidInput(format!("location `{}` has no ssh_host", location.name)))
}

async fn run_command(mut command: Command, timeout_secs: u64) -> Result<std::process::Output> {
    command.kill_on_drop(true);
    let output = tokio::time::timeout(
        std::time::Duration::from_secs(timeout_secs.max(1)),
        command.output(),
    )
    .await
    .map_err(|_| Error::Remote(format!("command timed out after {timeout_secs}s")))?
    .map_err(|err| Error::Remote(format!("spawn command: {err}")))?;
    Ok(output)
}

/// Run one command on a remote host through the host's OpenSSH client.
pub async fn ssh_exec(
    tools: &RemoteTools,
    location: &StorageLocation,
    remote_command: &str,
) -> Result<std::process::Output> {
    let host = ssh_host(location)?;
    let mut cmd = Command::new(&tools.ssh);
    cmd.arg("-o")
        .arg("BatchMode=yes")
        .arg("-o")
        .arg("ConnectTimeout=5")
        .arg(host)
        .arg(remote_command);
    run_command(cmd, tools.timeout_secs).await
}

/// Probe basic connectivity. A successful `true` refreshes `last_reachable_at`.
pub async fn probe_location(tools: &RemoteTools, location: &StorageLocation) -> ProbeResult {
    if location.is_local() {
        let now = crate::storage::now_ms();
        return ProbeResult {
            reachable: true,
            last_reachable_at: Some(now),
            error: None,
            profile: None,
        };
    }
    match ssh_exec(tools, location, "true").await {
        Ok(output) if output.status.success() => ProbeResult {
            reachable: true,
            last_reachable_at: Some(crate::storage::now_ms()),
            error: None,
            profile: None,
        },
        Ok(output) => ProbeResult {
            reachable: false,
            last_reachable_at: None,
            error: Some(String::from_utf8_lossy(&output.stderr).trim().to_string()),
            profile: None,
        },
        Err(err) => ProbeResult {
            reachable: false,
            last_reachable_at: None,
            error: Some(err.to_string()),
            profile: None,
        },
    }
}

fn profile_local_sync(path: &Path) -> Result<PathProfile> {
    let meta = std::fs::metadata(path)?;
    if meta.is_file() {
        let mut files = vec![RemoteFileEntry {
            path: path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string()),
            bytes: meta.len() as i64,
            is_dir: false,
        }];
        files.truncate(MAX_PROFILE_FILES);
        let (headers, sample, header_file) = read_header_sample(path)?;
        return Ok(PathProfile {
            entry_kind: "file".into(),
            exists: true,
            file_count: 1,
            total_bytes: meta.len() as i64,
            files,
            headers,
            header_sample: sample,
            header_file,
            truncated: false,
        });
    }
    if !meta.is_dir() {
        return Err(Error::InvalidInput(format!(
            "{} is neither a file nor a directory",
            path.display()
        )));
    }
    let mut entries: Vec<(String, u64)> = Vec::new();
    let mut total_bytes: i64 = 0;
    let mut file_count: i64 = 0;
    let mut stack: Vec<PathBuf> = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let mut children: Vec<_> = std::fs::read_dir(&dir)?.flatten().collect();
        children.sort_by_key(|e| e.file_name());
        for child in children.into_iter().rev() {
            let Ok(file_type) = child.file_type() else {
                continue;
            };
            let child_path = child.path();
            if file_type.is_dir() {
                stack.push(child_path);
            } else if file_type.is_file() || file_type.is_symlink() {
                let len = child.metadata().map(|m| m.len()).unwrap_or(0);
                file_count += 1;
                total_bytes = total_bytes.saturating_add(len as i64);
                let rel = child_path
                    .strip_prefix(path)
                    .unwrap_or(&child_path)
                    .to_string_lossy()
                    .into_owned();
                entries.push((rel, len));
            }
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let truncated = entries.len() > MAX_PROFILE_FILES;
    let files: Vec<RemoteFileEntry> = entries
        .iter()
        .take(MAX_PROFILE_FILES)
        .map(|(rel, len)| RemoteFileEntry {
            path: rel.clone(),
            bytes: *len as i64,
            is_dir: false,
        })
        .collect();
    // Pick the first CSV/TSV file for a header sample; fall back to the first
    // bounded text file only if no tabular file is present.
    let header_entry = entries
        .iter()
        .find(|(rel, _)| is_tabular(rel))
        .or_else(|| entries.iter().find(|(rel, _)| is_small_text(rel)))
        .map(|(rel, _)| rel.clone());
    let (headers, sample, header_file) = if let Some(rel) = header_entry {
        let (h, s, f) = read_header_sample(&path.join(&rel))?;
        (h, s, f)
    } else {
        (None, None, None)
    };
    Ok(PathProfile {
        entry_kind: "directory".into(),
        exists: true,
        file_count,
        total_bytes,
        files,
        headers,
        header_sample: sample,
        header_file,
        truncated,
    })
}

fn is_tabular(path: &str) -> bool {
    let ext = path
        .rsplit('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    matches!(ext.as_str(), "csv" | "tsv")
}

fn is_small_text(path: &str) -> bool {
    let ext = path
        .rsplit('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "txt" | "md" | "json" | "yaml" | "yml" | "tsv" | "csv"
    )
}

fn split_header(line: &str) -> Vec<String> {
    let delimiter = if line.contains('\t') {
        '\t'
    } else if line.contains(',') {
        ','
    } else {
        '\t'
    };
    // Minimal CSV/TSV split sufficient for header names; strips surrounding quotes.
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    for ch in line.chars() {
        match ch {
            '"' => in_quotes = !in_quotes,
            c if c == delimiter && !in_quotes => {
                let value = cur.trim().trim_matches('"').to_string();
                if !value.is_empty() {
                    out.push(value);
                }
                cur.clear();
            }
            c => cur.push(c),
        }
    }
    let value = cur.trim().trim_matches('"').to_string();
    if !value.is_empty() {
        out.push(value);
    }
    out
}

fn read_header_sample(
    path: &Path,
) -> Result<(Option<Vec<String>>, Option<Vec<String>>, Option<String>)> {
    use std::io::{BufRead, BufReader};
    let file = std::fs::File::open(path)?;
    let reader = BufReader::new(file);
    let mut lines = Vec::new();
    for line in reader.lines().take(HEADER_LINES) {
        match line {
            Ok(line) => lines.push(line),
            Err(_) => break,
        }
    }
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
    let headers = if is_tabular(name.as_deref().unwrap_or_default())
        || lines
            .first()
            .is_some_and(|l| l.contains(',') || l.contains('\t'))
    {
        lines.first().map(|line| split_header(line))
    } else {
        None
    };
    let sample = (!lines.is_empty()).then_some(lines);
    Ok((headers, sample, name))
}

/// Describe a local path without copying any file contents.
pub async fn profile_local_path(path: PathBuf) -> Result<PathProfile> {
    tokio::task::spawn_blocking(move || profile_local_sync(&path))
        .await
        .map_err(|e| Error::Remote(format!("profile task: {e}")))?
}

fn remote_probe_script(remote_path: &str) -> String {
    let quoted = shell_quote(remote_path);
    format!(
        r#"p={quoted}
if [ ! -e "$p" ] && [ ! -L "$p" ]; then echo EXISTS=0; exit 0; fi
echo EXISTS=1
if [ -d "$p" ]; then
  echo TYPE=dir
  stats=$(find "$p" -type f -printf '%s\n' 2>/dev/null | awk '{{s+=$1;n++}} END {{printf "%d %d", s+0, n+0}}')
  bytes=${{stats%% *}}
  count=${{stats##* }}
  echo BYTES=$bytes
  echo COUNT=$count
  echo FILES_BEGIN
  find "$p" -type f 2>/dev/null | LC_ALL=C sort | head -n {MAX_PROFILE_FILES} | while IFS= read -r f; do
    sz=$(stat -c '%s' "$f" 2>/dev/null || echo 0)
    rel=${{f#"$p"/}}
    printf '%s\t%s\n' "$sz" "$rel"
  done
  echo FILES_END
  hf=$(find "$p" -type f \( -name '*.csv' -o -name '*.tsv' -o -name '*.txt' -o -name '*.md' -o -name '*.json' \) 2>/dev/null | LC_ALL=C sort | head -n 1)
  if [ -n "$hf" ]; then
    echo HEADER_FILE=${{hf#"$p"/}}
    echo HEADER_BEGIN
    head -n {HEADER_LINES} "$hf" 2>/dev/null || true
    echo HEADER_END
  fi
else
  echo TYPE=file
  sz=$(stat -c '%s' "$p" 2>/dev/null || echo 0)
  echo BYTES=$sz
  echo COUNT=1
  base=$(basename "$p")
  echo FILES_BEGIN
  printf '%s\t%s\n' "$sz" "$base"
  echo FILES_END
  echo HEADER_FILE=$base
  echo HEADER_BEGIN
  head -n {HEADER_LINES} "$p" 2>/dev/null || true
  echo HEADER_END
fi"#,
        quoted = quoted,
        MAX_PROFILE_FILES = MAX_PROFILE_FILES,
        HEADER_LINES = HEADER_LINES
    )
}

pub fn parse_remote_probe_output(stdout: &str) -> PathProfile {
    let mut profile = PathProfile::default();
    let mut section = "";
    let mut sample: Vec<String> = Vec::new();
    let mut in_header = false;
    for line in stdout.lines() {
        if in_header {
            if line == "HEADER_END" {
                in_header = false;
            } else {
                sample.push(line.to_string());
            }
            continue;
        }
        if let Some(value) = line.strip_prefix("EXISTS=") {
            profile.exists = value.trim() == "1";
        } else if let Some(value) = line.strip_prefix("TYPE=") {
            profile.entry_kind = if value.trim() == "dir" {
                "directory".into()
            } else {
                "file".into()
            };
        } else if let Some(value) = line.strip_prefix("BYTES=") {
            profile.total_bytes = value.trim().parse().unwrap_or(0);
        } else if let Some(value) = line.strip_prefix("COUNT=") {
            profile.file_count = value.trim().parse().unwrap_or(0);
        } else if line == "FILES_BEGIN" {
            section = "files";
        } else if line == "FILES_END" {
            section = "";
        } else if line == "HEADER_BEGIN" {
            in_header = true;
        } else if let Some(value) = line.strip_prefix("HEADER_FILE=") {
            profile.header_file = Some(value.trim().to_string());
        } else if section == "files" {
            if let Some((size, path)) = line.split_once('\t') {
                profile.files.push(RemoteFileEntry {
                    path: path.to_string(),
                    bytes: size.trim().parse().unwrap_or(0),
                    is_dir: false,
                });
            }
        }
    }
    profile.truncated = profile.file_count > profile.files.len() as i64;
    if !sample.is_empty() {
        let looks_tabular = profile.header_file.as_deref().is_some_and(is_tabular);
        if looks_tabular || sample[0].contains(',') || sample[0].contains('\t') {
            profile.headers = Some(split_header(&sample[0]));
        }
        profile.header_sample = Some(sample);
    }
    profile
}

/// Probe one path on a remote location without copying bulk data.
pub async fn probe_remote_path(
    tools: &RemoteTools,
    location: &StorageLocation,
    remote_path: &str,
) -> Result<PathProfile> {
    if location.is_local() {
        let path = expand_tilde(remote_path);
        return profile_local_path(path).await;
    }
    let output = ssh_exec(tools, location, &remote_probe_script(remote_path)).await?;
    if !output.status.success() {
        return Err(Error::Remote(format!(
            "ssh probe failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let profile = parse_remote_probe_output(&String::from_utf8_lossy(&output.stdout));
    if !profile.exists {
        return Err(Error::NotFound(format!(
            "remote path `{remote_path}` does not exist on `{}`",
            location.name
        )));
    }
    Ok(profile)
}

fn rsync_source(spec: &str, entry_kind: &str) -> String {
    if entry_kind == "directory" && !spec.ends_with('/') {
        format!("{spec}/")
    } else {
        spec.to_string()
    }
}

fn rsync_destination(spec: &str, entry_kind: &str) -> String {
    if entry_kind == "directory" && !spec.ends_with('/') {
        format!("{spec}/")
    } else {
        spec.to_string()
    }
}

fn remote_spec(location: &StorageLocation, path: &str) -> Result<String> {
    if location.is_local() {
        Ok(expand_tilde(path).display().to_string())
    } else {
        Ok(format!("{}:{}", ssh_host(location)?, path))
    }
}

fn parent_path(path: &str, entry_kind: &str) -> Option<String> {
    let trimmed = path.trim_end_matches('/');
    if entry_kind == "directory" {
        Some(trimmed.to_string())
    } else {
        Path::new(trimmed)
            .parent()
            .map(|p| p.display().to_string())
            .filter(|p| !p.is_empty())
    }
}

async fn ensure_local_parent(path: &Path) {
    if let Some(parent) = path.parent() {
        let _ = tokio::fs::create_dir_all(parent).await;
    }
}

async fn ensure_remote_parent(
    tools: &RemoteTools,
    location: &StorageLocation,
    path: &str,
    entry_kind: &str,
) -> Result<()> {
    let Some(parent) = parent_path(path, entry_kind) else {
        return Ok(());
    };
    if location.is_local() {
        let _ = tokio::fs::create_dir_all(expand_tilde(&parent)).await;
        return Ok(());
    }
    let command = format!("mkdir -p -- {}", shell_quote(&parent));
    let output = ssh_exec(tools, location, &command).await?;
    if !output.status.success() {
        return Err(Error::Remote(format!(
            "mkdir remote parent failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(())
}

async fn run_rsync(tools: &RemoteTools, source: &str, destination: &str) -> Result<()> {
    let mut cmd = Command::new(&tools.rsync);
    cmd.arg("-az")
        .arg("--partial")
        .arg("--protect-args")
        .arg(source)
        .arg(destination);
    cmd.env("RSYNC_RSH", &tools.ssh);
    let output = run_command(cmd, 3600).await?;
    if !output.status.success() {
        return Err(Error::Remote(format!(
            "rsync failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(())
}

/// Copy a replica between two locations using rsync:
/// local↔remote directly, remote A → remote B via a local temporary directory.
pub async fn rsync_replica(
    tools: &RemoteTools,
    source_location: &StorageLocation,
    source_path: &str,
    target_location: &StorageLocation,
    target_path: &str,
    entry_kind: &str,
    target_mode: StorageMode,
) -> Result<()> {
    let source_spec = remote_spec(source_location, source_path)?;
    let target_spec = remote_spec(target_location, target_path)?;

    ensure_remote_parent(tools, target_location, target_path, entry_kind).await?;
    if source_location.is_local() && target_location.is_local() {
        ensure_local_parent(&expand_tilde(target_path)).await;
    }

    if source_location.is_local() || target_location.is_local() {
        let src = rsync_source(&source_spec, entry_kind);
        let dst = rsync_destination(&target_spec, entry_kind);
        run_rsync(tools, &src, &dst).await?;
    } else {
        // Two remote locations: pull to a local temporary directory, push to
        // the target. The temporary copy is removed immediately.
        let temp = tempfile::tempdir().map_err(|e| Error::Remote(format!("tempdir: {e}")))?;
        let staging = temp.path().join("staging");
        let staging_str = staging.display().to_string();
        let src = rsync_source(&source_spec, entry_kind);
        let stage_dst = rsync_destination(&staging_str, entry_kind);
        run_rsync(tools, &src, &stage_dst).await?;
        let stage_src = rsync_source(&staging_str, entry_kind);
        let dst = rsync_destination(&target_spec, entry_kind);
        run_rsync(tools, &stage_src, &dst).await?;
    }

    // Read-only protection for managed replicas.
    if target_mode == StorageMode::Managed {
        protect_managed_target(tools, target_location, target_path, entry_kind).await?;
    }
    Ok(())
}

/// Apply `0o444` to regular files of a managed snapshot on the target.
pub async fn protect_managed_target(
    tools: &RemoteTools,
    location: &StorageLocation,
    path: &str,
    entry_kind: &str,
) -> Result<()> {
    if location.is_local() {
        let local = expand_tilde(path);
        let entry_kind = entry_kind.to_string();
        tokio::task::spawn_blocking(move || protect_local_tree(&local, &entry_kind))
            .await
            .map_err(|e| Error::Remote(format!("protect task: {e}")))??;
        return Ok(());
    }
    let quoted = shell_quote(path);
    let command = if entry_kind == "directory" {
        format!("find {quoted} -type f -exec chmod 0444 {{}} +")
    } else {
        format!("chmod 0444 {quoted}")
    };
    let output = ssh_exec(tools, location, &command).await?;
    if !output.status.success() {
        return Err(Error::Remote(format!(
            "chmod remote replica failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(())
}

pub fn protect_local_tree(path: &Path, entry_kind: &str) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if entry_kind == "file" || path.is_file() {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o444))?;
        return Ok(());
    }
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir)?.flatten() {
            let p = entry.path();
            let ft = entry.file_type()?;
            if ft.is_dir() {
                stack.push(p);
            } else if ft.is_file() {
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o444))?;
            }
        }
    }
    Ok(())
}

/// Snapshot a local source into a managed destination: hardlinks on the same
/// filesystem, copying when linking fails, then applies `0o444` to files.
pub async fn snapshot_local_managed(
    source: &Path,
    destination: &Path,
    entry_kind: &str,
) -> Result<()> {
    let source = source.to_path_buf();
    let destination = destination.to_path_buf();
    let entry_kind = entry_kind.to_string();
    tokio::task::spawn_blocking(move || -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        if destination.exists() {
            return Err(Error::Conflict(format!(
                "managed destination already exists: {}",
                destination.display()
            )));
        }
        if entry_kind == "file" {
            if let Some(parent) = destination.parent() {
                std::fs::create_dir_all(parent)?;
            }
            if std::fs::hard_link(&source, &destination).is_err() {
                std::fs::copy(&source, &destination)?;
            }
            std::fs::set_permissions(&destination, std::fs::Permissions::from_mode(0o444))?;
            return Ok(());
        }
        std::fs::create_dir_all(&destination)?;
        copy_tree(&source, &destination)?;
        protect_local_tree(&destination, "directory")?;
        Ok(())
    })
    .await
    .map_err(|e| Error::Remote(format!("snapshot task: {e}")))?
}

fn copy_tree(src_root: &Path, dst_root: &Path) -> Result<()> {
    let mut stack = vec![(src_root.to_path_buf(), dst_root.to_path_buf())];
    while let Some((src_dir, dst_dir)) = stack.pop() {
        std::fs::create_dir_all(&dst_dir)?;
        for entry in std::fs::read_dir(&src_dir)?.flatten() {
            let src_path = entry.path();
            let dst_path = dst_dir.join(entry.file_name());
            let ft = entry.file_type()?;
            if ft.is_dir() {
                stack.push((src_path, dst_path));
            } else if (ft.is_file() || ft.is_symlink())
                && std::fs::hard_link(&src_path, &dst_path).is_err()
            {
                if ft.is_symlink() {
                    if let Ok(target) = std::fs::read_link(&src_path) {
                        let _ = std::os::unix::fs::symlink(target, &dst_path);
                    }
                } else {
                    std::fs::copy(&src_path, &dst_path)?;
                }
            }
        }
    }
    Ok(())
}

pub async fn verify_local_replica_exists(path: &Path) -> bool {
    tokio::fs::symlink_metadata(path).await.is_ok()
}

pub async fn verify_remote_replica_exists(
    tools: &RemoteTools,
    location: &StorageLocation,
    path: &str,
) -> Result<bool> {
    if location.is_local() {
        return Ok(verify_local_replica_exists(&expand_tilde(path)).await);
    }
    let command = format!("test -e {} && echo yes || echo no", shell_quote(path));
    let output = ssh_exec(tools, location, &command).await?;
    Ok(output.status.success() && String::from_utf8_lossy(&output.stdout).trim() == "yes")
}

/// Compute a sha256 digest of a local path (file contents, or for a directory
/// a deterministic manifest of relative paths, sizes and file contents).
pub async fn sha256_local_path(path: PathBuf, entry_kind: String) -> Result<Option<String>> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    tokio::task::spawn_blocking(move || -> Result<Option<String>> {
        if entry_kind == "file" {
            let meta = std::fs::metadata(&path)?;
            if meta.len() > HASH_LIMIT {
                return Ok(None);
            }
            let mut file = std::fs::File::open(&path)?;
            let mut hasher = Sha256::new();
            let mut buf = [0u8; 64 * 1024];
            loop {
                let n = file.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
            }
            Ok(Some(format!("{:x}", hasher.finalize())))
        } else if path.is_dir() {
            let mut entries: Vec<(String, PathBuf, u64)> = Vec::new();
            let mut stack = vec![path.clone()];
            let mut total: u64 = 0;
            while let Some(dir) = stack.pop() {
                for entry in std::fs::read_dir(&dir)?.flatten() {
                    let p = entry.path();
                    if entry.file_type()?.is_dir() {
                        stack.push(p);
                    } else if entry.file_type()?.is_file() {
                        let len = entry.metadata()?.len();
                        total += len;
                        let rel = p
                            .strip_prefix(&path)
                            .unwrap_or(&p)
                            .to_string_lossy()
                            .into_owned();
                        entries.push((rel, p, len));
                    }
                }
            }
            if total > HASH_LIMIT {
                return Ok(None);
            }
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            let mut hasher = Sha256::new();
            for (rel, p, len) in entries {
                hasher.update(rel.as_bytes());
                hasher.update(b"\0");
                hasher.update(len.to_le_bytes());
                let mut file = std::fs::File::open(&p)?;
                let mut buf = [0u8; 64 * 1024];
                loop {
                    let n = file.read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    hasher.update(&buf[..n]);
                }
            }
            Ok(Some(format!("{:x}", hasher.finalize())))
        } else {
            Ok(None)
        }
    })
    .await
    .map_err(|e| Error::Remote(format!("hash task: {e}")))?
}

/// Assemble a profile JSON value from a `PathProfile`.
pub fn profile_to_value(profile: &PathProfile) -> serde_json::Value {
    json!({
        "entry_kind": profile.entry_kind,
        "exists": profile.exists,
        "file_count": profile.file_count,
        "total_bytes": profile.total_bytes,
        "files": profile.files,
        "headers": profile.headers,
        "header_sample": profile.header_sample,
        "header_file": profile.header_file,
        "truncated": profile.truncated,
    })
}
