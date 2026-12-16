//! 附件 blob 的本地目录后端。
//!
//! 把 [`crate::storage::blob::BlobStore`] 落到一个固定的本地目录
//! (`state_dir/wiki-attachments`,由 [`local_fs::LocalStore`] 做路径沙箱、
//! 原子替换和按路径加锁)。key 直接就是目录下的相对路径。

use std::sync::Arc;

use async_trait::async_trait;
use local_fs::{LocalFsError, LocalStore};

use super::blob::BlobStore;
use super::error::{Error, Result};

pub struct LocalBlobStore {
    store: LocalStore,
}

impl LocalBlobStore {
    /// 把 blob 存在 `root` 目录下;目录由第一次写入创建。
    pub fn new(root: impl Into<std::path::PathBuf>) -> Arc<Self> {
        Arc::new(Self {
            store: LocalStore::new(root),
        })
    }

    /// blob 所在的宿主机目录。
    pub fn root(&self) -> &std::path::Path {
        self.store.root()
    }

    fn map_err(key: &str, error: LocalFsError) -> Error {
        if error.is_not_found() {
            Error::NotFound(format!("{key} (blob)"))
        } else {
            Error::Unknown(format!("blob backend: {error}"))
        }
    }
}

#[async_trait]
impl BlobStore for LocalBlobStore {
    async fn put(&self, key: &str, data: Vec<u8>) -> Result<()> {
        self.store
            .write_bytes(key, data)
            .await
            .map_err(|e| Self::map_err(key, e))
    }

    async fn get(&self, key: &str) -> Result<Vec<u8>> {
        self.store
            .read_bytes(key)
            .await
            .map_err(|e| Self::map_err(key, e))
    }

    async fn delete(&self, key: &str) -> Result<()> {
        // 幂等:目标不存在也算删净。
        self.store
            .delete(key)
            .await
            .map_err(|e| Self::map_err(key, e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn put_get_delete_roundtrip_and_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let store = LocalBlobStore::new(dir.path());
        let payload = b"\x89PNG\r\n\x1a\nlocal-blob-bytes".to_vec();
        store
            .put("attachments/e1/a.png", payload.clone())
            .await
            .unwrap();
        assert_eq!(store.get("attachments/e1/a.png").await.unwrap(), payload);
        assert!(store.root().join("attachments/e1/a.png").is_file());

        store
            .put("attachments/e1/a.png", b"v2-longer".to_vec())
            .await
            .unwrap();
        assert_eq!(
            store.get("attachments/e1/a.png").await.unwrap(),
            b"v2-longer"
        );

        assert!(matches!(
            store.get("attachments/e1/missing.png").await,
            Err(Error::NotFound(_))
        ));

        store.delete("attachments/e1/a.png").await.unwrap();
        assert!(matches!(
            store.get("attachments/e1/a.png").await,
            Err(Error::NotFound(_))
        ));
        // 删除不存在的 key 是幂等成功。
        store.delete("attachments/e1/a.png").await.unwrap();
    }

    #[tokio::test]
    async fn keys_cannot_leave_the_blob_directory() {
        let dir = tempfile::tempdir().unwrap();
        let store = LocalBlobStore::new(dir.path());
        for key in ["../escape.bin", "a/../../escape.bin"] {
            assert!(store.put(key, vec![1]).await.is_err(), "{key}");
            assert!(store.get(key).await.is_err(), "{key}");
        }
    }
}
