//! References to content in artifact storage.

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use sha2::{Digest, Sha256};

use crate::error::Result;

/// Immutable content accessible to authorized readers. Verify the digest on read.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct ArtifactRef {
    pub location: String,
    pub sha256: [u8; 32],
}

impl ArtifactRef {
    pub fn of(bytes: &[u8]) -> Self {
        let sha256: [u8; 32] = Sha256::digest(bytes).into();
        Self {
            location: hex(&sha256),
            sha256,
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Content-addressed storage. Content must be durable before `put` returns,
/// because an event referencing it may commit right after.
#[async_trait]
pub trait ArtifactStore: Send + Sync {
    async fn put(&self, bytes: &[u8]) -> Result<ArtifactRef>;
    /// Read the content and verify its digest.
    async fn get(&self, reference: &ArtifactRef) -> Result<Vec<u8>>;
}

/// Artifact files under one directory, named by digest.
pub struct DirectoryArtifacts {
    root: PathBuf,
}

impl DirectoryArtifacts {
    pub fn new(root: impl AsRef<Path>) -> Self {
        Self {
            root: root.as_ref().to_path_buf(),
        }
    }

    pub(crate) fn path(&self, reference: &ArtifactRef) -> PathBuf {
        self.root
            .join(&reference.location[..2])
            .join(&reference.location)
    }
}

#[async_trait]
impl ArtifactStore for DirectoryArtifacts {
    async fn put(&self, bytes: &[u8]) -> Result<ArtifactRef> {
        let reference = ArtifactRef::of(bytes);
        let path = self.path(&reference);
        if !path.exists() {
            tokio::fs::create_dir_all(path.parent().expect("digest has a parent")).await?;
            // Stage beside the target so the published name only ever holds complete content.
            let staging = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
            tokio::fs::write(&staging, bytes).await?;
            tokio::fs::rename(&staging, &path).await?;
        }
        Ok(reference)
    }

    async fn get(&self, reference: &ArtifactRef) -> Result<Vec<u8>> {
        let bytes = tokio::fs::read(self.path(reference)).await?;
        if Sha256::digest(&bytes).as_slice() != reference.sha256 {
            return Err(crate::error::Error::ArtifactTampered {
                location: reference.location.clone(),
            });
        }
        Ok(bytes)
    }
}
