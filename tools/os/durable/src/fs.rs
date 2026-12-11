//! The file system a tool's files live in, as a value its caller passes:
//! [`Host`], the operating system's, in production, and
//! `Memory`, a tree in memory (feature `test-support`), in a test. Every function of
//! this crate that touches a file takes it, and so does every store built on
//! them; what a test checks is the order of the operations and what the code
//! does with their answers, never the host's disk.
//!
//! The operations are the calls the stores make, each one call of std or
//! the kernel, and answer the [`io::Error`] the kernel gives; a store
//! composes them. A handle
//! ([`File`]) is the open file a call made: its reads, writes and syncs are
//! the handle's own.

use std::{
    ffi::OsString,
    fs::{self, OpenOptions},
    io::{self, Read as _, Write as _},
    os::unix::fs::{FileExt as _, MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _},
    path::{Path, PathBuf},
};

/// The mode a new file is asked for when its creator names none: std's own,
/// before the process's umask.
pub const NEW_FILE_MODE: u32 = 0o666;

/// The file system a tool's files live in.
pub trait FileSystem: Send + Sync {
    /// The whole content of the file at `path`.
    fn read(&self, path: &Path) -> io::Result<Vec<u8>>;

    /// The file at `path`, open for reading from its start.
    fn open(&self, path: &Path) -> io::Result<Box<dyn File>>;

    /// What `path` names, through a symbolic link.
    fn metadata(&self, path: &Path) -> io::Result<Metadata>;

    /// What `path` names, a symbolic link itself ([`Kind::Link`]) where its
    /// last component is one.
    fn symlink_metadata(&self, path: &Path) -> io::Result<Metadata>;

    /// `path` made absolute, with every `.`, `..` and symbolic link
    /// resolved; it must exist.
    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf>;

    /// The names in the directory `path`, through a symbolic link, without
    /// `.` and `..`, in the order the file system gives them: a reader that
    /// depends on the order sorts them.
    fn read_dir(&self, path: &Path) -> io::Result<Vec<OsString>>;

    /// The target of the symbolic link `path`, which is not followed;
    /// anything else is refused (`EINVAL`).
    fn read_link(&self, path: &Path) -> io::Result<PathBuf>;

    /// Create the directory `path`, whose parent exists.
    fn create_dir(&self, path: &Path) -> io::Result<()>;

    /// Remove the empty directory `path`; a symbolic link is refused
    /// (`ENOTDIR`).
    fn remove_dir(&self, path: &Path) -> io::Result<()>;

    /// Remove `path` and everything below it, never following a symbolic
    /// link: a link, at `path` or below it, is removed as itself.
    fn remove_dir_all(&self, path: &Path) -> io::Result<()>;

    /// Create the symbolic link `link`, whose parent exists, naming
    /// `target`; a name already there is refused (`EEXIST`).
    fn create_symlink(&self, target: &Path, link: &Path) -> io::Result<()>;

    /// Set the permission bits of what `path` names, through a symbolic
    /// link, to `mode` (with set-user, set-group and sticky).
    fn set_mode(&self, path: &Path, mode: u32) -> io::Result<()>;

    /// Give what `path` names, through a symbolic link, to the user `uid`
    /// and the group `gid`.
    fn set_owner(&self, path: &Path, uid: u32, gid: u32) -> io::Result<()>;

    /// Create the file `path`, which must not exist, with `mode` (before
    /// the umask), open for writing.
    fn create_new(&self, path: &Path, mode: u32) -> io::Result<Box<dyn File>>;

    /// The file `path` open for writing and cut to empty, through a
    /// symbolic link: one already there keeps its mode, a new one is made
    /// with `mode` (before the umask) in a directory that exists.
    fn create(&self, path: &Path, mode: u32) -> io::Result<Box<dyn File>>;

    /// The file `path` open for reading and appending: a new one
    /// ([`Creation::New`], which must not exist) or the one there
    /// ([`Creation::Existing`]).
    fn open_append(&self, path: &Path, creation: Creation) -> io::Result<Box<dyn File>>;

    /// Copy the content and the permissions of the file `from` to `to`,
    /// replacing what `to` held; the bytes copied.
    fn copy(&self, from: &Path, to: &Path) -> io::Result<u64>;

    /// Rename `from` to `to`, replacing a file `to` (or an empty directory
    /// `to`, for a directory).
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()>;

    /// Remove the file `path`.
    fn remove_file(&self, path: &Path) -> io::Result<()>;

    /// Make the names in the directory `path` durable.
    fn sync_directory(&self, path: &Path) -> io::Result<()>;

    /// What `path` names, through a symbolic link: `None` when nothing is
    /// there (`ENOENT`); any other error of [`FileSystem::metadata`]
    /// (`EACCES`, `ENOTDIR`, `EIO`, ...) stays the error.
    fn kind(&self, path: &Path) -> io::Result<Option<Kind>> {
        match self.metadata(path) {
            Ok(metadata) => Ok(Some(metadata.kind)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }
}

/// An open file.
pub trait File: Send {
    /// The file's size.
    fn size(&self) -> io::Result<u64>;

    /// Read into `buffer` from the handle's position, which moves past
    /// what was read; zero at the end.
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize>;

    /// Fill `buffer` from byte `offset`; the handle's position stays.
    fn read_exact_at(&self, buffer: &mut [u8], offset: u64) -> io::Result<()>;

    /// Write all of `bytes`: at the end for an appending handle, else at
    /// the handle's position.
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()>;

    /// Cut or extend the file to `length` bytes.
    fn set_len(&mut self, length: u64) -> io::Result<()>;

    /// Make the file's data and size durable.
    fn sync_data(&self) -> io::Result<()>;

    /// Make the file's data and metadata durable.
    fn sync_all(&self) -> io::Result<()>;
}

/// Whether [`FileSystem::open_append`] makes the file.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Creation {
    /// A new file; one already there is refused (`EEXIST`).
    New,
    /// The file already there; none is refused (`ENOENT`).
    Existing,
}

/// What a path names.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    File,
    Directory,
    /// A device, a socket or a pipe.
    Other,
    /// A symbolic link: only [`FileSystem::symlink_metadata`] answers one.
    Link,
}

