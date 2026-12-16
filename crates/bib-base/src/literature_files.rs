//! The bibliography's original files, kept in one local directory.
//!
//! Full texts, attachments, extracted text and figures live under
//! `state_dir/literature/<article>/…`. The rows of `bib.db` address them by a
//! stable string, `local://literature/<article>/…`, and older rows by
//! `vfs://literature/…` or a bare `/literature/…` path. Every spelling names
//! the same file; [`LiteratureFiles`] resolves the address and performs the
//! I/O, so no stored row had to change.
//!
//! An address outside `literature/` — for example a file an agent downloaded
//! into its workspace and then attached — is read from the optional
//! *workspace* directory, the former root mount.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use bytes::Bytes;
use futures::Stream;
use local_fs::{AtomicLocalWriter, LocalFsError, LocalStore, uri};

/// Name of the literature directory under the state directory, and of the
/// path segment every persisted address carries.
pub const LITERATURE_DIR: &str = "literature";

/// Canonical prefix of a persisted full-text address.
pub const LITERATURE_URI_PREFIX: &str = "local://literature/";

#[derive(Clone)]
pub struct LiteratureFiles {
    literature: Arc<LocalStore>,
    /// Where addresses outside `literature/` are read; absent in hosts that
    /// offer no workspace.
    workspace: Option<Arc<LocalStore>>,
}

impl std::fmt::Debug for LiteratureFiles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiteratureFiles")
            .field("literature", &self.literature.root())
            .field(
                "workspace",
                &self.workspace.as_ref().map(|store| store.root()),
            )
            .finish()
    }
}

/// Strip one percent-encoding layer from a `local://` address. The stored
/// file names keep their own component encoding underneath.
fn decode_address(rest: &str) -> Result<String, LocalFsError> {
    uri::decode_path(rest).map_err(|reason| LocalFsError::InvalidPath(rest.to_owned(), reason))
}

/// Split a stored-file address into the store that owns it and the path
/// inside that store.
fn split(
    literature: &Arc<LocalStore>,
    workspace: &Option<Arc<LocalStore>>,
    address: &str,
) -> Result<(Arc<LocalStore>, String), LocalFsError> {
    let reject = |reason: &'static str| LocalFsError::InvalidPath(address.to_owned(), reason);
    let path = match uri::split_scheme(address) {
        Some(("local", rest)) => decode_address(rest.trim_start_matches('/'))?,
        Some(("vfs", rest)) => rest.trim_start_matches('/').to_owned(),
        Some(_) => return Err(reject("is not a bibliography file address")),
        None => address.trim_start_matches('/').to_owned(),
    };
    match path.strip_prefix(LITERATURE_DIR) {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => {
            Ok((literature.clone(), rest.trim_start_matches('/').to_owned()))
        }
        _ => match workspace {
            Some(workspace) => Ok((workspace.clone(), path)),
            None => Err(reject("is outside the literature directory")),
        },
    }
}

/// Whether `raw` names a bibliography file: `local://literature/…`, the older
/// `vfs://literature/…`, or a bare `/literature/…` path. Web URLs and other
/// domains are not stored files.
pub fn literature_address(raw: &str) -> Option<String> {
    let path = match uri::split_scheme(raw) {
        Some(("local", rest)) => rest,
        Some(("vfs", rest)) => rest,
        None => raw,
        Some(_) => return None,
    };
    let path = path.trim_start_matches('/');
    (path == LITERATURE_DIR || path.starts_with(&format!("{LITERATURE_DIR}/")))
        .then(|| raw.to_owned())
}

impl LiteratureFiles {
    /// Address `literature_root` without creating it.
    pub fn new(literature_root: impl Into<PathBuf>) -> Self {
        Self {
            literature: Arc::new(LocalStore::new(literature_root)),
            workspace: None,
        }
    }

    /// Serve addresses outside `literature/` from `workspace_root`.
    pub fn with_workspace(mut self, workspace_root: impl Into<PathBuf>) -> Self {
        self.workspace = Some(Arc::new(LocalStore::new(workspace_root)));
        self
    }

    /// A throwaway store for tests: one temporary directory serves both the
    /// literature and the workspace addresses.
    pub fn new_temp() -> Self {
        let store = Arc::new(LocalStore::new_temp());
        Self {
            literature: store.clone(),
            workspace: Some(store),
        }
    }

