use super::*;

fn store_with_files() -> LocalStore {
    let store = LocalStore::new_temp();
    store.ensure_root().unwrap();
    std::fs::create_dir_all(store.root().join("a/b")).unwrap();
    std::fs::write(store.root().join("a/report.txt"), b"hello").unwrap();
    std::fs::write(
        store.root().join("a/b/data.bin"),
        (0u8..=255).collect::<Vec<u8>>(),
    )
    .unwrap();
    store
}

#[tokio::test]
async fn round_trips_bytes_ranges_and_streams() {
    let store = store_with_files();
    assert_eq!(store.read_bytes("a/report.txt").await.unwrap(), b"hello");
    assert_eq!(store.read_bytes("/a/report.txt").await.unwrap(), b"hello");
    assert_eq!(
        store.read_bytes("./a/../a/report.txt").await.unwrap(),
        b"hello"
    );
    assert_eq!(store.content_length("a/b/data.bin").await.unwrap(), 256);
    assert_eq!(
        store.read_range("a/b/data.bin", 10..20).await.unwrap(),
        &(10u8..20).collect::<Vec<u8>>()[..]
    );
    assert_eq!(
        store.read_range("a/report.txt", 3..99).await.unwrap(),
        &b"lo"[..]
    );
    assert!(
        store
            .read_range("a/report.txt", 99..100)
            .await
            .unwrap()
            .is_empty()
    );

    use futures::StreamExt;
    let (len, mut stream) = store.read_full_stream("a/b/data.bin").await.unwrap();
    assert_eq!(len, 256);
    let mut collected = Vec::new();
    while let Some(chunk) = stream.next().await {
        collected.extend_from_slice(&chunk.unwrap());
    }
    assert_eq!(collected, (0u8..=255).collect::<Vec<u8>>());
    let mut ranged = store.read_stream("a/b/data.bin", 250..1000).await.unwrap();
    let mut tail = Vec::new();
    while let Some(chunk) = ranged.next().await {
        tail.extend_from_slice(&chunk.unwrap());
    }
    assert_eq!(tail, (250u8..=255).collect::<Vec<u8>>());
    assert_eq!(
        store.read_text_bounded("a/report.txt", 3).await.unwrap(),
        "hel"
    );
}

#[tokio::test]
async fn missing_files_and_directories_report_distinct_errors() {
    let store = store_with_files();
    assert!(matches!(
        store.read_bytes("a/absent.txt").await.unwrap_err(),
        LocalFsError::NotFound(_)
    ));
    assert!(matches!(
        store.content_length("a/absent").await.unwrap_err(),
        LocalFsError::NotFound(_)
    ));
    assert!(matches!(
        store.content_length("a/b").await.unwrap_err(),
        LocalFsError::IsDirectory(_)
    ));
    assert!(store.stat("a/b").await.unwrap().is_dir);
    assert_eq!(store.stat("a/report.txt").await.unwrap().len, 5);
}

#[tokio::test]
async fn atomic_writes_replace_and_if_absent_never_overwrites() {
    let store = LocalStore::new_temp();
    store
        .write_bytes("x/y/file.txt", b"first".to_vec())
        .await
        .unwrap();
    assert_eq!(store.read_bytes("x/y/file.txt").await.unwrap(), b"first");
    store
        .write_bytes("x/y/file.txt", b"second!".to_vec())
        .await
        .unwrap();
    assert_eq!(store.read_bytes("x/y/file.txt").await.unwrap(), b"second!");
    assert!(matches!(
        store
            .write_bytes_if_absent("x/y/file.txt", b"other".to_vec())
            .await
            .unwrap_err(),
        LocalFsError::AlreadyExists(_)
    ));
    assert_eq!(store.read_bytes("x/y/file.txt").await.unwrap(), b"second!");
    store
        .write_bytes_if_absent("x/y/new.txt", b"fresh".to_vec())
        .await
        .unwrap();
    assert_eq!(store.read_bytes("x/y/new.txt").await.unwrap(), b"fresh");
    // No staging file is left behind.
    let names: Vec<_> = store
        .list_dir("x/y", false)
        .await
        .unwrap()
        .into_iter()
        .map(|entry| entry.path)
        .collect();
    assert_eq!(names, vec!["x/y/file.txt", "x/y/new.txt"]);
}

