use super::*;

fn files() -> (tempfile::TempDir, WorkspaceFiles) {
    let dir = tempfile::tempdir().unwrap();
    let dir_path = dir.path();
    let files = WorkspaceFiles::new(
        dir_path,
        [
            "inputs".to_owned(),
            "AUTONOMICS_MANIFEST.json".to_owned(),
            ".git".to_owned(),
        ],
    )
    .unwrap()
    .with_max_upload_bytes(16);
    // The protected directories are laid down by the workspace owner, not
    // through the file operations they guard.
    for dir in ["outputs", "work", "inputs", ".git"] {
        std::fs::create_dir_all(dir_path.join(dir)).unwrap();
    }
    std::fs::write(dir.path().join("AUTONOMICS_MANIFEST.json"), "{}").unwrap();
    (dir, files)
}

fn body(
    bytes: &'static [u8],
) -> futures::stream::Iter<std::vec::IntoIter<std::result::Result<Bytes, std::io::Error>>> {
    let chunks: Vec<_> = bytes.chunks(3).map(|c| Ok(Bytes::from_static(c))).collect();
    futures::stream::iter(chunks)
}

#[test]
fn root_cannot_be_a_protected_entry() {
    let err = WorkspaceFiles::new("/tmp/x", ["/".to_owned()])
        .err()
        .unwrap();
    assert!(matches!(err, LocalFsError::InvalidPath(_, _)));
    let err = WorkspaceFiles::new("/tmp/x", ["../x".to_owned()])
        .err()
        .unwrap();
    assert!(matches!(err, LocalFsError::InvalidPath(_, _)));
}

#[test]
fn protected_paths_refuse_every_write() {
    let (_dir, files) = files();
    for path in [
        "inputs",
        "inputs/raw.tsv",
        ".git/config",
        ".git",
        "AUTONOMICS_MANIFEST.json",
        "outputs/../inputs/x",
        "./.git/hooks",
    ] {
        assert!(
            files.check_writable(path).unwrap_err().is_protected(),
            "{path}"
        );
    }
    assert!(files.check_writable("/").is_err());
    assert!(files.check_writable("/outputs/a.txt").is_err());
    assert!(files.check_writable("outputs").is_ok());
    assert!(files.check_writable("work/../outputs/a.txt").is_ok());
    assert!(files.create_dir("inputs/sub").unwrap_err().is_protected());
    assert!(
        files
            .rename("AUTONOMICS_MANIFEST.json", "x", true)
            .unwrap_err()
            .is_protected()
    );
    assert!(
        files
            .rename("outputs", "inputs", true)
            .unwrap_err()
            .is_protected()
    );
}

#[tokio::test]
async fn upload_is_atomic_bounded_and_opt_in_overwrite() {
    let (_dir, files) = files();
    let entry = files
        .upload("outputs/a.txt", body(b"hello"), false)
        .await
        .unwrap();
    assert_eq!((entry.path.as_str(), entry.len), ("outputs/a.txt", 5));
    assert!(matches!(
        files
            .upload("outputs/a.txt", body(b"no"), false)
            .await
            .unwrap_err(),
        LocalFsError::AlreadyExists(_)
    ));
    files
        .upload("outputs/a.txt", body(b"replaced"), true)
        .await
        .unwrap();
    assert_eq!(
        files.store().read_bytes("outputs/a.txt").await.unwrap(),
        b"replaced"
    );

    assert!(matches!(
        files
            .upload("outputs/big.bin", body(&[0u8; 17]), false)
            .await
            .unwrap_err(),
        LocalFsError::TooLarge { .. }
    ));
    assert!(files.store().stat("outputs/big.bin").await.is_err());
    // Nothing staged is left behind.
    let names: Vec<_> = files
        .list("outputs")
        .await
        .unwrap()
        .into_iter()
        .map(|e| e.path)
        .collect();
    assert_eq!(names, ["outputs/a.txt"]);

    assert!(
        files
            .upload("inputs/x", body(b"x"), true)
            .await
            .unwrap_err()
            .is_protected()
    );
    assert!(matches!(
        files.upload("outputs", body(b"x"), true).await.unwrap_err(),
        LocalFsError::IsDirectory(_)
    ));
}

#[tokio::test]
async fn rename_delete_and_mkdir_follow_the_rules() {
    let (dir, files) = files();
    files.create_dir("work/nested").unwrap();
    files
        .upload("work/nested/a.txt", body(b"a"), false)
        .await
        .unwrap();
    assert!(matches!(
        files.create_dir("work/nested/a.txt").unwrap_err(),
        LocalFsError::AlreadyExists(_)
    ));

    files
        .rename("work/nested/a.txt", "work/b.txt", false)
        .unwrap();
    assert!(files.store().stat("work/b.txt").await.unwrap().len == 1);
    files
        .upload("work/c.txt", body(b"cc"), false)
        .await
        .unwrap();
    assert!(matches!(
        files.rename("work/b.txt", "work/c.txt", false).unwrap_err(),
        LocalFsError::AlreadyExists(_)
    ));
    files.rename("work/b.txt", "work/c.txt", true).unwrap();
    assert_eq!(files.store().read_bytes("work/c.txt").await.unwrap(), b"a");

    files.rename("work/nested", "outputs/moved", false).unwrap();
    assert!(files.check_writable("outputs").is_ok());
    files.create_dir("outputs/moved2").unwrap();
    files
        .rename("outputs/moved", "outputs/moved2", true)
        .unwrap();
    assert!(dir.path().join("outputs/moved2").is_dir());

    // A directory cannot move into itself, and a non-empty one needs `recursive`.
    assert!(
        files
            .rename("outputs", "outputs/moved2/outputs", true)
            .is_err()
    );
    assert!(matches!(
        files.delete("outputs", false).await.unwrap_err(),
        LocalFsError::NotEmpty(_)
    ));
    assert!(files.delete("outputs", true).await.unwrap());
    assert!(!files.delete("outputs", true).await.unwrap());
    assert!(
        files
            .delete("inputs", true)
            .await
            .unwrap_err()
            .is_protected()
    );
}

#[cfg(unix)]
#[test]
fn links_into_protected_areas_are_refused() {
    let (dir, files) = files();
    let root = dir.path();
    std::os::unix::fs::symlink(root.join(".git"), root.join("work/gitlink")).unwrap();
    std::os::unix::fs::symlink("../.git/config", root.join("work/cfglink")).unwrap();
    std::fs::create_dir(root.join("work/dirlink_target")).unwrap();
    std::os::unix::fs::symlink("dirlink_target", root.join("work/dirlink")).unwrap();

    assert!(
        files
            .check_writable("work/gitlink/config")
            .unwrap_err()
            .is_protected()
    );
    assert!(
        files
            .check_writable("work/cfglink")
            .unwrap_err()
            .is_protected()
    );
    assert!(
        files
            .create_dir("work/gitlink/refs")
            .unwrap_err()
            .is_protected()
    );
    // The link itself is part of the protected area: it cannot be moved away.
    assert!(
        files
            .rename("work/cfglink", "work/cfglink2", false)
            .unwrap_err()
            .is_protected()
    );
    assert!(files.check_writable("work/dirlink/x.txt").is_ok());
    files.create_dir("work/dirlink/x").unwrap();
    assert!(root.join("work/dirlink_target/x").is_dir());

    // A link out of the workspace stays unreachable for writes.
    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), root.join("work/escape")).unwrap();
    assert!(files.check_writable("work/escape/new.txt").is_err());
    assert!(!outside.path().join("new.txt").exists());
}
