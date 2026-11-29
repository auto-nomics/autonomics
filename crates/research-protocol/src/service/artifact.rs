//! References to content in artifact storage.

/// Immutable content accessible to authorized readers. Verify the digest on read.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct ArtifactRef {
    pub location: String,
    pub sha256: [u8; 32],
}