#[tokio::test]
async fn compare_exchange_matches_observed_bytes() {
    let store = LocalStore::new_temp();
    store.write_bytes("m.json", b"v1".to_vec()).await.unwrap();
    assert!(
        !store
            .compare_exchange_bytes("m.json", Some(b"stale"), b"v2".to_vec())
            .await
            .unwrap()
    );
    assert!(
        store
            .compare_exchange_bytes("m.json", Some(b"v1"), b"v2".to_vec())
            .await
            .unwrap()
    );
    assert_eq!(store.read_bytes("m.json").await.unwrap(), b"v2");
    assert!(
        store
            .compare_exchange_bytes("fresh.json", None, b"new".to_vec())
            .await
            .unwrap()
    );
    assert!(
        !store
            .compare_exchange_bytes("fresh.json", None, b"other".to_vec())
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn streaming_writer_commits_or_aborts_atomically() {
    let store = LocalStore::new_temp();
    let mut writer = store.atomic_writer("dl/big.bin").await.unwrap();
    writer.write(vec![1u8; 1000]).await.unwrap();
    writer.write(Bytes::from_static(&[2, 2, 2])).await.unwrap();
    assert_eq!(writer.bytes_written(), 1003);
    assert!(!store.root().join("dl/big.bin").exists());
    assert_eq!(writer.commit().await.unwrap(), 1003);
    assert_eq!(store.content_length("dl/big.bin").await.unwrap(), 1003);

    let mut writer = store.atomic_writer("dl/aborted.bin").await.unwrap();
    writer.write(vec![9u8; 10]).await.unwrap();
    writer.abort().await.unwrap();
    assert_eq!(
        store.list_dir("dl", false).await.unwrap().len(),
        1,
        "the staged file is removed on abort"
    );
}

#[tokio::test]
async fn delete_rename_and_directories() {
    let store = store_with_files();
    store.delete("a/absent.txt").await.unwrap();
    store.delete("a/b").await.unwrap();
    assert!(!store.root().join("a/b").exists());
    store.create_dir("a/c").unwrap();
    store.rename("a/report.txt", "a/c/moved.txt").unwrap();
    assert_eq!(store.read_bytes("a/c/moved.txt").await.unwrap(), b"hello");
    assert!(store.read_bytes("a/report.txt").await.is_err());
    let paths: Vec<_> = store
        .list_dir("a", true)
        .await
        .unwrap()
        .into_iter()
        .map(|entry| entry.path)
        .collect();
    assert_eq!(paths, vec!["a/c", "a/c/moved.txt"]);
    assert_eq!(
        store
            .list_dir("a/c/moved.txt", false)
            .await
            .unwrap_err()
            .to_string(),
        "not a directory: a/c/moved.txt"
    );
}

#[test]
fn paths_cannot_escape_the_root() {
    let store = LocalStore::new_temp();
    store.ensure_root().unwrap();
    for path in ["..", "../sibling", "a/../../b", "/..", "a/b/../../../.."] {
        assert!(
            matches!(store.local_path(path), Err(LocalFsError::InvalidPath(_, _))),
            "{path}"
        );
    }
    assert!(matches!(
        store.local_path(""),
        Err(LocalFsError::InvalidPath(_, _))
    ));
    assert!(matches!(
        store.local_path("a\0b"),
        Err(LocalFsError::InvalidPath(_, _))
    ));
}

#[cfg(unix)]
#[test]
fn symlinks_leaving_the_root_are_refused_but_internal_ones_work() {
    use std::os::unix::fs::symlink;
    let store = LocalStore::new_temp();
    store.ensure_root().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret.txt"), b"secret").unwrap();
    symlink(outside.path(), store.root().join("escape")).unwrap();
    symlink(store.root().join("inside"), store.root().join("alias")).unwrap();
    std::fs::create_dir(store.root().join("inside")).unwrap();
    std::fs::write(store.root().join("inside/file.txt"), b"ok").unwrap();

    assert!(matches!(
        store.local_path("escape/secret.txt"),
        Err(LocalFsError::InvalidPath(
            _,
            "resolves outside the store root through a symlink"
        ))
    ));
    assert!(matches!(
        store.local_path("escape/new/child"),
        Err(LocalFsError::InvalidPath(_, _))
    ));
    assert!(store.local_path("alias/file.txt").is_ok());
    assert!(store.local_path("not-yet/created/file.txt").is_ok());
}

#[cfg(unix)]
#[tokio::test]
async fn the_root_itself_may_be_a_symlink() {
    use std::os::unix::fs::symlink;
    let real = tempfile::tempdir().unwrap();
    let link = tempfile::tempdir().unwrap();
    symlink(real.path(), link.path().join("root")).unwrap();
    let store = LocalStore::new(link.path().join("root"));
    std::fs::write(real.path().join("file.txt"), b"via link").unwrap();
    assert_eq!(store.read_bytes("file.txt").await.unwrap(), b"via link");
}

#[tokio::test]
async fn a_finished_read_stream_no_longer_blocks_writers() {
    use std::time::Duration;

    use futures::StreamExt;

    let store = store_with_files();
    let (_, mut stream) = store.read_full_stream("a/report.txt").await.unwrap();
    while stream.next().await.is_some() {}
    // `stream` is still alive here and must not hold the file's read lock:
    // HTTP handlers keep a finished response body around while they clean up.
    tokio::time::timeout(Duration::from_secs(5), store.delete("a/report.txt"))
        .await
        .expect("a writer was blocked by a finished stream")
        .unwrap();
    assert!(store.read_bytes("a/report.txt").await.is_err());
}

#[tokio::test]
async fn a_live_read_stream_does_block_replacement_until_dropped() {
    use std::time::Duration;

    let store = store_with_files();
    let (len, stream) = store.read_full_stream("a/report.txt").await.unwrap();
    assert_eq!(len, 5);
    // The stream has not been polled, so it still owns the read lock: a
    // concurrent replacement waits rather than swapping the file mid-read.
    assert!(
        tokio::time::timeout(
            Duration::from_millis(200),
            store.write_bytes("a/report.txt", b"swap!".to_vec())
        )
        .await
        .is_err()
    );
    drop(stream);
    tokio::time::timeout(
        Duration::from_secs(5),
        store.write_bytes("a/report.txt", b"swap!".to_vec()),
    )
    .await
    .expect("writer stayed blocked after the stream was dropped")
    .unwrap();
    assert_eq!(store.read_bytes("a/report.txt").await.unwrap(), b"swap!");
}
