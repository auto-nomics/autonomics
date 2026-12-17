//! Sealed credential vault for host MCP servers (Orca `bot-tool-credentials`).
//!
//! Each HTTP server's real address with its saved headers, or Autonomics's own
//! sign-in to it, is sealed whole on the host and bound to its credential id,
//! so a harness only ever gets Autonomics's relay address and its own grant
//! token. Every entry is sealed on its own (AES-256-GCM, the id as associated
//! data), so an entry cannot be swapped in under another id; one that does
//! not open is left exactly as it is on disk and reported as unreadable.
//!
//! The sealing key is a random 32-byte file beside the vault, owner-only
//! (`<state_dir>/mcp/vault.key`). Nothing here defends against a hostile
//! same-uid process or a copied state folder — out of scope for any
//! in-process credential store — but a leaked list, transcript or backup of
//! `acp.db` alone holds no secret.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use zeroize::Zeroizing;

use crate::error::{AcpError, Result};
use crate::mcp::types::McpSignInProblem;

const MAGIC: &[u8] = b"AUTONOMICS_MCP_CREDENTIALS_V1";
const NONCE_LEN: usize = 12;
const KEY_LEN: usize = 32;

/// An HTTP server's address with its saved headers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeadersCredential {
    pub url: String,
    pub headers: BTreeMap<String, String>,
}

/// Everything a sign-in keeps; sealed whole, and never sent to a browser, an
/// agent or a log (Orca `BotToolOAuthRecord`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct OAuthRecord {
    /// The resource indicator exactly as the app's metadata states it, sent
    /// on every token request (RFC 8707).
    pub resource: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issuer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource_metadata_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    /// The registration Autonomics got from the authorization server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redirect_uri: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<OAuthTokens>,
    /// When `tokens` arrived (epoch ms); `expires_in` counts from here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub obtained_at: Option<i64>,
    /// Why the app refused the stored sign-in, so the row asks for a new one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lost: Option<LostReason>,
    /// Why the last sign-in could not start; cleared by the next sign-in or a
    /// sign-out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<McpSignInProblem>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LostReason {
    /// The refresh token, or the whole grant, was refused.
    Grant,
    /// The client registration was refused.
    Client,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OAuthTokens {
    pub access_token: String,
    pub token_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_in: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
}

/// Autonomics's own sign-in to an app. `grant` names the sign-in: it changes
/// when the account is replaced or signed out, never when a token is
/// refreshed. `revision` changes on every commit, tokens included.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OAuthEntry {
    pub url: String,
    pub grant: u64,
    pub revision: u64,
    pub record: OAuthRecord,
}

/// One sealed entry, opened.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum VaultEntry {
    Headers {
        url: String,
        headers: BTreeMap<String, String>,
    },
    Oauth(OAuthEntry),
    /// Optional credentials for account-usage tracking (an API key, a
    /// pasted session cookie). Managed through the `usage_secret*` methods.
    UsageSecret {
        fields: BTreeMap<String, String>,
    },
}

/// Vault ids holding account-usage secrets start with this; they are never
/// handed to a harness.
pub const USAGE_CREDENTIAL_PREFIX: &str = "usage:";

/// The vault as read: the entries that opened, and the ids of those that did not.
#[derive(Debug, Default)]
pub struct VaultSnapshot {
    pub entries: BTreeMap<String, VaultEntry>,
    pub unreadable: HashSet<String>,
}

impl VaultSnapshot {
    pub fn oauth(&self, id: &str) -> Option<OAuthEntry> {
        match self.entries.get(id)? {
            VaultEntry::Oauth(entry) => Some(entry.clone()),
            _ => None,
        }
    }

    pub fn credential(&self, id: &str) -> Option<HeadersCredential> {
        match self.entries.get(id)? {
            VaultEntry::Headers { url, headers } => Some(HeadersCredential {
                url: url.clone(),
                headers: headers.clone(),
            }),
            _ => None,
        }
    }

    pub fn is_unreadable(&self, id: &str) -> bool {
        self.unreadable.contains(id)
    }

    pub fn has(&self, id: &str) -> bool {
        self.entries.contains_key(id) || self.unreadable.contains(id)
    }

    /// Header names only, for an editor that shows which values are saved.
    pub fn header_names(&self, id: &str) -> Vec<String> {
        match self.entries.get(id) {
            Some(VaultEntry::Headers { headers, .. }) => headers.keys().cloned().collect(),
            _ => Vec::new(),
        }
    }

