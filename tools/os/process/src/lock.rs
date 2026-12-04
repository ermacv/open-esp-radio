//! Advisory file locks: the one lock primitive of every repository tool.
//!
//! A [`FileLock`] is the kernel's `flock` on one file, shared or exclusive,
//! released when its owner exits, however it exits, so a crashed owner never
//! leaves a stale lock. Shared locks of one file coexist; an exclusive lock
//! excludes every other lock of it. A held exclusive lock becomes shared in
//! place ([`FileLock::downgrade`]); no lock becomes exclusive in place.
//!
//! The lock refuses what it cannot hold:
//!
//! - a lock file on a network file system, where `flock` is another
//!   mechanism ([`LockError::NetworkFileSystem`]): the file system is asked
//!   before the first request, and the refusal names what moves the
//!   directory ([`Moved`], which every acquisition states);
//! - a lock file that lost its name while it was taken
//!   ([`LockError::LostName`]): after the grant the open file must still be
//!   the one the path names, else a second comer would lock a new file of
//!   the same name.
//!
//! A lock ends by [`FileLock::release`], which answers the unlock's failure.
//! Closing one descriptor does not release `flock` while a forked child
//! still holds the open file description until its exec, so a lock dropped
//! unreleased is unlocked by its destructor, the last resort, which prints
//! nothing.

use std::{
    fs::{self, File, OpenOptions},
    os::fd::OwnedFd,
    path::{Path, PathBuf},
    time::Duration,
};

use rustix::fs::FlockOperation;

/// How a lock shares its file.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    /// Any number of shared holders, no exclusive one.
    Shared,
    /// One holder and nobody else.
    Exclusive,
}

impl Mode {
    fn blocking(self) -> FlockOperation {
        match self {
            Self::Shared => FlockOperation::LockShared,
            Self::Exclusive => FlockOperation::LockExclusive,
        }
    }

    fn nonblocking(self) -> FlockOperation {
        match self {
            Self::Shared => FlockOperation::NonBlockingLockShared,
            Self::Exclusive => FlockOperation::NonBlockingLockExclusive,
        }
    }
}

/// What moves the directory of a lock file: every acquisition states it,
/// taken from where its path is built, so that a refusal can name it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Moved {
    /// The environment variables that place the directory, in the order its
    /// path's builder reads them.
    Variables(&'static [&'static str]),
    /// The checkout's build directory (`target/`): the directory lies where
    /// the checkout lies, and no variable moves it.
    Checkout,
    /// A fixed system path: nothing the user sets moves it, so the
    /// directory itself must be local.
    Fixed,
}

impl std::fmt::Display for Moved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Variables(variables) => write!(
                f,
                "the first of {} that is set places it: set one to a directory on a local \
                 file system",
                variables.join(", ")
            ),
            Self::Checkout => f.write_str(
                "it is in the checkout's target/: keep the checkout on a local file system",
            ),
            Self::Fixed => f.write_str("nothing moves it: the directory itself must be local"),
        }
    }
}

/// A lock this crate refused or could not take or give back.
#[derive(Debug)]
pub enum LockError {
    /// The lock file lies on a file system where `flock` is another
    /// mechanism, which a blocking request can wait on for ever.
    NetworkFileSystem {
        directory: PathBuf,
        file_system: &'static str,
        moved: Moved,
    },
    /// After the grant, the locked file was not the file `path` itself
    /// names: it was removed or replaced while it was taken, or `path` is a
    /// symbolic link.
    LostName { path: PathBuf },
    /// An operating system call on `path` failed.
    Os {
        call: &'static str,
        path: PathBuf,
        error: std::io::Error,
    },
}

impl LockError {
    fn os(call: &'static str, path: &Path, error: impl Into<std::io::Error>) -> Self {
        Self::Os {
            call,
            path: path.to_owned(),
            error: error.into(),
        }
    }
}

impl std::fmt::Display for LockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NetworkFileSystem {
                directory,
                file_system,
                moved,
            } => write!(
                f,
                "the lock directory {} is on {file_system}, where flock(2) is another \
                 mechanism and a lock can wait for ever: {moved}",
                directory.display()
            ),
            Self::LostName { path } => write!(
                f,
                "the lock file {} was removed or replaced while it was taken, or is a \
                 symbolic link",
                path.display()
            ),
            Self::Os { call, path, error } => write!(f, "{call} {}: {error}", path.display()),
        }
    }
}

impl std::error::Error for LockError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Os { error, .. } => Some(error),
            Self::NetworkFileSystem { .. } | Self::LostName { .. } => None,
        }
    }
}