    /// The literature directory.
    pub fn root(&self) -> &Path {
        self.literature.root()
    }

    /// Host path of a stored file. The path need not exist yet.
    pub fn host_path(&self, address: &str) -> Result<PathBuf, LocalFsError> {
        let (store, path) = self.split(address)?;
        store.local_path(&path)
    }

    fn split(&self, address: &str) -> Result<(Arc<LocalStore>, String), LocalFsError> {
        split(&self.literature, &self.workspace, address)
    }

    /// Atomically replace the stored file with `content`.
    pub async fn write_bytes(&self, address: &str, content: Vec<u8>) -> Result<(), LocalFsError> {
        let (store, path) = self.split(address)?;
        store.write_bytes(&path, content).await
    }

    /// Store `content` only when the file is absent; never overwrite.
    pub async fn write_bytes_if_absent(
        &self,
        address: &str,
        content: Vec<u8>,
    ) -> Result<(), LocalFsError> {
        let (store, path) = self.split(address)?;
        store.write_bytes_if_absent(&path, content).await
    }

    pub async fn read_bytes(&self, address: &str) -> Result<Vec<u8>, LocalFsError> {
        let (store, path) = self.split(address)?;
        store.read_bytes(&path).await
    }

    /// Read a byte range, bounding memory for large PDFs.
    pub async fn read_range(
        &self,
        address: &str,
        range: std::ops::Range<u64>,
    ) -> Result<Bytes, LocalFsError> {
        let (store, path) = self.split(address)?;
        store.read_range(&path, range).await
    }

    /// Stream a byte range while holding the file's read lock.
    pub async fn read_stream(
        &self,
        address: &str,
        range: std::ops::Range<u64>,
    ) -> Result<impl Stream<Item = Result<Bytes, LocalFsError>> + Send + 'static, LocalFsError>
    {
        let (store, path) = self.split(address)?;
        store.read_stream(&path, range).await
    }

    /// A file's length and a stream of its complete content from one
    /// consistent view.
    pub async fn read_full_stream(
        &self,
        address: &str,
    ) -> Result<
        (
            u64,
            impl Stream<Item = Result<Bytes, LocalFsError>> + Send + 'static + use<>,
        ),
        LocalFsError,
    > {
        let (store, path) = self.split(address)?;
        store.read_full_stream(&path).await
    }

    pub async fn content_length(&self, address: &str) -> Result<u64, LocalFsError> {
        let (store, path) = self.split(address)?;
        store.content_length(&path).await
    }

    /// `(size, lowercase hex sha256)` of a stored file.
    pub async fn sha256(&self, address: &str) -> Result<(u64, String), LocalFsError> {
        let (store, path) = self.split(address)?;
        store.sha256(&path).await
    }

    /// Delete a stored file. A missing file is not an error.
    pub async fn delete(&self, address: &str) -> Result<(), LocalFsError> {
        let (store, path) = self.split(address)?;
        store.delete(&path).await
    }