    /// What changes for an editor's stale check: saved values for headers, but
    /// only the address and sign-in for an app Autonomics signs in to, so a
    /// refreshed token restarts no session (Orca
    /// `botToolCredentialFingerprints`).
    pub fn fingerprints(&self, ids: &BTreeSet<String>) -> BTreeMap<String, Value> {
        ids.iter()
            .map(|id| {
                let print = match self.entries.get(id) {
                    Some(VaultEntry::Oauth(entry)) => {
                        serde_json::json!(["oauth", entry.url, entry.grant])
                    }
                    Some(VaultEntry::Headers { url, headers }) => {
                        serde_json::json!(["headers", url, headers])
                    }
                    _ => Value::Null,
                };
                (id.clone(), print)
            })
            .collect()
    }
}

/// What a commit writes for a sign-in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OAuthChange {
    /// Leave the stored entry as it is.
    Leave,
    /// Remove it.
    Remove,
    Replace {
        url: String,
        grant: u64,
        record: OAuthRecord,
    },
}

/// A committed sign-in, and what the commit ended.
#[derive(Debug, Clone)]
pub struct OAuthCommit {
    /// The entry as committed; `None` when it was removed.
    pub entry: Option<OAuthEntry>,
    /// The sign-in it ended: the removed one, or the one replaced under
    /// another grant or address.
    pub ended: Option<OAuthEntry>,
}

#[derive(Serialize, Deserialize)]
struct StoredFile {
    version: u32,
    /// By credential id: the sealed entry, opened or not.
    #[serde(default)]
    entries: BTreeMap<String, String>,
}

/// The stored file, as an edit sees it.
struct StoredEdit<'a> {
    vault: &'a CredentialVault,
    entries: &'a mut BTreeMap<String, String>,
}

impl StoredEdit<'_> {
    fn open(&self, id: &str) -> Option<VaultEntry> {
        self.vault.open_entry(id, self.entries.get(id)?)
    }

    /// An entry is stored under `id` but does not open here.
    fn unreadable(&self, id: &str) -> bool {
        self.entries.contains_key(id) && self.open(id).is_none()
    }

    fn put(&mut self, id: &str, entry: &VaultEntry) -> Result<()> {
        let sealed = self.vault.seal_entry(id, entry)?;
        self.entries.insert(id.to_string(), sealed);
        Ok(())
    }
}

/// The sealed store.
pub struct CredentialVault {
    path: PathBuf,
    key: Zeroizing<[u8; KEY_LEN]>,
    /// One writer at a time: the list, its credentials, sign-ins, refreshes
    /// and removals. The writes are small and synchronous, so a plain lock.
    writer: std::sync::Mutex<()>,
}

fn storage_err(context: &str, error: impl std::fmt::Display) -> AcpError {
    AcpError::Storage(format!("{context}: {error}"))
}

/// Random bytes from the operating system (`getrandom(2)`).
pub(crate) fn random_bytes<const N: usize>(what: &str) -> Result<Zeroizing<[u8; N]>> {
    let mut out = Zeroizing::new([0u8; N]);
    #[cfg(unix)]
    {
        let mut filled = 0;
        while filled < N {
            let count = unsafe {
                libc::getrandom(
                    out.as_mut_ptr().add(filled) as *mut core::ffi::c_void,
                    N - filled,
                    0,
                )
            };
            if count < 0 {
                return Err(storage_err(what, std::io::Error::last_os_error()));
            }
            filled += count as usize;
        }
    }
    #[cfg(not(unix))]
    {
        let _ = what;
        return Err(AcpError::Storage(
            "the MCP credential vault requires unix getrandom".into(),
        ));
    }
    #[allow(unreachable_code)]
    Ok(out)
}

/// A fresh credential id: 12 random bytes, base64url (Orca `newBotToolCredentialId`).
pub fn new_credential_id() -> Result<String> {
    use base64::Engine;
    let bytes = random_bytes::<12>("credential id")?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes.as_slice()))
}

/// A relay grant token: 32 random bytes, base64url.
pub fn new_grant_token() -> Result<String> {
    use base64::Engine;
    let bytes = random_bytes::<32>("grant token")?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes.as_slice()))
}