/// The file system whose `statfs` type is `magic`, where it is one on which
/// `flock(2)` (NOTES) is another mechanism: NFS, and SMB in the magic
/// numbers of the kernel's clients. `None` for every other file system.
///
/// SOURCE: statfs(2), its list of `f_type` values: `NFS_SUPER_MAGIC`
/// 0x6969, `SMB_SUPER_MAGIC` 0x517b, `CIFS_MAGIC_NUMBER` 0xff534d42,
/// `SMB2_MAGIC_NUMBER` 0xfe534d42 (`linux/magic.h` names the last two
/// `CIFS_SUPER_MAGIC` and `SMB2_SUPER_MAGIC`).
fn network_file_system(magic: u32) -> Option<&'static str> {
    match magic {
        0x6969 => Some("NFS"),
        0x517b => Some("SMB"),
        0xff53_4d42 => Some("CIFS"),
        0xfe53_4d42 => Some("SMB2"),
        _ => None,
    }
}

/// Refuse `file`, the lock file `path`, on a network file system.
fn local(file: &File, path: &Path, moved: Moved) -> Result<(), LockError> {
    let statfs =
        rustix::fs::fstatfs(file).map_err(|error| LockError::os("fstatfs", path, error))?;
    // The type is a 32-bit magic number in the low bits of `f_type` on
    // every ABI, whose word is signed on some.
    match network_file_system(statfs.f_type as u32) {
        Some(file_system) => Err(LockError::NetworkFileSystem {
            directory: path.parent().unwrap_or(path).to_owned(),
            file_system,
            moved,
        }),
        None => Ok(()),
    }
}

/// Whether the locked `file` is still the file `path` names.
#[derive(Debug, Eq, PartialEq)]
enum Name {
    Held,
    Lost,
}

/// What a lock asks of the names of the file system: the file a path names,
/// and whether a file still holds its path's name. The lock itself (its
/// file system's type, its requests, its unlocks) is the kernel's on the
/// file it is given.
trait Names {
    /// Open, creating it and its directory, the file `path` names.
    fn open(&self, path: &Path) -> Result<File, LockError>;

    /// Whether `file` is still the file `path` names.
    fn name(&self, file: &File, path: &Path) -> Result<Name, LockError>;
}

/// The host's file system: the names every lock of the crate's interface
/// asks.
struct Host;

impl Names for Host {
    fn open(&self, path: &Path) -> Result<File, LockError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|error| LockError::os("create", parent, error))?;
        }
        OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path)
            .map_err(|error| LockError::os("open", path, error))
    }

    /// `file`'s link count, device and inode (`fstat`) and the device and
    /// inode `path` itself names now (`lstat`, which does not follow a
    /// final symbolic link), decided by [`name_of`].
    fn name(&self, file: &File, path: &Path) -> Result<Name, LockError> {
        let held = rustix::fs::fstat(file).map_err(|error| LockError::os("fstat", path, error))?;
        let named = rustix::fs::lstat(path).map(|named| Identity::of(named.st_dev, named.st_ino));
        name_of(
            u128::from(held.st_nlink),
            Identity::of(held.st_dev, held.st_ino),
            named,
        )
        .map_err(|error| LockError::os("lstat", path, error))
    }
}

/// A file as two `stat` answers name it: its device and inode, each as
/// wide as every ABI's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Identity {
    device: u128,
    inode: u128,
}

impl Identity {
    fn of(device: impl Into<u128>, inode: impl Into<u128>) -> Self {
        Self {
            device: device.into(),
            inode: inode.into(),
        }
    }
}

/// Whether the locked file, with `links` links (`fstat`'s `st_nlink`) and
/// the identity `held`, still holds the name its path gives `named`
/// (`lstat`'s answer): a file without a link, or a path that names another
/// file, a link or nothing (`ENOENT`), lost its name; any other failure of
/// the look at the path is that failure.
fn name_of(
    links: u128,
    held: Identity,
    named: Result<Identity, rustix::io::Errno>,
) -> Result<Name, rustix::io::Errno> {
    if links == 0 {
        return Ok(Name::Lost);
    }
    match named {
        Ok(named) if named == held => Ok(Name::Held),
        Ok(_) | Err(rustix::io::Errno::NOENT) => Ok(Name::Lost),
        Err(error) => Err(error),
    }
}

/// Starts of an acquisition by path whose file lost its name each time it
/// was granted, before it refuses: a cache cleaner that removes the file
/// once is outlasted, one that removes it on every start is refused.
const STARTS: usize = 3;

/// A request's answer: the lock, where the request waits for conflicting
/// holders, or `None` beside it, where it does not.
trait Answer: Sized {
    /// Request `file`'s lock in `mode`.
    fn request(file: File, path: &Path, mode: Mode) -> Result<Self, LockError>;

    /// The lock the answer holds.
    fn lock(&self) -> Option<&FileLock>;
}

