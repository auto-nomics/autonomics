//! Application-layer sealing for secrets kept in `config.db`
//! (`AES-256-GCM`, the same construction as the host MCP credential vault).
//!
//! The key is a random 32-byte file (`<state_dir>/config.key`, or
//! `AUTONOMICS_CONFIG_KEY_FILE`), owner-only. A sealed value is
//! `enc:v1:<base64url(nonce || ciphertext+tag)>` and is bound to its scope —
//! `namespace:entity:field` — as associated data, so a ciphertext copied
//! under another row does not open.
//!
//! Nothing here defends against a hostile same-uid process or a copied state
//! folder; that is out of scope for any in-process credential store.

use std::io::Write;
use std::path::Path;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use zeroize::Zeroizing;

use crate::{ConfigError, Result};

const PREFIX: &str = "enc:v1:";
const AAD_PREFIX: &[u8] = b"AUTONOMICS_CONFIG_SECRET_V1\0";
const NONCE_LEN: usize = 12;
const KEY_LEN: usize = 32;

/// Placeholder written in place of a secret by redacted exports.
pub const REDACTED: &str = "<redacted>";

/// Whether a stored value is sealed (rather than legacy plaintext).
pub fn is_sealed(stored: &str) -> bool {
    stored.starts_with(PREFIX)
}

/// The sealing key.
pub struct SecretBox {
    key: Zeroizing<[u8; KEY_LEN]>,
}

impl SecretBox {
    /// Seal `plaintext` under `scope`.
    pub fn seal(&self, scope: &str, plaintext: &[u8]) -> String {
        let cipher = Aes256Gcm::new_from_slice(self.key.as_ref()).expect("32-byte key");
        let mut nonce = Zeroizing::new([0u8; NONCE_LEN]);
        getrandom::fill(nonce.as_mut()).expect("OS random");
        let mut aad = Vec::with_capacity(AAD_PREFIX.len() + scope.len());
        aad.extend_from_slice(AAD_PREFIX);
        aad.extend_from_slice(scope.as_bytes());
        let sealed = cipher
            .encrypt(
                Nonce::from_slice(nonce.as_ref()),
                Payload {
                    msg: plaintext,
                    aad: &aad,
                },
            )
            .expect("AES-GCM encryption cannot fail in memory");
        let mut body = Vec::with_capacity(NONCE_LEN + sealed.len());
        body.extend_from_slice(nonce.as_ref());
        body.extend_from_slice(&sealed);
        format!(
            "{PREFIX}{}",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(body)
        )
    }

    /// Open a sealed value stored under `scope`. Fails when the value was
    /// sealed under another scope or with another key.
    pub fn open(&self, scope: &str, stored: &str) -> Result<Vec<u8>> {
        let body = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(stored.trim_start_matches(PREFIX))
            .map_err(|_| ConfigError::Secret("sealed value is not valid base64".into()))?;
        if body.len() <= NONCE_LEN {
            return Err(ConfigError::Secret("sealed value is truncated".into()));
        }
        let cipher = Aes256Gcm::new_from_slice(self.key.as_ref()).expect("32-byte key");
        let mut aad = Vec::with_capacity(AAD_PREFIX.len() + scope.len());
        aad.extend_from_slice(AAD_PREFIX);
        aad.extend_from_slice(scope.as_bytes());
        let opened = cipher
            .decrypt(
                Nonce::from_slice(&body[..NONCE_LEN]),
                Payload {
                    msg: &body[NONCE_LEN..],
                    aad: &aad,
                },
            )
            .map_err(|_| {
                ConfigError::Secret(format!(
                    "cannot open the secret stored for `{scope}`: it was sealed with another key"
                ))
            })?;
        Ok(Zeroizing::new(opened).to_vec())
    }

    /// Load a stored secret: legacy plaintext comes back as it is, sealed
    /// values are opened under `scope`.
    pub fn reveal(&self, scope: &str, stored: &str) -> Result<String> {
        if !is_sealed(stored) {
            return Ok(stored.to_string());
        }
        let bytes = self.open(scope, stored)?;
        String::from_utf8(bytes)
            .map_err(|_| ConfigError::Secret(format!("`{scope}` is not valid UTF-8")))
    }

    /// Store a secret, sealing it under `scope`. Empty values stay empty so
    /// "no credential" is never a ciphertext.
    pub fn protect(&self, scope: &str, plaintext: &str) -> String {
        if plaintext.is_empty() {
            return String::new();
        }
        self.seal(scope, plaintext.as_bytes())
    }

    /// A key that lives only in memory (in-memory stores and tests).
    pub fn ephemeral() -> Self {
        let mut key = Zeroizing::new([0u8; KEY_LEN]);
        getrandom::fill(key.as_mut()).expect("OS random");
        Self { key }
    }