/// Write `bytes` at `path` owner-only (0600), durably. `exclusive`: publish
/// only where no file is yet, never replacing one that took the name first.
pub(crate) fn write_private_file(path: &Path, bytes: &[u8], exclusive: bool) -> Result<()> {
    let temp = path.with_extension(format!("tmp-{}", uuid::Uuid::new_v4().simple()));
    let result = (|| -> std::io::Result<()> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temp)?;
        use std::io::Write;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o600))?;
        }
        if exclusive {
            std::fs::hard_link(&temp, path)?;
            std::fs::remove_file(&temp)?;
        } else {
            std::fs::rename(&temp, path)?;
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result.map_err(|e| storage_err("write vault file", e))
}

impl CredentialVault {
    /// Open (creating on first use) the vault under `dir`.
    pub fn open(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir).map_err(|e| storage_err("create vault dir", e))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
                .map_err(|e| storage_err("vault dir permissions", e))?;
        }
        let key_path = dir.join("vault.key");
        let path = dir.join("credentials.json");
        let key: Zeroizing<[u8; KEY_LEN]> = match std::fs::read(&key_path) {
            Ok(bytes) => {
                Zeroizing::new(bytes.try_into().map_err(|_| {
                    AcpError::Storage("the MCP vault key has the wrong length".into())
                })?)
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                let fresh = random_bytes::<KEY_LEN>("vault key")?;
                match write_private_file(&key_path, fresh.as_slice(), true) {
                    // The name was taken first: another writer made the key.
                    Err(_) => Zeroizing::new(
                        std::fs::read(&key_path)
                            .map_err(|e| storage_err("read vault key", e))?
                            .try_into()
                            .map_err(|_| {
                                AcpError::Storage("the MCP vault key has the wrong length".into())
                            })?,
                    ),
                    Ok(()) => fresh,
                }
            }
            Err(err) => return Err(storage_err("read vault key", err)),
        };
        Ok(Self {
            path,
            key,
            writer: std::sync::Mutex::new(()),
        })
    }

    /// Where the sealed entries live.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The sign-in stored under `id`, when it holds one that opens.
    pub fn oauth(&self, id: &str) -> Option<OAuthEntry> {
        self.snapshot().ok()?.oauth(id)
    }

    /// The saved-header credential stored under `id`.
    pub fn credential(&self, id: &str) -> Option<HeadersCredential> {
        self.snapshot().ok()?.credential(id)
    }

    fn read_text(&self) -> Result<Option<String>> {
        match std::fs::read_to_string(&self.path) {
            Ok(text) => Ok(Some(text)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(storage_err("read credential vault", err)),
        }
    }

    /// The vault as it stands.
    pub fn snapshot(&self) -> Result<VaultSnapshot> {
        let text = self.read_text()?;
        let mut snapshot = VaultSnapshot::default();
        let stored: Option<StoredFile> = text
            .as_deref()
            .and_then(|text| serde_json::from_str::<StoredFile>(text).ok())
            .filter(|stored| stored.version == 1);
        for (id, sealed) in stored.into_iter().flat_map(|stored| stored.entries) {
            match self.open_entry(&id, &sealed) {
                Some(entry) => {
                    snapshot.entries.insert(id, entry);
                }
                None => {
                    snapshot.unreadable.insert(id);
                }
            }
        }
        Ok(snapshot)
    }

    fn open_entry(&self, id: &str, sealed: &str) -> Option<VaultEntry> {
        use base64::Engine;
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(sealed)
            .ok()?;
        if bytes.len() <= NONCE_LEN {
            return None;
        }
        let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(self.key.as_slice()));
        let mut aad = MAGIC.to_vec();
        aad.extend_from_slice(id.as_bytes());
        let plain = cipher
            .decrypt(
                Nonce::from_slice(&bytes[..NONCE_LEN]),
                Payload {
                    msg: &bytes[NONCE_LEN..],
                    aad: &aad,
                },
            )
            .ok()?;
        serde_json::from_slice(&plain).ok()
    }

    fn seal_entry(&self, id: &str, entry: &VaultEntry) -> Result<String> {
        use base64::Engine;
        let plain = serde_json::to_vec(entry).map_err(|e| storage_err("seal entry", e))?;
        let nonce = random_bytes::<NONCE_LEN>("entry nonce")?;
        let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(self.key.as_slice()));
        let mut aad = MAGIC.to_vec();
        aad.extend_from_slice(id.as_bytes());
        let sealed = cipher
            .encrypt(
                Nonce::from_slice(nonce.as_slice()),
                Payload {
                    msg: &plain,
                    aad: &aad,
                },
            )
            .map_err(|_| AcpError::Storage("vault encryption failed".into()))?;
        let mut out = nonce.as_slice().to_vec();
        out.extend(sealed);
        Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(out))
    }

    /// Run `edit` on the stored file and publish it only while no other
    /// writer changed it since it was read (Orca `publish`).
    ///
    /// `Ok(None)`: the edit chose to write nothing (`Ok(None)` from `edit`),
    /// or the file changed under it so nothing was published.
    fn publish<T>(
        &self,
        edit: impl FnOnce(&mut StoredEdit<'_>) -> Result<Option<T>>,
    ) -> Result<Option<T>> {
        let _writer = self
            .writer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let before = self.read_text()?;
        let mut stored: StoredFile = before
            .as_deref()
            .and_then(|text| serde_json::from_str::<StoredFile>(text).ok())
            .unwrap_or(StoredFile {
                version: 1,
                entries: BTreeMap::new(),
            });
        let Some(outcome) = edit(&mut StoredEdit {
            vault: self,
            entries: &mut stored.entries,
        })?
        else {
            return Ok(None);
        };
        if stored.entries.is_empty() {
            // An empty vault goes: nothing in it can be missed.
            match &before {
                Some(text) if self.read_text()?.as_deref() == Some(text.as_str()) => {
                    let _ = std::fs::remove_file(&self.path);
                    return Ok(Some(outcome));
                }
                None => return Ok(Some(outcome)),
                _ => return Ok(None),
            }
        }
        let text = serde_json::to_string(&stored).map_err(|e| storage_err("serialize vault", e))?;
        if Some(text.as_str()) == before.as_deref() {
            return Ok(Some(outcome));
        }
        if self.read_text()?.as_deref() != before.as_deref() {
            return Ok(None);
        }
        write_private_file(&self.path, text.as_bytes(), false)?;
        Ok(Some(outcome))
    }

    // ── Account-usage secrets ───────────────────────────────────────

    fn usage_id(provider: &str) -> String {
        format!("{USAGE_CREDENTIAL_PREFIX}{provider}")
    }

    /// Save `fields` for a usage provider. A field left out keeps its saved
    /// value; a blank one is dropped. No fields left: the entry is removed.
    pub fn put_usage_secret(
        &self,
        provider: &str,
        fields: &BTreeMap<String, String>,
    ) -> Result<()> {
        let id = Self::usage_id(provider);
        self.publish(|stored| {
            let mut next = match stored.open(&id) {
                Some(VaultEntry::UsageSecret { fields }) => fields,
                _ => BTreeMap::new(),
            };
            for (field, value) in fields {
                if value.trim().is_empty() {
                    next.remove(field);
                } else {
                    next.insert(field.clone(), value.trim().to_string());
                }
            }
            if next.is_empty() {
                stored.entries.remove(&id);
            } else {
                stored.put(&id, &VaultEntry::UsageSecret { fields: next })?;
            }
            Ok(Some(()))
        })?;
        Ok(())
    }

    /// The saved fields of a usage provider, values included. Daemon-side
    /// use only: they never go to a browser, a harness or a log.
    pub fn usage_secret(&self, provider: &str) -> Result<BTreeMap<String, String>> {
        Ok(self
            .snapshot()?
            .entries
            .get(&Self::usage_id(provider))
            .and_then(|entry| match entry {
                VaultEntry::UsageSecret { fields } => Some(fields.clone()),
                _ => None,
            })
            .unwrap_or_default())
    }

    /// The names of the fields saved for a usage provider.
    pub fn usage_secret_fields(&self, provider: &str) -> Vec<String> {
        self.usage_secret(provider)
            .map(|fields| fields.keys().cloned().collect())
            .unwrap_or_default()
    }

    /// Forget a usage provider's saved fields. Whether anything was saved.
    pub fn remove_usage_secret(&self, provider: &str) -> Result<bool> {
        let id = Self::usage_id(provider);
        let removed = self.publish(|stored| Ok(Some(stored.entries.remove(&id).is_some())))?;
        Ok(removed.unwrap_or(false))
    }

    /// Add saved-header credentials and drop removed ones. Saved headers
    /// never replace a sign-in. Answers the sign-ins it dropped, for the
    /// caller to revoke.
    pub fn change(
        &self,
        added: &BTreeMap<String, HeadersCredential>,
        removed: &BTreeSet<String>,
    ) -> Result<Vec<OAuthEntry>> {
        if added.is_empty() && removed.is_empty() {
            return Ok(Vec::new());
        }
        self.publish(|stored| {
            let mut dropped = Vec::new();
            for id in removed {
                // Never delete an entry that does not open here: unreadable
                // envelopes stay untouched on disk.
                match stored.open(id) {
                    Some(VaultEntry::Oauth(oauth)) => {
                        dropped.push(oauth);
                        stored.entries.remove(id);
                    }
                    Some(_) => {
                        stored.entries.remove(id);
                    }
                    None => {}
                }
            }
            for (id, credential) in added {
                if matches!(stored.open(id), Some(VaultEntry::Oauth(_))) {
                    // A sign-in is managed by the sign-in flow alone.
                    return Err(AcpError::Conflict(format!(
                        "credential `{id}` holds a sign-in and takes no saved headers"
                    )));
                }
                stored.put(
                    id,
                    &VaultEntry::Headers {
                        url: credential.url.clone(),
                        headers: credential.headers.clone(),
                    },
                )?;
            }
            Ok(Some(dropped))
        })
        .map(|published| published.unwrap_or_default())
    }

    /// Commit a sign-in in one step: `change` gets the stored entry (`None`
    /// when there is none) and answers the next one. Each commit bumps the
    /// revision, except a `status_only` one (no tokens change), so a refresh
    /// under way still commits its tokens. `replace_unreadable`: commit only
    /// over an entry that does not open here.
    ///
    /// `Ok(None)`: the change left the entry as it was, or the file changed
    /// under the commit.
    pub fn commit_oauth(
        &self,
        id: &str,
        status_only: bool,
        replace_unreadable: bool,
        change: impl FnOnce(Option<OAuthEntry>) -> OAuthChange,
    ) -> Result<Option<OAuthCommit>> {
        self.publish(|stored| {
            let unreadable = stored.unreadable(id);
            if replace_unreadable != unreadable {
                return Ok(None);
            }
            let current = match stored.open(id) {
                Some(VaultEntry::Oauth(entry)) => Some(entry),
                Some(_) => {
                    // Saved headers never replace a sign-in, nor the reverse.
                    return Ok(None);
                }
                None => None,
            };
            let next = match change(current.clone()) {
                OAuthChange::Leave => return Ok(None),
                OAuthChange::Remove => {
                    if stored.entries.remove(id).is_none() {
                        return Ok(None);
                    }
                    return Ok(Some(OAuthCommit {
                        entry: None,
                        ended: current,
                    }));
                }
                OAuthChange::Replace { url, grant, record } => (url, grant, record),
            };
            let (url, grant, record) = next;
            // `(current?.revision ?? 0) + (statusOnly && current ? 0 : 1)`.
            let revision = current.as_ref().map_or(0, |entry| entry.revision)
                + u64::from(!(status_only && current.is_some()));
            let entry = OAuthEntry {
                url,
                grant,
                revision,
                record,
            };
            stored.put(id, &VaultEntry::Oauth(entry.clone()))?;
            let ended = current
                .filter(|previous| previous.grant != entry.grant || previous.url != entry.url);
            Ok(Some(OAuthCommit {
                entry: Some(entry),
                ended,
            }))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vault() -> (tempfile::TempDir, CredentialVault) {
        let dir = tempfile::tempdir().unwrap();
        let vault = CredentialVault::open(&dir.path().join("mcp")).unwrap();
        (dir, vault)
    }

    fn sign_in(url: &str, grant: u64) -> OAuthChange {
        OAuthChange::Replace {
            url: url.into(),
            grant,
            record: OAuthRecord {
                resource: url.into(),
                issuer: Some("https://auth.example.test".into()),
                tokens: Some(OAuthTokens {
                    access_token: "at-1".into(),
                    token_type: "Bearer".into(),
                    refresh_token: Some("rt".into()),
                    expires_in: Some(3600),
                    scope: None,
                }),
                obtained_at: Some(1_000),
                ..Default::default()
            },
        }
    }

    #[test]
    fn saved_headers_are_sealed_and_bound_to_their_id() {
        let (_dir, vault) = vault();
        let added = BTreeMap::from([(
            "cred-0001".to_string(),
            HeadersCredential {
                url: "https://mcp.example.test/mcp".into(),
                headers: BTreeMap::from([(
                    "authorization".to_string(),
                    "Bearer sk-live".to_string(),
                )]),
            },
        )]);
        vault.change(&added, &BTreeSet::new()).unwrap();
        let snapshot = vault.snapshot().unwrap();
        assert_eq!(
            snapshot.credential("cred-0001").as_ref(),
            added.get("cred-0001")
        );
        assert_eq!(snapshot.header_names("cred-0001"), vec!["authorization"]);
        assert!(snapshot.has("cred-0001"));
        assert!(!snapshot.is_unreadable("cred-0001"));
        // The file on disk holds no plaintext secret, and is owner-only.
        let text = std::fs::read_to_string(vault.path()).unwrap();
        assert!(!text.contains("sk-live"));
        assert!(!text.contains("mcp.example.test"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(vault.path())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
        // An entry cannot be read back under another id.
        assert!(vault.snapshot().unwrap().credential("cred-0002").is_none());
        // Removing the last entry empties the vault file away.
        vault
            .change(&BTreeMap::new(), &BTreeSet::from(["cred-0001".to_string()]))
            .unwrap();
        assert!(vault.snapshot().unwrap().entries.is_empty());
    }

    #[test]
    fn a_sign_in_commits_with_revisions_and_never_over_headers() {
        let (_dir, vault) = vault();
        let url = "https://mcp.example.test/mcp";
        let commit = vault
            .commit_oauth("cred-0001", false, false, |_| sign_in(url, 1))
            .unwrap()
            .unwrap();
        assert_eq!(commit.entry.as_ref().unwrap().revision, 1);
        assert!(commit.ended.is_none());
        // A status-only commit keeps the revision.
        let commit = vault
            .commit_oauth("cred-0001", true, false, |current| {
                let mut next = current.unwrap();
                next.record.problem = Some(McpSignInProblem::Unreachable);
                OAuthChange::Replace {
                    url: next.url,
                    grant: next.grant,
                    record: next.record,
                }
            })
            .unwrap()
            .unwrap();
        assert_eq!(commit.entry.as_ref().unwrap().revision, 1);
        assert_eq!(
            commit.entry.as_ref().unwrap().record.problem,
            Some(McpSignInProblem::Unreachable)
        );
        // A new grant ends the one it replaced.
        let commit = vault
            .commit_oauth("cred-0001", false, false, |_| sign_in(url, 2))
            .unwrap()
            .unwrap();
        assert_eq!(commit.entry.as_ref().unwrap().grant, 2);
        assert_eq!(commit.ended.as_ref().unwrap().grant, 1);
        // Saved headers never replace a sign-in.
        let refused = vault.change(
            &BTreeMap::from([(
                "cred-0001".to_string(),
                HeadersCredential {
                    url: "https://other.test".into(),
                    headers: BTreeMap::new(),
                },
            )]),
            &BTreeSet::new(),
        );
        assert!(refused.is_err());
        let snapshot = vault.snapshot().unwrap();
        assert!(snapshot.oauth("cred-0001").is_some());
        assert!(snapshot.credential("cred-0001").is_none());
        // A fingerprint names the grant, never the token.
        let prints = snapshot.fingerprints(&BTreeSet::from(["cred-0001".to_string()]));
        assert_eq!(prints["cred-0001"][2], 2);
        assert!(!prints["cred-0001"].to_string().contains("at-1"));
        // Removing it hands the sign-in back for revocation.
        let dropped = vault
            .change(&BTreeMap::new(), &BTreeSet::from(["cred-0001".to_string()]))
            .unwrap();
        assert_eq!(dropped.len(), 1);
        assert!(!vault.snapshot().unwrap().has("cred-0001"));
    }

    #[test]
    fn an_entry_under_another_key_is_unreadable_and_left_alone() {
        let (_dir, vault) = vault();
        let sealed = vault
            .seal_entry(
                "cred-0001",
                &VaultEntry::Headers {
                    url: "https://mcp.example.test".into(),
                    headers: BTreeMap::new(),
                },
            )
            .unwrap();
        // Published under another id, as after a reset key: it does not open.
        let stored = serde_json::to_string(&StoredFile {
            version: 1,
            entries: BTreeMap::from([("cred-0002".to_string(), sealed)]),
        })
        .unwrap();
        std::fs::write(vault.path(), stored).unwrap();
        let snapshot = vault.snapshot().unwrap();
        assert!(snapshot.is_unreadable("cred-0002"));
        assert!(snapshot.has("cred-0002"));
        // Never deleted by a removal; replaced only on purpose.
        assert!(
            vault
                .change(&BTreeMap::new(), &BTreeSet::from(["cred-0002".to_string()]))
                .unwrap()
                .is_empty()
        );
        assert!(vault.snapshot().unwrap().is_unreadable("cred-0002"));
        assert!(
            vault
                .commit_oauth("cred-0002", false, false, |_| sign_in("https://x.test", 0))
                .unwrap()
                .is_none(),
            "a plain commit never writes over an unreadable entry"
        );
        let replaced = vault
            .commit_oauth("cred-0002", false, true, |_| sign_in("https://x.test", 0))
            .unwrap()
            .expect("an unreadable entry is replaced when asked");
        assert!(replaced.entry.is_some());
        assert!(!vault.snapshot().unwrap().is_unreadable("cred-0002"));
    }

    #[test]
    fn removing_a_sign_in_reports_it_and_leaving_writes_nothing() {
        let (_dir, vault) = vault();
        assert!(
            vault
                .commit_oauth("cred-0001", false, false, |_| OAuthChange::Remove)
                .unwrap()
                .is_none(),
            "nothing is stored to remove"
        );
        vault
            .commit_oauth("cred-0001", false, false, |_| sign_in("https://x.test", 0))
            .unwrap()
            .unwrap();
        let before = std::fs::read_to_string(vault.path()).unwrap();
        assert!(
            vault
                .commit_oauth("cred-0001", false, false, |_| OAuthChange::Leave)
                .unwrap()
                .is_none()
        );
        assert_eq!(std::fs::read_to_string(vault.path()).unwrap(), before);
        let removed = vault
            .commit_oauth("cred-0001", false, false, |_| OAuthChange::Remove)
            .unwrap()
            .unwrap();
        assert!(removed.entry.is_none());
        assert_eq!(removed.ended.unwrap().grant, 0);
    }

    #[test]
    fn usage_secrets_are_sealed_apart_from_mcp_entries() {
        let (_dir, vault) = vault();
        let provider = "deepseek";
        vault
            .put_usage_secret(
                provider,
                &BTreeMap::from([("api_key".to_string(), " sk-test ".to_string())]),
            )
            .unwrap();
        vault
            .change(
                &BTreeMap::from([(
                    "srv".to_string(),
                    HeadersCredential {
                        url: "https://example.com".into(),
                        headers: BTreeMap::from([(
                            "Authorization".to_string(),
                            "Bearer x".to_string(),
                        )]),
                    },
                )]),
                &std::collections::BTreeSet::new(),
            )
            .unwrap();
        assert_eq!(vault.usage_secret_fields(provider), vec!["api_key"]);
        assert_eq!(
            vault
                .usage_secret(provider)
                .unwrap()
                .get("api_key")
                .map(String::as_str),
            Some("sk-test")
        );
        // The sealed file holds no plaintext, and usage ids are no MCP ids.
        let sealed = std::fs::read_to_string(vault.path()).unwrap();
        assert!(!sealed.contains("sk-test"));
        let snapshot = vault.snapshot().unwrap();
        assert!(snapshot.oauth(&format!("usage:{provider}")).is_none());
        assert!(snapshot.credential(&format!("usage:{provider}")).is_none());
        assert!(snapshot.credential("srv").is_some());
        assert!(
            snapshot
                .fingerprints(&std::collections::BTreeSet::from([format!(
                    "usage:{provider}"
                )]))
                .values()
                .all(|print| print.is_null())
        );
        // A blank value drops its field; the last one gone drops the entry.
        vault
            .put_usage_secret(
                provider,
                &BTreeMap::from([("api_key".to_string(), String::new())]),
            )
            .unwrap();
        assert!(vault.usage_secret_fields(provider).is_empty());
        vault
            .put_usage_secret(
                provider,
                &BTreeMap::from([("api_key".to_string(), "k".to_string())]),
            )
            .unwrap();
        assert!(vault.remove_usage_secret(provider).unwrap());
        assert!(!vault.remove_usage_secret(provider).unwrap());
        assert!(
            vault.credential("srv").is_some(),
            "MCP entries are untouched"
        );
    }
}