/// What [`FileSystem::metadata`] answers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Metadata {
    pub kind: Kind,
    /// The size in bytes.
    pub len: u64,
    /// The permission bits, with set-user, set-group and sticky.
    pub mode: u32,
    /// The owning user.
    pub uid: u32,
    /// The owning group.
    pub gid: u32,
}

impl Metadata {
    /// What the operating system's `metadata` says, as this crate names
    /// it: of a path, or of an open file (`fstat`).
    pub fn of(metadata: &fs::Metadata) -> Self {
        let kind = metadata.file_type();
        Self {
            kind: if kind.is_file() {
                Kind::File
            } else if kind.is_dir() {
                Kind::Directory
            } else if kind.is_symlink() {
                Kind::Link
            } else {
                Kind::Other
            },
            len: metadata.len(),
            mode: metadata.permissions().mode() & 0o7777,
            uid: metadata.uid(),
            gid: metadata.gid(),
        }
    }
}

/// The operating system's file system: one call of std or the kernel per
/// operation, and no decision. It is the thin line to the host's disk,
/// which no test reaches (a test creates no file); what a caller does with
/// its answers is tested on `Memory` (feature `test-support`).
#[derive(Clone, Copy, Debug, Default)]
pub struct Host;

/// An open file of the operating system.
struct HostFile(fs::File);

impl FileSystem for Host {
    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        fs::read(path)
    }

    fn open(&self, path: &Path) -> io::Result<Box<dyn File>> {
        Ok(Box::new(HostFile(fs::File::open(path)?)))
    }

    fn metadata(&self, path: &Path) -> io::Result<Metadata> {
        Ok(Metadata::of(&fs::metadata(path)?))
    }

    fn symlink_metadata(&self, path: &Path) -> io::Result<Metadata> {
        Ok(Metadata::of(&fs::symlink_metadata(path)?))
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        fs::canonicalize(path)
    }

    fn read_dir(&self, path: &Path) -> io::Result<Vec<OsString>> {
        fs::read_dir(path)?
            .map(|entry| entry.map(|entry| entry.file_name()))
            .collect()
    }

    fn read_link(&self, path: &Path) -> io::Result<PathBuf> {
        fs::read_link(path)
    }

    fn create_dir(&self, path: &Path) -> io::Result<()> {
        fs::create_dir(path)
    }

    fn remove_dir(&self, path: &Path) -> io::Result<()> {
        fs::remove_dir(path)
    }

    /// std's one call, which walks the tree through descriptors
    /// (`openat` with `O_NOFOLLOW`, then `unlinkat` relative to the
    /// directory opened), so a directory swapped for a link during the
    /// walk never redirects a removal (CVE-2022-21658, std since Rust
    /// 1.58.1). No test holds it.
    fn remove_dir_all(&self, path: &Path) -> io::Result<()> {
        fs::remove_dir_all(path)
    }

    fn create_symlink(&self, target: &Path, link: &Path) -> io::Result<()> {
        std::os::unix::fs::symlink(target, link)
    }

    fn set_mode(&self, path: &Path, mode: u32) -> io::Result<()> {
        fs::set_permissions(path, fs::Permissions::from_mode(mode))
    }

    fn set_owner(&self, path: &Path, uid: u32, gid: u32) -> io::Result<()> {
        std::os::unix::fs::chown(path, Some(uid), Some(gid))
    }

    fn create_new(&self, path: &Path, mode: u32) -> io::Result<Box<dyn File>> {
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(path)?;
        Ok(Box::new(HostFile(file)))
    }

    fn create(&self, path: &Path, mode: u32) -> io::Result<Box<dyn File>> {
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(mode)
            .open(path)?;
        Ok(Box::new(HostFile(file)))
    }

    fn open_append(&self, path: &Path, creation: Creation) -> io::Result<Box<dyn File>> {
        let file = OpenOptions::new()
            .read(true)
            .append(true)
            .create_new(creation == Creation::New)
            .open(path)?;
        Ok(Box::new(HostFile(file)))
    }

    fn copy(&self, from: &Path, to: &Path) -> io::Result<u64> {
        fs::copy(from, to)
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        fs::rename(from, to)
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        fs::remove_file(path)
    }

    fn sync_directory(&self, path: &Path) -> io::Result<()> {
        fs::File::open(path)?.sync_all()
    }
}

impl File for HostFile {
    fn size(&self) -> io::Result<u64> {
        Ok(self.0.metadata()?.len())
    }

    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.0.read(buffer)
    }

    fn read_exact_at(&self, buffer: &mut [u8], offset: u64) -> io::Result<()> {
        self.0.read_exact_at(buffer, offset)
    }

    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.0.write_all(bytes)
    }

    fn set_len(&mut self, length: u64) -> io::Result<()> {
        self.0.set_len(length)
    }

    fn sync_data(&self) -> io::Result<()> {
        self.0.sync_data()
    }

    fn sync_all(&self) -> io::Result<()> {
        self.0.sync_all()
    }
}
