//! The lock on files of a model of names: each name is a memfd of this
//! process, and each open of a name opens its memfd anew
//! (`/proc/self/fd/<n>`), a new open file description of the same file, so
//! the locks and their conflicts are the kernel's and no file system holds
//! anything.

use super::*;
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    os::fd::{AsRawFd as _, OwnedFd},
};

/// The model's names lie in no directory: nothing moves them.
const MOVED: Moved = Moved::Fixed;

/// The names a lock may ask for.
fn path(name: &str) -> PathBuf {
    PathBuf::from(format!("/model/{name}"))
}

/// Which opens of a name remove it, after they opened its file: the name
/// lost between a start's open and its grant.
#[derive(Clone, Copy)]
enum Removes {
    None,
    /// The open counted from 1.
    Open(usize),
    Every,
}

/// A model of names: the memfd each name names, and the count of opens.
struct Model {
    names: RefCell<BTreeMap<PathBuf, OwnedFd>>,
    opens: Cell<usize>,
    removes: Removes,
}

impl Model {
    fn new() -> Self {
        Self::removing(Removes::None)
    }

    fn removing(removes: Removes) -> Self {
        Self {
            names: RefCell::new(BTreeMap::new()),
            opens: Cell::new(0),
            removes,
        }
    }

    /// `path` names a new file.
    fn replace(&self, path: &Path) {
        let file = rustix::fs::memfd_create("lock", rustix::fs::MemfdFlags::CLOEXEC).unwrap();
        self.names.borrow_mut().insert(path.to_owned(), file);
    }

    /// `path` names nothing.
    fn remove(&self, path: &Path) {
        self.names.borrow_mut().remove(path);
    }

    /// A new open file description of `file`.
    fn reopen(file: &OwnedFd) -> File {
        OpenOptions::new()
            .read(true)
            .write(true)
            .open(format!("/proc/self/fd/{}", file.as_raw_fd()))
            .unwrap()
    }

    /// The device and inode of `file`.
    fn identity(file: impl rustix::fd::AsFd) -> (u64, u64) {
        let stat = rustix::fs::fstat(file).unwrap();
        (stat.st_dev, stat.st_ino)
    }
}

impl Names for Model {
    fn open(&self, path: &Path) -> Result<File, LockError> {
        if !self.names.borrow().contains_key(path) {
            self.replace(path);
        }
        let file = Self::reopen(&self.names.borrow()[path]);
        let opens = self.opens.get() + 1;
        self.opens.set(opens);
        match self.removes {
            Removes::Open(open) if open == opens => self.remove(path),
            Removes::Every => self.remove(path),
            Removes::None | Removes::Open(_) => {}
        }
        Ok(file)
    }

    fn name(&self, file: &File, path: &Path) -> Result<Name, LockError> {
        Ok(match self.names.borrow().get(path) {
            Some(named) if Self::identity(named) == Self::identity(file) => Name::Held,
            Some(_) | None => Name::Lost,
        })
    }
}

fn try_acquire(names: &Model, path: &Path, mode: Mode) -> Option<FileLock> {
    FileLock::by_path(names, path, mode, MOVED).unwrap()
}

fn acquire(names: &Model, path: &Path, mode: Mode) -> FileLock {
    FileLock::by_path(names, path, mode, MOVED).unwrap()
}