    /// A streaming atomic writer; nothing is visible at `address` until the
    /// writer commits.
    pub async fn atomic_writer(&self, address: &str) -> Result<AtomicLocalWriter, LocalFsError> {
        let (store, path) = self.split(address)?;
        store.atomic_writer(&path).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt;

    fn sample() -> (tempfile::TempDir, LiteratureFiles) {
        let dir = tempfile::tempdir().unwrap();
        let files = LiteratureFiles::new(dir.path().join("literature"))
            .with_workspace(dir.path().join("workspace"));
        std::fs::create_dir_all(files.root().join("doi%3A10.1%2Fx")).unwrap();
        std::fs::write(
            files.root().join("doi%3A10.1%2Fx/deadbeef-paper%20one.pdf"),
            b"pdf",
        )
        .unwrap();
        std::fs::create_dir_all(dir.path().join("workspace")).unwrap();
        std::fs::write(dir.path().join("workspace/download.bin"), b"bin").unwrap();
        (dir, files)
    }

    #[tokio::test]
    async fn every_persisted_spelling_names_the_same_file() {
        // Rows written at different times carry different prefixes; the
        // on-disk name is the component-encoded one (one decode under the URI).
        let (_dir, files) = sample();
        for address in [
            "local://literature/doi%253A10.1%252Fx/deadbeef-paper%2520one.pdf",
            "vfs://literature/doi%3A10.1%2Fx/deadbeef-paper%20one.pdf",
            "vfs:///literature/doi%3A10.1%2Fx/deadbeef-paper%20one.pdf",
            "/literature/doi%3A10.1%2Fx/deadbeef-paper%20one.pdf",
            "literature/doi%3A10.1%2Fx/deadbeef-paper%20one.pdf",
        ] {
            assert_eq!(
                files.read_bytes(address).await.unwrap(),
                b"pdf",
                "{address}"
            );
        }
    }

    #[tokio::test]
    async fn writes_land_under_the_literature_directory_only() {
        let (dir, files) = sample();
        files
            .write_bytes(
                "local://literature/a%2520b/extracted/fulltext.md",
                b"md".to_vec(),
            )
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(dir.path().join("literature/a%20b/extracted/fulltext.md")).unwrap(),
            b"md"
        );
        assert_eq!(
            files
                .host_path("local://literature/a%2520b/extracted/fulltext.md")
                .unwrap(),
            dir.path().join("literature/a%20b/extracted/fulltext.md")
        );
        assert!(matches!(
            files
                .write_bytes("local://literature/a%2520b/../../escape", b"x".to_vec())
                .await,
            Err(LocalFsError::InvalidPath(..))
        ));
    }

    #[tokio::test]
    async fn addresses_outside_literature_use_the_workspace_when_present() {
        let (_dir, files) = sample();
        assert_eq!(files.read_bytes("download.bin").await.unwrap(), b"bin");
        assert_eq!(
            files.read_bytes("local://download.bin").await.unwrap(),
            b"bin"
        );
        let bare_dir = tempfile::tempdir().unwrap();
        let bare = LiteratureFiles::new(bare_dir.path());
        assert!(matches!(
            bare.read_bytes("download.bin").await,
            Err(LocalFsError::InvalidPath(
                _,
                "is outside the literature directory"
            ))
        ));
    }

    #[tokio::test]
    async fn web_urls_and_foreign_domains_are_not_stored_files() {
        let (_dir, files) = sample();
        for address in [
            "https://example.org/paper.pdf",
            "europepmc:PMC1",
            "ht://literature/a.pdf",
        ] {
            assert!(literature_address(address).is_none(), "{address}");
            assert!(files.read_bytes(address).await.is_err(), "{address}");
        }
        assert_eq!(
            literature_address("local://literature/a/f.pdf").as_deref(),
            Some("local://literature/a/f.pdf")
        );
        assert!(literature_address("local://literature").is_some());
        assert!(literature_address("/literaturex/f.pdf").is_none());
    }

    #[tokio::test]
    async fn ranges_streams_and_deletion_go_through_the_same_routing() {
        let (_dir, files) = sample();
        assert_eq!(
            files
                .content_length("literature/doi%3A10.1%2Fx/deadbeef-paper%20one.pdf")
                .await
                .unwrap(),
            3
        );
        assert_eq!(
            files
                .read_range("/literature/doi%3A10.1%2Fx/deadbeef-paper%20one.pdf", 1..3)
                .await
                .unwrap(),
            &b"df"[..]
        );
        let (len, mut stream) = files
            .read_full_stream("local://literature/doi%253A10.1%252Fx/deadbeef-paper%2520one.pdf")
            .await
            .unwrap();
        assert_eq!(len, 3);
        let mut collected = Vec::new();
        while let Some(chunk) = stream.next().await {
            collected.extend_from_slice(&chunk.unwrap());
        }
        assert_eq!(collected, b"pdf");
        files
            .delete("/literature/doi%3A10.1%2Fx/deadbeef-paper%20one.pdf")
            .await
            .unwrap();
        assert!(
            files
                .delete("/literature/doi%3A10.1%2Fx/deadbeef-paper%20one.pdf")
                .await
                .is_ok()
        );
        assert!(matches!(
            files
                .content_length("/literature/doi%3A10.1%2Fx/deadbeef-paper%20one.pdf")
                .await,
            Err(LocalFsError::NotFound(_))
        ));
    }
}