impl Answer for FileLock {
    fn request(file: File, path: &Path, mode: Mode) -> Result<Self, LockError> {
        let unlock = Unlock::of(&file, path)?;
        rustix::fs::flock(&file, mode.blocking())
            .map_err(|error| LockError::os("flock", path, error))?;
        Ok(Self {
            file,
            path: path.to_owned(),
            mode,
            unlock,
        })
    }

    fn lock(&self) -> Option<&FileLock> {
        Some(self)
    }
}

impl Answer for Option<FileLock> {
    fn request(file: File, path: &Path, mode: Mode) -> Result<Self, LockError> {
        let unlock = Unlock::of(&file, path)?;
        match rustix::fs::flock(&file, mode.nonblocking()) {
            Ok(()) => Ok(Some(FileLock {
                file,
                path: path.to_owned(),
                mode,
                unlock,
            })),
            Err(rustix::io::Errno::WOULDBLOCK) => Ok(None),
            Err(error) => Err(LockError::os("flock", path, error)),
        }
    }

    fn lock(&self) -> Option<&FileLock> {
        self.as_ref()
    }
}

/// The destructor's unlock: a second descriptor of the lock's open file
/// description, so that [`FileLock`] needs no destructor of its own and
/// gives its file away whole.
///
/// `None` once a consuming hand-over ([`FileLock::into_file`],
/// [`FileLock::release`]) took the duty: the owner a consuming hand-over
/// gives away (`CLAUDE.md`, "A state is a sum"). No method but the
/// destructor reads it.
#[derive(Debug)]
struct Unlock(Option<OwnedFd>);

impl Unlock {
    /// The unlock of `file`, made before its lock is requested so that a
    /// granted lock always has it.
    fn of(file: &File, path: &Path) -> Result<Self, LockError> {
        let second = file
            .try_clone()
            .map_err(|error| LockError::os("dup", path, error))?;
        Ok(Self(Some(second.into())))
    }

    /// Close the second descriptor without unlocking: the lock lasts while
    /// the file's open file description does.
    fn hand_over(mut self) {
        drop(self.0.take());
    }
}

impl Drop for Unlock {
    fn drop(&mut self) {
        if let Some(descriptor) = &self.0 {
            // The last resort prints nothing: an explicit release answers
            // the failure, and the descriptors' close ends the lock with
            // the open file description.
            let _ = rustix::fs::flock(descriptor, FlockOperation::Unlock);
        }
    }
}

/// What the release of a lock answered after the work it guarded was done
/// ([`FileLock::release_beside`]). The work's result stands either way; a
/// failure is reported once, by the caller that reports to a person.
#[must_use = "a release that failed after its work is reported where a person reads it"]
#[derive(Debug)]
pub enum Released {
    /// The lock was given back.
    Unlocked,
    /// The unlock failed; the descriptors were closed all the same.
    NotUnlocked(LockError),
}

/// A held lock on one file, ended by [`Self::release`] (or, as the last
/// resort, dropped).
#[derive(Debug)]
pub struct FileLock {
    file: File,
    path: PathBuf,
    mode: Mode,
    unlock: Unlock,
}

impl FileLock {
    /// The lock of `path` in `mode`, or `None` while a conflicting lock is
    /// held; `moved` names what moves its directory.
    pub fn try_acquire(path: &Path, mode: Mode, moved: Moved) -> Result<Option<Self>, LockError> {
        Self::by_path(&Host, path, mode, moved)
    }

    /// The lock of `path` in `mode`, blocking until conflicting holders
    /// release it. The wait is not cancellable; [`Self::wait`] is.
    pub fn acquire(path: &Path, mode: Mode, moved: Moved) -> Result<Self, LockError> {
        Self::by_path(&Host, path, mode, moved)
    }

    /// The acquisition by path in `names`: open the path's file, refuse a
    /// network file system, lock it, and start again with the path's
    /// current file while the locked one lost its name, at most [`STARTS`]
    /// times.
    fn by_path<A: Answer>(
        names: &impl Names,
        path: &Path,
        mode: Mode,
        moved: Moved,
    ) -> Result<A, LockError> {
        for _ in 0..STARTS {
            let file = names.open(path)?;
            local(&file, path, moved)?;
            let answer = A::request(file, path, mode)?;
            let Some(lock) = answer.lock() else {
                return Ok(answer);
            };
            match names.name(&lock.file, path)? {
                Name::Held => return Ok(answer),
                // The destructor unlocks the file that lost its name.
                Name::Lost => drop(answer),
            }
        }
        Err(LockError::LostName {
            path: path.to_owned(),
        })
    }