fn free_for_exclusive(names: &Model, path: &Path) -> bool {
    try_acquire(names, path, Mode::Exclusive).is_some()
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
fn a_file_without_a_link_lost_its_name_whatever_its_path_names() {
    let held = Identity::of(7_u64, 42_u64);
    for named in [
        Ok(held),
        Err(rustix::io::Errno::NOENT),
        Err(rustix::io::Errno::ACCESS),
    ] {
        assert_eq!(name_of(0, held, named), Ok(Name::Lost), "{named:?}");
    }
}

#[test]
fn a_linked_file_holds_its_name_only_where_its_path_names_it() {
    let held = Identity::of(7_u64, 42_u64);
    assert_eq!(name_of(1, held, Ok(held)), Ok(Name::Held));
    assert_eq!(name_of(2, held, Ok(held)), Ok(Name::Held));
    // Another inode on the same device, the same inode on another device.
    for other in [Identity::of(7_u64, 43_u64), Identity::of(8_u64, 42_u64)] {
        assert_eq!(name_of(1, held, Ok(other)), Ok(Name::Lost), "{other:?}");
    }
    // The path names nothing.
    assert_eq!(
        name_of(1, held, Err(rustix::io::Errno::NOENT)),
        Ok(Name::Lost)
    );
}

#[test]
fn a_look_at_the_path_that_fails_otherwise_is_that_failure() {
    let held = Identity::of(7_u64, 42_u64);
    for error in [
        rustix::io::Errno::ACCESS,
        rustix::io::Errno::LOOP,
        rustix::io::Errno::IO,
    ] {
        assert_eq!(name_of(1, held, Err(error)), Err(error));
    }
}

#[test]
fn shared_locks_coexist_and_exclude_an_exclusive_one() {
    let names = Model::new();
    let path = path("nested/file.lock");
    let first = try_acquire(&names, &path, Mode::Shared).unwrap();
    let second = try_acquire(&names, &path, Mode::Shared).unwrap();
    assert_eq!(first.mode(), Mode::Shared);
    assert!(!free_for_exclusive(&names, &path));
    drop(first);
    assert!(!free_for_exclusive(&names, &path));
    drop(second);
    let exclusive = try_acquire(&names, &path, Mode::Exclusive).unwrap();
    assert!(try_acquire(&names, &path, Mode::Shared).is_none());
    assert!(!free_for_exclusive(&names, &path));
    drop(exclusive);
    assert!(try_acquire(&names, &path, Mode::Shared).is_some());
}

#[test]
fn a_downgrade_admits_shared_holders_and_excludes_an_exclusive_one() {
    let names = Model::new();
    let path = path("file.lock");
    let mut lock = acquire(&names, &path, Mode::Exclusive);
    assert!(try_acquire(&names, &path, Mode::Shared).is_none());
    lock.downgrade().unwrap();
    assert_eq!(lock.mode(), Mode::Shared);
    let shared = try_acquire(&names, &path, Mode::Shared);
    assert!(shared.is_some());
    assert!(!free_for_exclusive(&names, &path));
}

#[test]
fn a_wait_takes_the_first_free_lock_without_announcing() {
    let names = Model::new();
    let paths = [0, 1].map(|slot| path(&format!("{slot}.lock")));
    let _held = try_acquire(&names, &paths[0], Mode::Exclusive).unwrap();
    let announced = Cell::new(false);
    let lock = FileLock::wait_any_in(&names, &paths, Mode::Exclusive, MOVED, || {
        announced.set(true)
    })
    .unwrap();
    assert_eq!(lock.path(), paths[1]);
    assert!(!announced.get());
}

#[test]
fn a_released_lock_and_a_dropped_one_leave_the_file_free() {
    let names = Model::new();
    let path = path("file.lock");
    let lock = acquire(&names, &path, Mode::Exclusive);
    assert!(!free_for_exclusive(&names, &path));
    lock.release().unwrap();
    let lock = try_acquire(&names, &path, Mode::Exclusive).unwrap();
    drop(lock);
    assert!(free_for_exclusive(&names, &path));
}

#[test]
fn a_caller_opened_file_whose_path_was_removed_is_refused_with_its_path() {
    let names = Model::new();
    let path = path("file.lock");
    let file = names.open(&path).unwrap();
    names.remove(&path);
    match FileLock::caller_opened::<Option<FileLock>>(&names, file, &path, Mode::Exclusive, MOVED) {
        Err(LockError::LostName { path: refused }) => assert_eq!(refused, path),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_caller_opened_file_whose_path_names_another_file_is_refused_and_unlocked() {
    let names = Model::new();
    let path = path("file.lock");
    let file = names.open(&path).unwrap();
    let kept = file.try_clone().unwrap();
    names.replace(&path);
    match FileLock::caller_opened::<FileLock>(&names, file, &path, Mode::Exclusive, MOVED) {
        Err(LockError::LostName { path: refused }) => assert_eq!(refused, path),
        other => panic!("{other:?}"),
    }
    // The refused lock was given back: the file it locked is free.
    assert!(rustix::fs::flock(&kept, FlockOperation::NonBlockingLockExclusive).is_ok());
}

#[test]
fn a_file_that_loses_its_name_before_the_grant_is_replaced_by_the_path_s_file() {
    let names = Model::removing(Removes::Open(1));
    let path = path("file.lock");
    let lock = acquire(&names, &path, Mode::Exclusive);
    assert_eq!(names.opens.get(), 2);
    assert_eq!(names.name(lock.file(), &path).unwrap(), Name::Held);
    assert!(!free_for_exclusive(&names, &path));
}

#[test]
fn a_file_that_loses_its_name_at_every_start_is_refused_after_the_last() {
    let names = Model::removing(Removes::Every);
    let path = path("file.lock");
    match FileLock::by_path::<Option<FileLock>>(&names, &path, Mode::Exclusive, MOVED) {
        Err(LockError::LostName { path: refused }) => assert_eq!(refused, path),
        other => panic!("{other:?}"),
    }
    assert_eq!(names.opens.get(), STARTS);
}

/// The environment variable that names the role this binary plays: the
/// child's own, set where it is spawned.
const ROLE: &str = "OER_TOOLS_OS_PROCESS_TEST_ROLE";

/// The handed-over descriptor's check, run by
/// [`a_handed_over_descriptor_keeps_its_lock`] alone in a fresh process of
/// this binary: no fork of another test holds a copy of its descriptors, so
/// the lock ends when this process closes its last one.
#[test]
fn handed_over_role() {
    if std::env::var_os(ROLE).is_none() {
        return;
    }
    let names = Model::new();
    let path = path("file.lock");
    let file = names.open(&path).unwrap();
    let lock =
        FileLock::caller_opened::<Option<FileLock>>(&names, file, &path, Mode::Shared, MOVED)
            .unwrap()
            .unwrap();
    let file = lock.into_file();
    let retained = file.try_clone().unwrap();
    assert!(!free_for_exclusive(&names, &path));
    drop(file);
    assert!(!free_for_exclusive(&names, &path));
    drop(retained);
    assert!(free_for_exclusive(&names, &path));
}

#[test]
fn a_handed_over_descriptor_keeps_its_lock() {
    let checked = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "lock::tests::handed_over_role",
            "--test-threads=1",
        ])
        .env(ROLE, "handed-over")
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let report = String::from_utf8_lossy(&checked.stdout);
    assert!(checked.status.success(), "{report}");
    assert!(report.contains("1 passed"), "{report}");
}
