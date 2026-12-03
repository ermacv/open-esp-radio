use super::*;
use std::{cell::Cell, os::unix::fs::MetadataExt as _};

/// A test's lock directory: `tempfile` places it by `TMPDIR`.
const MOVED: Moved = Moved::Variables(&["TMPDIR"]);

fn free_for_exclusive(path: &Path) -> bool {
    FileLock::try_acquire(path, Mode::Exclusive, MOVED)
        .unwrap()
        .is_some()
}

fn open(path: &Path) -> File {
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
        .unwrap()
}

#[test]
fn nfs_and_smb_are_network_file_systems_and_local_ones_are_not() {
    for (magic, name) in [
        (0x6969, "NFS"),
        (0x517b, "SMB"),
        (0xff53_4d42, "CIFS"),
        (0xfe53_4d42, "SMB2"),
    ] {
        assert_eq!(network_file_system(magic), Some(name), "{magic:#x}");
    }
    // ext4, tmpfs, btrfs, xfs, overlayfs, and no type at all.
    for magic in [
        0xef53,
        0x0102_1994,
        0x9123_683e,
        0x5846_5342,
        0x794c_7630,
        0,
    ] {
        assert_eq!(network_file_system(magic), None, "{magic:#x}");
    }
}

#[test]
fn a_refusal_names_the_directory_the_file_system_and_what_moves_it() {
    let refusal = LockError::NetworkFileSystem {
        directory: PathBuf::from("/home/u/.cache/open-esp-radio/build/tokens"),
        file_system: "NFS",
        moved: Moved::Variables(&["OER_BUILD_ROOT", "XDG_CACHE_HOME", "HOME"]),
    }
    .to_string();
    assert!(refusal.contains("/home/u/.cache/open-esp-radio/build/tokens"));
    assert!(refusal.contains("NFS"));
    assert!(refusal.contains("OER_BUILD_ROOT, XDG_CACHE_HOME, HOME"));
    let fixed = LockError::NetworkFileSystem {
        directory: PathBuf::from("/run/open-radio-net"),
        file_system: "SMB2",
        moved: Moved::Fixed,
    }
    .to_string();
    assert!(fixed.contains("the directory itself must be local"));
}

#[test]
fn shared_locks_coexist_and_exclude_an_exclusive_one() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("nested/file.lock");
    let first = FileLock::try_acquire(&path, Mode::Shared, MOVED)
        .unwrap()
        .unwrap();
    let second = FileLock::try_acquire(&path, Mode::Shared, MOVED)
        .unwrap()
        .unwrap();
    assert_eq!(first.mode(), Mode::Shared);
    assert!(!free_for_exclusive(&path));
    drop(first);
    assert!(!free_for_exclusive(&path));
    drop(second);
    let exclusive = FileLock::try_acquire(&path, Mode::Exclusive, MOVED)
        .unwrap()
        .unwrap();
    assert!(
        FileLock::try_acquire(&path, Mode::Shared, MOVED)
            .unwrap()
            .is_none()
    );
    assert!(!free_for_exclusive(&path));
    drop(exclusive);
    assert!(
        FileLock::try_acquire(&path, Mode::Shared, MOVED)
            .unwrap()
            .is_some()
    );
}

#[test]
fn a_downgrade_admits_shared_holders_and_excludes_an_exclusive_one() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("file.lock");
    let mut lock = FileLock::acquire(&path, Mode::Exclusive, MOVED).unwrap();
    assert!(
        FileLock::try_acquire(&path, Mode::Shared, MOVED)
            .unwrap()
            .is_none()
    );
    lock.downgrade().unwrap();
    assert_eq!(lock.mode(), Mode::Shared);
    let shared = FileLock::try_acquire(&path, Mode::Shared, MOVED).unwrap();
    assert!(shared.is_some());
    assert!(!free_for_exclusive(&path));
}

#[test]
fn a_wait_takes_the_first_free_lock_without_announcing() {
    let directory = tempfile::tempdir().unwrap();
    let paths = [0, 1].map(|slot| directory.path().join(format!("{slot}.lock")));
    let _held = FileLock::try_acquire(&paths[0], Mode::Exclusive, MOVED)
        .unwrap()
        .unwrap();
    let announced = Cell::new(false);
    let lock = FileLock::wait_any(&paths, Mode::Exclusive, MOVED, || announced.set(true)).unwrap();
    assert_eq!(lock.path(), paths[1]);
    assert!(!announced.get());
}

#[test]
fn a_released_lock_and_a_dropped_one_leave_the_file_free() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("file.lock");
    let lock = FileLock::acquire(&path, Mode::Exclusive, MOVED).unwrap();
    assert!(!free_for_exclusive(&path));
    lock.release().unwrap();
    let lock = FileLock::try_acquire(&path, Mode::Exclusive, MOVED)
        .unwrap()
        .unwrap();
    drop(lock);
    assert!(free_for_exclusive(&path));
}

#[test]
fn a_caller_opened_file_whose_path_was_removed_is_refused_with_its_path() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("file.lock");
    let file = open(&path);
    fs::remove_file(&path).unwrap();
    match FileLock::try_lock(file, &path, Mode::Exclusive, MOVED) {
        Err(LockError::LostName { path: refused }) => assert_eq!(refused, path),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_caller_opened_file_whose_path_names_another_file_is_refused_and_unlocked() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("file.lock");
    let file = open(&path);
    let kept = file.try_clone().unwrap();
    let other = directory.path().join("other");
    fs::write(&other, b"").unwrap();
    fs::rename(&other, &path).unwrap();
    match FileLock::lock(file, &path, Mode::Exclusive, MOVED) {
        Err(LockError::LostName { path: refused }) => assert_eq!(refused, path),
        other => panic!("{other:?}"),
    }
    // The refused lock was given back: the file it locked is free.
    assert!(rustix::fs::flock(&kept, FlockOperation::NonBlockingLockExclusive).is_ok());
}

#[test]
fn a_file_that_loses_its_name_before_the_grant_is_replaced_by_the_path_s_file() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("file.lock");
    let starts = Cell::new(0_usize);
    let lock: FileLock = FileLock::by_path(&path, Mode::Exclusive, MOVED, |path| {
        starts.set(starts.get() + 1);
        if starts.get() == 1 {
            fs::remove_file(path).unwrap();
        }
    })
    .unwrap();
    assert_eq!(starts.get(), 2);
    let named = fs::metadata(&path).unwrap();
    let held = lock.file().metadata().unwrap();
    assert_eq!((held.dev(), held.ino()), (named.dev(), named.ino()));
    assert!(!free_for_exclusive(&path));
}

#[test]
fn a_file_that_loses_its_name_at_every_start_is_refused_after_the_last() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("file.lock");
    let starts = Cell::new(0_usize);
    let refused = FileLock::by_path::<Option<FileLock>>(&path, Mode::Exclusive, MOVED, |path| {
        starts.set(starts.get() + 1);
        fs::remove_file(path).unwrap();
    });
    match refused {
        Err(LockError::LostName { path: refused }) => assert_eq!(refused, path),
        other => panic!("{other:?}"),
    }
    assert_eq!(starts.get(), STARTS);
}