    /// Lock `file`, which the caller opened (with its own flags, such as a
    /// privileged helper's `O_NOFOLLOW` and mode, or an inherited
    /// descriptor), as the lock file `path`; `None` while a conflicting lock
    /// is held. A file `path` no longer names is refused.
    pub fn try_lock(
        file: File,
        path: &Path,
        mode: Mode,
        moved: Moved,
    ) -> Result<Option<Self>, LockError> {
        Self::caller_opened(&Host, file, path, mode, moved)
    }

    /// Lock `file` as [`Self::try_lock`], blocking until conflicting
    /// holders release it.
    pub fn lock(file: File, path: &Path, mode: Mode, moved: Moved) -> Result<Self, LockError> {
        Self::caller_opened(&Host, file, path, mode, moved)
    }

    /// The lock of `file`, the caller's, as the file `path` names in
    /// `names`.
    fn caller_opened<A: Answer>(
        names: &impl Names,
        file: File,
        path: &Path,
        mode: Mode,
        moved: Moved,
    ) -> Result<A, LockError> {
        local(&file, path, moved)?;
        let answer = A::request(file, path, mode)?;
        let Some(lock) = answer.lock() else {
            return Ok(answer);
        };
        match names.name(&lock.file, path)? {
            Name::Held => Ok(answer),
            // The destructor unlocks the file the caller opened.
            Name::Lost => Err(LockError::LostName {
                path: path.to_owned(),
            }),
        }
    }

    /// The lock of `path` in `mode`, polling until it is free or this
    /// process is cancelled; `announce` runs once when the wait starts.
    pub fn wait(
        path: &Path,
        mode: Mode,
        moved: Moved,
        announce: impl FnOnce(),
    ) -> crate::Result<Self> {
        Self::wait_any(&[path.to_owned()], mode, moved, announce)
    }

    /// The first free lock of `paths` in `mode`, as [`Self::wait`].
    pub fn wait_any(
        paths: &[PathBuf],
        mode: Mode,
        moved: Moved,
        announce: impl FnOnce(),
    ) -> crate::Result<Self> {
        Self::wait_any_in(&Host, paths, mode, moved, announce)
    }

    /// [`Self::wait_any`] for the files `paths` name in `names`.
    fn wait_any_in(
        names: &impl Names,
        paths: &[PathBuf],
        mode: Mode,
        moved: Moved,
        announce: impl FnOnce(),
    ) -> crate::Result<Self> {
        if let Some(lock) = Self::first_free(names, paths, mode, moved)? {
            return Ok(lock);
        }
        announce();
        // The poll and its period are stage 1's task 8, the cancellable
        // wait's.
        loop {
            crate::sleep(Duration::from_millis(200))?;
            if let Some(lock) = Self::first_free(names, paths, mode, moved)? {
                return Ok(lock);
            }
        }
    }

    fn first_free(
        names: &impl Names,
        paths: &[PathBuf],
        mode: Mode,
        moved: Moved,
    ) -> Result<Option<Self>, LockError> {
        for path in paths {
            if let Some(lock) = Self::by_path(names, path, mode, moved)? {
                return Ok(Some(lock));
            }
        }
        Ok(None)
    }

    /// Make the held lock shared in place, blocking while an exclusive
    /// holder has the file. `flock(2)` does not make the conversion atomic:
    /// it removes the exclusive lock before it grants the shared one, so a
    /// waiting exclusive holder can take the file in between.
    pub fn downgrade(&mut self) -> Result<(), LockError> {
        rustix::fs::flock(&self.file, FlockOperation::LockShared)
            .map_err(|error| LockError::os("flock", &self.path, error))?;
        self.mode = Mode::Shared;
        Ok(())
    }

    /// Unlock the file and close it, answering the unlock's failure; the
    /// descriptors close either way.
    pub fn release(self) -> Result<(), LockError> {
        let Self {
            file, path, unlock, ..
        } = self;
        let unlocked = rustix::fs::flock(&file, FlockOperation::Unlock);
        unlock.hand_over();
        drop(file);
        unlocked.map_err(|error| LockError::os("unlock", &path, error))
    }

    /// [`Self::release`] after the work the lock guarded is done, where
    /// the site's own crate does not report to a person: the work's result
    /// stands, and the release's answer travels beside it.
    pub fn release_beside(self) -> Released {
        match self.release() {
            Ok(()) => Released::Unlocked,
            Err(error) => Released::NotUnlocked(error),
        }
    }

    /// The mode held.
    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// The lock file, for an owner record written into it.
    pub fn file(&self) -> &File {
        &self.file
    }

    /// The lock file's path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The descriptor with the lock still held: the lock then lasts as long
    /// as its open file description, for a descriptor handed to a program
    /// this process executes.
    pub fn into_file(self) -> File {
        let Self { file, unlock, .. } = self;
        unlock.hand_over();
        file
    }
}

#[cfg(test)]
mod tests;