    /// Load the key from `path`.
    pub fn load(path: &Path) -> Result<Self> {
        let bytes = std::fs::read(path).map_err(|e| ConfigError::Key {
            path: path.to_path_buf(),
            source: e,
        })?;
        let found = bytes.len();
        let key = Zeroizing::new(bytes.try_into().map_err(|_| ConfigError::Key {
            path: path.to_path_buf(),
            source: std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("expected {KEY_LEN} bytes, found {found}"),
            ),
        })?);
        Ok(Self { key })
    }

    /// Load the key from `path`, creating it with OS randomness when absent.
    ///
    /// Creation is atomic: when two processes open a fresh configuration
    /// database at once, one key is created and both load that same key.
    pub fn load_or_create(path: &Path) -> Result<Self> {
        match Self::load(path) {
            Ok(existing) => return Ok(existing),
            Err(ConfigError::Key { source, .. })
                if source.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let mut key = Zeroizing::new([0u8; KEY_LEN]);
        getrandom::fill(key.as_mut()).map_err(|e| ConfigError::Key {
            path: path.to_path_buf(),
            source: std::io::Error::other(e.to_string()),
        })?;
        let candidate = Self { key };
        // `true` when this call's key became the one on disk.
        if candidate.publish(path)? {
            Ok(candidate)
        } else {
            // Another process published its key first; use that one.
            Self::load(path)
        }
    }

    /// Put this key at `path` unless a key is already there. Returns
    /// whether this key is now the one at `path`.
    fn publish(&self, path: &Path) -> Result<bool> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| ConfigError::Key {
                    path: path.to_path_buf(),
                    source: e,
                })?;
            }
        }
        // A private temporary beside the destination, so the key is
        // complete and owner-only before anyone can read it under `path`.
        let mut nonce = Zeroizing::new([0u8; 8]);
        getrandom::fill(nonce.as_mut()).expect("OS random");
        let tmp = path.with_extension(format!("key.{}.tmp", hex(nonce.as_ref())));
        let written = (|| -> std::io::Result<()> {
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&tmp)?;
            file.write_all(self.key.as_ref())?;
            file.sync_all()
        })();
        if let Err(source) = written {
            let _ = std::fs::remove_file(&tmp);
            return Err(ConfigError::Key {
                path: path.to_path_buf(),
                source,
            });
        }
        // Linking fails when `path` exists, which makes this the one
        // decision point; a rename would silently replace a peer's key.
        #[cfg(unix)]
        let installed = match std::fs::hard_link(&tmp, path) {
            Ok(()) => true,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => false,
            Err(source) => {
                let _ = std::fs::remove_file(&tmp);
                return Err(ConfigError::Key {
                    path: path.to_path_buf(),
                    source,
                });
            }
        };
        #[cfg(not(unix))]
        let installed = match std::fs::rename(&tmp, path) {
            Ok(()) => true,
            Err(source) => {
                let _ = std::fs::remove_file(&tmp);
                return Err(ConfigError::Key {
                    path: path.to_path_buf(),
                    source,
                });
            }
        };
        let _ = std::fs::remove_file(&tmp);
        Ok(installed)
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_box() -> SecretBox {
        SecretBox::ephemeral()
    }

    #[test]
    fn seal_and_reveal_round_trip() {
        let sb = test_box();
        let sealed = sb.protect("providers:openai:api_key", "sk-test");
        assert!(is_sealed(&sealed));
        assert!(!sealed.contains("sk-test"));
        assert_eq!(
            sb.reveal("providers:openai:api_key", &sealed).unwrap(),
            "sk-test"
        );
    }

    #[test]
    fn ciphertext_is_bound_to_its_scope() {
        let sb = test_box();
        let sealed = sb.protect("providers:openai:api_key", "sk-test");
        assert!(sb.open("providers:gemini:api_key", &sealed).is_err());
    }

    #[test]
    fn tampered_ciphertext_is_refused() {
        let sb = test_box();
        let mut sealed = sb.protect("runtime.oauth:gemini_client_secret", "s");
        let last = sealed.pop().unwrap();
        sealed.push(if last == 'A' { 'B' } else { 'A' });
        assert!(
            sb.open("runtime.oauth:gemini_client_secret", &sealed)
                .is_err()
        );
    }

    #[test]
    fn legacy_plaintext_and_empty_values_pass_through() {
        let sb = test_box();
        assert_eq!(sb.reveal("s", "plain").unwrap(), "plain");
        assert_eq!(sb.protect("s", ""), "");
    }

    #[test]
    fn two_keys_do_not_open_each_other() {
        let dir = tempfile::tempdir().unwrap();
        let a = SecretBox::load_or_create(&dir.path().join("a.key")).unwrap();
        let b = SecretBox::load_or_create(&dir.path().join("b.key")).unwrap();
        let sealed = a.protect("s", "v");
        assert!(b.open("s", &sealed).is_err());
        let reloaded = SecretBox::load(&dir.path().join("a.key")).unwrap();
        assert_eq!(reloaded.open("s", &sealed).unwrap(), b"v");
    }

    #[test]
    fn concurrent_first_creation_yields_one_shared_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.key");
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let path = path.clone();
                std::thread::spawn(move || SecretBox::load_or_create(&path).unwrap())
            })
            .collect();
        let sealed = handles
            .into_iter()
            .map(|handle| {
                let sb = handle.join().unwrap();
                sb.protect("scope", "same-key")
            })
            .collect::<Vec<_>>();
        let on_disk = SecretBox::load(&path).unwrap();
        // Every creator sealed with the key that ended up on disk.
        for value in &sealed {
            assert_eq!(on_disk.open("scope", value).unwrap(), b"same-key");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }
}
