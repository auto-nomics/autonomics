//! An OpenDAL access layer that keeps raw operators inside VFS policy.
//!
//! [`crate::OpendalFileStorage::resolve`] must return a bare `Operator` for
//! callers that use the OpenDAL API directly. Such an operator would
//! otherwise bypass the storage's own checks, so it is wrapped here: writes
//! through a read-only mount are refused, and an operator handed out for an
//! address that cannot be resolved refuses everything rather than falling
//! back to the default backend.

use std::sync::Arc;

use opendal::raw::{
    Access, Accessor, OpCopy, OpCreateDir, OpDelete, OpList, OpPresign, OpRead, OpRename, OpStat,
    OpWrite, PresignOperation, RpCreateDir, RpDelete, RpList, RpRead, RpWrite, oio,
};
use opendal::{Error, ErrorKind, Operator, Result};

#[derive(Clone, Copy, Debug)]
pub(crate) enum Guard {
    /// Reads pass through; every mutation is refused.
    ReadOnly,
    /// Nothing is reachable through this operator.
    Unreachable,
}

impl Guard {
    fn refuse(&self, path: &str) -> Error {
        let reason = match self {
            Self::ReadOnly => "mount is read-only",
            Self::Unreachable => "invalid VFS address",
        };
        Error::new(ErrorKind::PermissionDenied, format!("{reason}: '{path}'"))
    }

    fn check_mutation(&self, path: &str) -> Result<()> {
        Err(self.refuse(path))
    }

    fn check_read(&self, path: &str) -> Result<()> {
        match self {
            Self::ReadOnly => Ok(()),
            Self::Unreachable => Err(self.refuse(path)),
        }
    }
}

/// Wrap `operator` so every call is checked against `guard`.
pub(crate) fn guard_operator(operator: Operator, guard: Guard) -> Operator {
    Operator::from_inner(Arc::new(GuardedAccess {
        inner: operator.into_inner(),
        guard,
    }))
}

#[derive(Debug)]
struct GuardedAccess {
    inner: Accessor,
    guard: Guard,
}

impl Access for GuardedAccess {
    type Reader = oio::Reader;
    type Writer = oio::Writer;
    type Lister = oio::Lister;
    type Deleter = oio::Deleter;
    type Copier = oio::Copier;

    fn info(&self) -> Arc<opendal::raw::AccessorInfo> {
        self.inner.info()
    }

    async fn create_dir(&self, path: &str, args: OpCreateDir) -> Result<RpCreateDir> {
        self.guard.check_mutation(path)?;
        self.inner.create_dir(path, args).await
    }

    async fn stat(&self, path: &str, args: OpStat) -> Result<opendal::raw::RpStat> {
        self.guard.check_read(path)?;
        self.inner.stat(path, args).await
    }

    async fn read(&self, path: &str, args: OpRead) -> Result<(RpRead, Self::Reader)> {
        self.guard.check_read(path)?;
        self.inner.read(path, args).await
    }

    async fn write(&self, path: &str, args: OpWrite) -> Result<(RpWrite, Self::Writer)> {
        self.guard.check_mutation(path)?;
        self.inner.write(path, args).await
    }

    async fn delete(&self) -> Result<(RpDelete, Self::Deleter)> {
        self.guard.check_mutation("")?;
        self.inner.delete().await
    }

    async fn list(&self, path: &str, args: OpList) -> Result<(RpList, Self::Lister)> {
        self.guard.check_read(path)?;
        self.inner.list(path, args).await
    }

    async fn copy(
        &self,
        from: &str,
        to: &str,
        args: OpCopy,
        opts: opendal::raw::OpCopier,
    ) -> Result<(opendal::raw::RpCopy, Self::Copier)> {
        self.guard.check_mutation(to)?;
        self.guard.check_read(from)?;
        self.inner.copy(from, to, args, opts).await
    }

    async fn rename(&self, from: &str, to: &str, args: OpRename) -> Result<opendal::raw::RpRename> {
        self.guard.check_mutation(from)?;
        self.guard.check_mutation(to)?;
        self.inner.rename(from, to, args).await
    }

    async fn presign(&self, path: &str, args: OpPresign) -> Result<opendal::raw::RpPresign> {
        if matches!(
            args.operation(),
            PresignOperation::Write(_) | PresignOperation::Delete(_)
        ) {
            self.guard.check_mutation(path)?;
        } else {
            self.guard.check_read(path)?;
        }
        self.inner.presign(path, args).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        BackendConfig, BackendDefinition, MountDefinition, MountedObjectStore, VfsManifest,
    };

    fn mounted(read_only: bool) -> (tempfile::TempDir, Operator) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("probe.txt"), b"probe").unwrap();
        let manifest = VfsManifest {
            backend: vec![BackendDefinition {
                id: "data".into(),
                config: BackendConfig::local(dir.path().to_string_lossy().to_string()),
            }],
            mount: vec![MountDefinition {
                domain: None,
                path: "/data".into(),
                backend: "data".into(),
                source: "/".into(),
                read_only,
            }],
        };
        let mounts = Arc::new(MountedObjectStore::from_manifest(&manifest).unwrap());
        let storage = crate::OpendalFileStorage::with_mounts(dir.path(), mounts);
        let operator = storage.resolve("/data/probe.txt");
        (dir, operator)
    }

    #[tokio::test]
    async fn read_only_mount_reads_but_refuses_every_mutation_through_raw_operator() {
        let (_dir, operator) = mounted(true);
        assert_eq!(operator.read("probe.txt").await.unwrap().to_vec(), b"probe");
        assert_eq!(
            operator.stat("probe.txt").await.unwrap().mode(),
            opendal::EntryMode::FILE
        );
        assert!(operator.write("new.txt", b"x".as_slice()).await.is_err());
        assert!(operator.delete("probe.txt").await.is_err());
        assert!(operator.create_dir("sub").await.is_err());
        assert!(operator.rename("probe.txt", "moved.txt").await.is_err());
        assert!(operator.deleter().await.is_err());
    }

    #[tokio::test]
    async fn writable_mount_returns_an_unrestricted_operator() {
        let (dir, operator) = mounted(false);
        operator.write("new.txt", b"x".as_slice()).await.unwrap();
        assert_eq!(
            std::fs::read(dir.path().join("new.txt")).unwrap(),
            b"x".as_slice()
        );
    }

    #[tokio::test]
    async fn unresolved_address_refuses_reads_writes_and_listings() {
        let (_dir, operator) = mounted(false);
        let denied = guard_operator(operator, Guard::Unreachable);
        assert!(denied.read("probe.txt").await.is_err());
        assert!(denied.stat("probe.txt").await.is_err());
        assert!(denied.write("new.txt", b"x".as_slice()).await.is_err());
        assert!(denied.lister("/").await.is_err());
    }
}
