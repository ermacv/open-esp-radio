//! A file system held in memory, for tests: a tree of directories and files
//! that answers each operation as Linux does, with the kernel's own error
//! numbers, and that a test can make fail ([`Memory::fail`]), ask what it
//! was asked ([`Memory::asked`]) and crash ([`Memory::crash`]).
//!
//! What it models: names, contents, the permission bits (a new file or
//! directory takes its mode less a umask of [`UMASK`]) and what is durable.
//! A file's content is durable once a handle synced it; a directory's names
//! once the directory was synced. A crash keeps only what is durable. Where
//! it differs from the host: `..` is resolved by name, there are no links,
//! owners or other processes, and a directory is refused at its opening
//! (`EISDIR`) where the host refuses its first read.

use std::{
    collections::BTreeMap,
    ffi::OsString,
    io,
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

pub use rustix::io::Errno;

use crate::fs::{Creation, File, FileSystem, Kind, Metadata, NEW_FILE_MODE};

/// The umask a new file's or directory's mode is created under.
pub const UMASK: u32 = 0o022;

/// The mode a new directory is asked for: std's own, before the umask.
const NEW_DIRECTORY_MODE: u32 = 0o777;

/// The root directory's node.
const ROOT: u64 = 0;

/// An operation of [`FileSystem`] or [`File`], as [`Memory`] records and
/// fails it.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Operation {
    Read,
    Open,
    Metadata,
    Canonicalize,
    CreateDir,
    CreateNew,
    OpenAppend,
    Copy,
    Rename,
    RemoveFile,
    SyncDirectory,
    /// [`File::size`].
    Size,
    /// [`File::read`] and [`File::read_exact_at`].
    ReadFile,
    Write,
    SetLen,
    SyncData,
    SyncAll,
}

/// How a failed operation fails.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fault {
    /// The operation does nothing and answers this error.
    Refuse(Errno),
    /// A write stores the first `written` bytes, then answers `error`: a
    /// full disk, a killed writer. Any other operation is refused.
    Short { written: usize, error: Errno },
}

impl Fault {
    fn error(self) -> io::Error {
        match self {
            Self::Refuse(error) | Self::Short { error, .. } => refused(error),
        }
    }
}

/// A file system in memory; clones share one tree.
#[derive(Clone)]
pub struct Memory {
    tree: Arc<Mutex<Tree>>,
}

struct Tree {
    nodes: BTreeMap<u64, Node>,
    next: u64,
    /// Each failing operation: the calls that still pass, and the fault of
    /// every call after them.
    faults: BTreeMap<Operation, (usize, Fault)>,
    /// Every operation asked, in order, with the path it named (a handle's
    /// operation names its file's path at its opening).
    asked: Vec<(Operation, PathBuf)>,
}

enum Node {
    File {
        data: Vec<u8>,
        durable: Vec<u8>,
        mode: u32,
    },
    Directory {
        entries: BTreeMap<OsString, u64>,
        durable: BTreeMap<OsString, u64>,
        mode: u32,
    },
}

/// What a handle may do.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Access {
    Read,
    Write,
    ReadAppend,
}

/// An open file of a [`Memory`].
struct Handle {
    tree: Arc<Mutex<Tree>>,
    node: u64,
    path: PathBuf,
    position: u64,
    access: Access,
}

fn refused(errno: Errno) -> io::Error {
    io::Error::from_raw_os_error(errno.raw_os_error())
}

/// `path`'s names from the root, `.` and `..` resolved by name; the empty
/// path names nothing.
fn names(path: &Path) -> io::Result<Vec<OsString>> {
    if path.as_os_str().is_empty() {
        return Err(refused(Errno::NOENT));
    }
    let mut names = Vec::new();
    for component in path.components() {
        match component {
            Component::RootDir | Component::CurDir => {}
            Component::ParentDir => {
                names.pop();
            }
            Component::Normal(name) => names.push(name.to_owned()),
            Component::Prefix(_) => return Err(refused(Errno::INVAL)),
        }
    }
    Ok(names)
}

/// The absolute path of `names`.
fn absolute(names: &[OsString]) -> PathBuf {
    let mut path = PathBuf::from("/");
    path.extend(names);
    path
}

/// `size` as a file length.
fn length(size: usize) -> io::Result<u64> {
    u64::try_from(size).map_err(|_| refused(Errno::FBIG))
}

/// `offset` as a position in memory.
fn position(offset: u64) -> io::Result<usize> {
    usize::try_from(offset).map_err(|_| refused(Errno::FBIG))
}

impl Default for Memory {
    fn default() -> Self {
        Self::new()
    }
}

impl Memory {
    /// An empty tree: the root directory alone, durable.
    pub fn new() -> Self {
        let root = Node::Directory {
            entries: BTreeMap::new(),
            durable: BTreeMap::new(),
            mode: 0o755,
        };
        Self {
            tree: Arc::new(Mutex::new(Tree {
                nodes: BTreeMap::from([(ROOT, root)]),
                next: ROOT.saturating_add(1),
                faults: BTreeMap::new(),
                asked: Vec::new(),
            })),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Tree> {
        lock(&self.tree)
    }

    /// Place `bytes` at `path` as a file already on the disk: every missing
    /// directory is made, and the file and every name on its way are
    /// durable. Nothing is recorded or failed.
    pub fn put(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        let names = names(path)?;
        let (name, directories) = names.split_last().ok_or_else(|| refused(Errno::ISDIR))?;
        let mut tree = self.lock();
        let mut directory = ROOT;
        for next in directories {
            directory = match tree.entry(directory, next)? {
                Some(node) => node,
                None => tree.link(
                    directory,
                    next,
                    Node::Directory {
                        entries: BTreeMap::new(),
                        durable: BTreeMap::new(),
                        mode: NEW_DIRECTORY_MODE & !UMASK,
                    },
                )?,
            };
            tree.make_durable(directory);
        }
        let file = match tree.entry(directory, name)? {
            Some(node) => node,
            None => tree.link(
                directory,
                name,
                Node::File {
                    data: Vec::new(),
                    durable: Vec::new(),
                    mode: NEW_FILE_MODE & !UMASK,
                },
            )?,
        };
        match tree.nodes.get_mut(&file) {
            Some(Node::File { data, .. }) => bytes.clone_into(data),
            Some(Node::Directory { .. }) => return Err(refused(Errno::ISDIR)),
            None => return Err(refused(Errno::NOENT)),
        }
        tree.make_durable(file);
        let mut directory = ROOT;
        tree.make_durable(directory);
        for next in directories {
            directory = tree
                .entry(directory, next)?
                .ok_or_else(|| refused(Errno::NOENT))?;
            tree.make_durable(directory);
        }
        Ok(())
    }

    /// Fail every later call of `operation` with `fault`, until
    /// [`Memory::heal`].
    pub fn fail(&self, operation: Operation, fault: Fault) {
        self.fail_after(operation, 0, fault);
    }

    /// Let `passes` later calls of `operation` pass, then fail every call
    /// after them with `fault`, until [`Memory::heal`].
    pub fn fail_after(&self, operation: Operation, passes: usize, fault: Fault) {
        self.lock().faults.insert(operation, (passes, fault));
    }

    /// Fail nothing any more.
    pub fn heal(&self) {
        self.lock().faults.clear();
    }

    /// The path each call of `operation` named, in order.
    pub fn asked(&self, operation: Operation) -> Vec<PathBuf> {
        self.lock()
            .asked
            .iter()
            .filter(|(asked, _)| *asked == operation)
            .map(|(_, path)| path.clone())
            .collect()
    }

    /// Lose what is not durable, as a crash of the host does: each file
    /// keeps the content it last synced, each directory the names it last
    /// synced. Open handles name what they named.
    pub fn crash(&self) {
        for node in self.lock().nodes.values_mut() {
            match node {
                Node::File { data, durable, .. } => durable.clone_into(data),
                Node::Directory {
                    entries, durable, ..
                } => durable.clone_into(entries),
            }
        }
    }

    /// The names in the directory `path`, in order.
    pub fn names(&self, path: &Path) -> io::Result<Vec<OsString>> {
        let tree = self.lock();
        let node = tree.find(&names(path)?)?;
        match tree.nodes.get(&node) {
            Some(Node::Directory { entries, .. }) => Ok(entries.keys().cloned().collect()),
            Some(Node::File { .. }) => Err(refused(Errno::NOTDIR)),
            None => Err(refused(Errno::NOENT)),
        }
    }

    /// Record `operation` on `path` and answer its fault, if it fails.
    fn ask(&self, operation: Operation, path: &Path) -> io::Result<MutexGuard<'_, Tree>> {
        let mut tree = self.lock();
        tree.ask(operation, path)?;
        Ok(tree)
    }

    fn handle(&self, node: u64, path: &Path, access: Access) -> Box<dyn File> {
        Box::new(Handle {
            tree: Arc::clone(&self.tree),
            node,
            path: path.to_owned(),
            position: 0,
            access,
        })
    }

    /// A new file at `path` with `mode`, in a directory that exists.
    fn create(&self, operation: Operation, path: &Path, mode: u32) -> io::Result<u64> {
        let mut tree = self.ask(operation, path)?;
        let names = names(path)?;
        let (name, directory) = names.split_last().ok_or_else(|| refused(Errno::EXIST))?;
        let directory = tree.find(directory)?;
        if tree.entry(directory, name)?.is_some() {
            return Err(refused(Errno::EXIST));
        }
        tree.link(
            directory,
            name,
            Node::File {
                data: Vec::new(),
                durable: Vec::new(),
                mode: mode & !UMASK & 0o7777,
            },
        )
    }
}

fn lock(tree: &Mutex<Tree>) -> MutexGuard<'_, Tree> {
    tree.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Tree {
    fn ask(&mut self, operation: Operation, path: &Path) -> io::Result<Option<Fault>> {
        self.asked.push((operation, path.to_owned()));
        match self.faults.get_mut(&operation) {
            Some((passes, _)) if *passes > 0 => {
                *passes = passes.saturating_sub(1);
                Ok(None)
            }
            Some((_, Fault::Short { written, error })) if operation == Operation::Write => {
                Ok(Some(Fault::Short {
                    written: *written,
                    error: *error,
                }))
            }
            Some((_, fault)) => Err(fault.error()),
            None => Ok(None),
        }
    }

    /// The node `name` names in the directory `directory`, if any.
    fn entry(&self, directory: u64, name: &OsString) -> io::Result<Option<u64>> {
        match self.nodes.get(&directory) {
            Some(Node::Directory { entries, .. }) => Ok(entries.get(name).copied()),
            Some(Node::File { .. }) => Err(refused(Errno::NOTDIR)),
            None => Err(refused(Errno::NOENT)),
        }
    }

    /// The node `names` lead to from the root.
    fn find(&self, names: &[OsString]) -> io::Result<u64> {
        names.iter().try_fold(ROOT, |directory, name| {
            self.entry(directory, name)?
                .ok_or_else(|| refused(Errno::NOENT))
        })
    }

    /// The directory that holds the last of `names`, and that name; the
    /// root has none.
    fn holder<'a>(&self, names: &'a [OsString]) -> io::Result<(u64, &'a OsString)> {
        let (name, directory) = names.split_last().ok_or_else(|| refused(Errno::BUSY))?;
        Ok((self.find(directory)?, name))
    }

    /// Add `node` to the directory `directory` as `name`.
    fn link(&mut self, directory: u64, name: &OsString, node: Node) -> io::Result<u64> {
        let id = self.next;
        self.next = id.checked_add(1).ok_or_else(|| refused(Errno::NOSPC))?;
        match self.nodes.get_mut(&directory) {
            Some(Node::Directory { entries, .. }) => {
                entries.insert(name.clone(), id);
            }
            Some(Node::File { .. }) => return Err(refused(Errno::NOTDIR)),
            None => return Err(refused(Errno::NOENT)),
        }
        self.nodes.insert(id, node);
        Ok(id)
    }

    fn unlink(&mut self, directory: u64, name: &OsString) {
        if let Some(Node::Directory { entries, .. }) = self.nodes.get_mut(&directory) {
            entries.remove(name);
        }
    }

    fn make_durable(&mut self, node: u64) {
        match self.nodes.get_mut(&node) {
            Some(Node::File { data, durable, .. }) => data.clone_into(durable),
            Some(Node::Directory {
                entries, durable, ..
            }) => entries.clone_into(durable),
            None => {}
        }
    }

    fn kind(&self, node: u64) -> io::Result<Kind> {
        match self.nodes.get(&node) {
            Some(Node::File { .. }) => Ok(Kind::File),
            Some(Node::Directory { .. }) => Ok(Kind::Directory),
            None => Err(refused(Errno::NOENT)),
        }
    }

    /// The content of the file `node`; a directory is refused.
    fn data(&self, node: u64) -> io::Result<&Vec<u8>> {
        match self.nodes.get(&node) {
            Some(Node::File { data, .. }) => Ok(data),
            Some(Node::Directory { .. }) => Err(refused(Errno::ISDIR)),
            None => Err(refused(Errno::NOENT)),
        }
    }

    fn data_mut(&mut self, node: u64) -> io::Result<&mut Vec<u8>> {
        match self.nodes.get_mut(&node) {
            Some(Node::File { data, .. }) => Ok(data),
            Some(Node::Directory { .. }) => Err(refused(Errno::ISDIR)),
            None => Err(refused(Errno::NOENT)),
        }
    }

    fn is_empty_directory(&self, node: u64) -> bool {
        matches!(self.nodes.get(&node), Some(Node::Directory { entries, .. }) if entries.is_empty())
    }
}

impl FileSystem for Memory {
    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        let tree = self.ask(Operation::Read, path)?;
        let node = tree.find(&names(path)?)?;
        tree.data(node).cloned()
    }

    fn open(&self, path: &Path) -> io::Result<Box<dyn File>> {
        let node = {
            let tree = self.ask(Operation::Open, path)?;
            let node = tree.find(&names(path)?)?;
            tree.data(node)?;
            node
        };
        Ok(self.handle(node, path, Access::Read))
    }

    fn metadata(&self, path: &Path) -> io::Result<Metadata> {
        let tree = self.ask(Operation::Metadata, path)?;
        let node = tree.find(&names(path)?)?;
        match tree.nodes.get(&node) {
            Some(Node::File { data, mode, .. }) => Ok(Metadata {
                kind: Kind::File,
                len: length(data.len())?,
                mode: *mode,
            }),
            Some(Node::Directory { mode, .. }) => Ok(Metadata {
                kind: Kind::Directory,
                len: 0,
                mode: *mode,
            }),
            None => Err(refused(Errno::NOENT)),
        }
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        let tree = self.ask(Operation::Canonicalize, path)?;
        let names = names(path)?;
        tree.find(&names)?;
        Ok(absolute(&names))
    }

    fn create_dir(&self, path: &Path) -> io::Result<()> {
        let mut tree = self.ask(Operation::CreateDir, path)?;
        let names = names(path)?;
        let (name, directory) = names.split_last().ok_or_else(|| refused(Errno::EXIST))?;
        let directory = tree.find(directory)?;
        if tree.entry(directory, name)?.is_some() {
            return Err(refused(Errno::EXIST));
        }
        tree.link(
            directory,
            name,
            Node::Directory {
                entries: BTreeMap::new(),
                durable: BTreeMap::new(),
                mode: NEW_DIRECTORY_MODE & !UMASK,
            },
        )?;
        Ok(())
    }

    fn create_new(&self, path: &Path, mode: u32) -> io::Result<Box<dyn File>> {
        let node = self.create(Operation::CreateNew, path, mode)?;
        Ok(self.handle(node, path, Access::Write))
    }

    fn open_append(&self, path: &Path, creation: Creation) -> io::Result<Box<dyn File>> {
        let node = match creation {
            Creation::New => self.create(Operation::OpenAppend, path, NEW_FILE_MODE)?,
            Creation::Existing => {
                let tree = self.ask(Operation::OpenAppend, path)?;
                let node = tree.find(&names(path)?)?;
                tree.data(node)?;
                node
            }
        };
        Ok(self.handle(node, path, Access::ReadAppend))
    }

    fn copy(&self, from: &Path, to: &Path) -> io::Result<u64> {
        let mut tree = self.ask(Operation::Copy, from)?;
        let source = tree.find(&names(from)?)?;
        let (bytes, source_mode) = match tree.nodes.get(&source) {
            Some(Node::File { data, mode, .. }) => (data.clone(), *mode),
            Some(Node::Directory { .. }) => return Err(refused(Errno::INVAL)),
            None => return Err(refused(Errno::NOENT)),
        };
        let copied = length(bytes.len())?;
        let names = names(to)?;
        let (directory, name) = tree.holder(&names)?;
        match tree.entry(directory, name)? {
            Some(target) => match tree.nodes.get_mut(&target) {
                Some(Node::File { data, mode, .. }) => {
                    *data = bytes;
                    *mode = source_mode;
                }
                Some(Node::Directory { .. }) => return Err(refused(Errno::ISDIR)),
                None => return Err(refused(Errno::NOENT)),
            },
            None => {
                tree.link(
                    directory,
                    name,
                    Node::File {
                        data: bytes,
                        durable: Vec::new(),
                        mode: source_mode,
                    },
                )?;
            }
        }
        Ok(copied)
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        let mut tree = self.ask(Operation::Rename, from)?;
        let (from_names, to_names) = (names(from)?, names(to)?);
        let (from_directory, from_name) = tree.holder(&from_names)?;
        let moved = tree
            .entry(from_directory, from_name)?
            .ok_or_else(|| refused(Errno::NOENT))?;
        let (to_directory, to_name) = tree.holder(&to_names)?;
        let replaced = tree.entry(to_directory, to_name)?;
        if from_names == to_names {
            return Ok(());
        }
        if to_names.starts_with(&from_names) {
            return Err(refused(Errno::INVAL));
        }
        if let Some(replaced) = replaced {
            match (tree.kind(moved)?, tree.kind(replaced)?) {
                (Kind::Directory, Kind::Directory) if !tree.is_empty_directory(replaced) => {
                    return Err(refused(Errno::NOTEMPTY));
                }
                (Kind::Directory, Kind::File) => return Err(refused(Errno::NOTDIR)),
                (Kind::File, Kind::Directory) => return Err(refused(Errno::ISDIR)),
                _ => {}
            }
        }
        tree.unlink(from_directory, from_name);
        match tree.nodes.get_mut(&to_directory) {
            Some(Node::Directory { entries, .. }) => {
                entries.insert(to_name.clone(), moved);
                Ok(())
            }
            Some(Node::File { .. }) => Err(refused(Errno::NOTDIR)),
            None => Err(refused(Errno::NOENT)),
        }
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        let mut tree = self.ask(Operation::RemoveFile, path)?;
        let names = names(path)?;
        let (directory, name) = tree.holder(&names)?;
        let node = tree
            .entry(directory, name)?
            .ok_or_else(|| refused(Errno::NOENT))?;
        if tree.kind(node)? == Kind::Directory {
            return Err(refused(Errno::ISDIR));
        }
        tree.unlink(directory, name);
        Ok(())
    }

    fn sync_directory(&self, path: &Path) -> io::Result<()> {
        let mut tree = self.ask(Operation::SyncDirectory, path)?;
        let node = tree.find(&names(path)?)?;
        tree.make_durable(node);
        Ok(())
    }
}

impl Handle {
    fn ask(&self, operation: Operation) -> io::Result<(MutexGuard<'_, Tree>, Option<Fault>)> {
        let mut tree = lock(&self.tree);
        let fault = tree.ask(operation, &self.path)?;
        Ok((tree, fault))
    }

    fn readable(&self) -> io::Result<()> {
        match self.access {
            Access::Read | Access::ReadAppend => Ok(()),
            Access::Write => Err(refused(Errno::BADF)),
        }
    }

    fn writable(&self) -> io::Result<()> {
        match self.access {
            Access::Write | Access::ReadAppend => Ok(()),
            Access::Read => Err(refused(Errno::BADF)),
        }
    }
}

impl File for Handle {
    fn size(&self) -> io::Result<u64> {
        let (tree, _) = self.ask(Operation::Size)?;
        length(tree.data(self.node)?.len())
    }

    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.readable()?;
        let read = {
            let (tree, _) = self.ask(Operation::ReadFile)?;
            let data = tree.data(self.node)?;
            let rest = data.get(position(self.position)?..).unwrap_or_default();
            let mut read = 0_usize;
            for (slot, byte) in buffer.iter_mut().zip(rest) {
                *slot = *byte;
                read = read.saturating_add(1);
            }
            read
        };
        self.position = self.position.saturating_add(length(read)?);
        Ok(read)
    }

    fn read_exact_at(&self, buffer: &mut [u8], offset: u64) -> io::Result<()> {
        self.readable()?;
        let (tree, _) = self.ask(Operation::ReadFile)?;
        let data = tree.data(self.node)?;
        let start = position(offset)?;
        let end = start
            .checked_add(buffer.len())
            .ok_or_else(|| refused(Errno::FBIG))?;
        let bytes = data.get(start..end).ok_or_else(|| {
            io::Error::new(io::ErrorKind::UnexpectedEof, "failed to fill whole buffer")
        })?;
        for (slot, byte) in buffer.iter_mut().zip(bytes) {
            *slot = *byte;
        }
        Ok(())
    }

    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.writable()?;
        let access = self.access;
        let position = self.position;
        let written = {
            let (mut tree, fault) = self.ask(Operation::Write)?;
            let (stored, error) = match fault {
                Some(Fault::Short { written, error }) => {
                    (bytes.get(..written).unwrap_or(bytes), Some(error))
                }
                Some(Fault::Refuse(error)) => (&[][..], Some(error)),
                None => (bytes, None),
            };
            let data = tree.data_mut(self.node)?;
            let start = match access {
                Access::ReadAppend => data.len(),
                Access::Write | Access::Read => self::position(position)?,
            };
            let end = start
                .checked_add(stored.len())
                .ok_or_else(|| refused(Errno::FBIG))?;
            if data.len() < end {
                data.resize(end, 0);
            }
            for (slot, byte) in data.iter_mut().skip(start).zip(stored) {
                *slot = *byte;
            }
            if let Some(error) = error {
                return Err(refused(error));
            }
            end
        };
        self.position = length(written)?;
        Ok(())
    }

    fn set_len(&mut self, length: u64) -> io::Result<()> {
        self.writable()?;
        let (mut tree, _) = self.ask(Operation::SetLen)?;
        let length = position(length)?;
        tree.data_mut(self.node)?.resize(length, 0);
        Ok(())
    }

    fn sync_data(&self) -> io::Result<()> {
        let (mut tree, _) = self.ask(Operation::SyncData)?;
        tree.make_durable(self.node);
        Ok(())
    }

    fn sync_all(&self) -> io::Result<()> {
        let (mut tree, _) = self.ask(Operation::SyncAll)?;
        tree.make_durable(self.node);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn errno(result: io::Result<impl Sized>) -> Errno {
        Errno::from_io_error(&result.map(drop).unwrap_err()).unwrap()
    }

    #[test]
    fn each_operation_answers_the_kernels_error_for_a_name_it_cannot_take() {
        let fs = Memory::new();
        fs.put(Path::new("/d/f"), b"x").unwrap();
        assert_eq!(errno(fs.read(Path::new("/d/missing"))), Errno::NOENT);
        assert_eq!(errno(fs.read(Path::new("/d"))), Errno::ISDIR);
        assert_eq!(errno(fs.read(Path::new("/d/f/g"))), Errno::NOTDIR);
        assert_eq!(errno(fs.read(Path::new(""))), Errno::NOENT);
        assert_eq!(errno(fs.open(Path::new("/d"))), Errno::ISDIR);
        assert_eq!(errno(fs.create_dir(Path::new("/d"))), Errno::EXIST);
        assert_eq!(errno(fs.create_dir(Path::new("/"))), Errno::EXIST);
        assert_eq!(errno(fs.create_dir(Path::new("/x/y"))), Errno::NOENT);
        assert_eq!(errno(fs.create_new(Path::new("/d/f"), 0o600)), Errno::EXIST);
        assert_eq!(
            errno(fs.open_append(Path::new("/d/f"), Creation::New)),
            Errno::EXIST
        );
        assert_eq!(
            errno(fs.open_append(Path::new("/d/g"), Creation::Existing)),
            Errno::NOENT
        );
        assert_eq!(
            errno(fs.open_append(Path::new("/d"), Creation::Existing)),
            Errno::ISDIR
        );
        assert_eq!(errno(fs.remove_file(Path::new("/d"))), Errno::ISDIR);
        assert_eq!(errno(fs.remove_file(Path::new("/d/g"))), Errno::NOENT);
        assert_eq!(
            errno(fs.copy(Path::new("/d"), Path::new("/e"))),
            Errno::INVAL
        );
        assert_eq!(
            errno(fs.copy(Path::new("/d/f"), Path::new("/d"))),
            Errno::ISDIR
        );
        assert_eq!(errno(fs.canonicalize(Path::new("/d/g"))), Errno::NOENT);
        assert_eq!(errno(fs.sync_directory(Path::new("/e"))), Errno::NOENT);
        assert_eq!(
            fs.canonicalize(Path::new("d/./x/../f")).unwrap(),
            Path::new("/d/f")
        );
        assert_eq!(
            fs.metadata(Path::new("/d/f")).unwrap(),
            Metadata {
                kind: Kind::File,
                len: 1,
                mode: 0o644
            }
        );
        assert_eq!(fs.kind(Path::new("/d")).unwrap(), Some(Kind::Directory));
        assert_eq!(fs.kind(Path::new("/d/f")).unwrap(), Some(Kind::File));
        assert_eq!(fs.kind(Path::new("/d/g")).unwrap(), None);
        // Only an absent name is none: a path through a file is refused.
        assert_eq!(errno(fs.kind(Path::new("/d/f/g"))), Errno::NOTDIR);
    }

    #[test]
    fn a_rename_replaces_a_file_or_an_empty_directory_and_nothing_else() {
        let fs = Memory::new();
        for path in ["/a", "/b", "/full/x"] {
            fs.put(Path::new(path), path.as_bytes()).unwrap();
        }
        fs.create_dir(Path::new("/empty")).unwrap();
        fs.create_dir(Path::new("/other")).unwrap();
        assert_eq!(
            errno(fs.rename(Path::new("/a"), Path::new("/empty"))),
            Errno::ISDIR
        );
        assert_eq!(
            errno(fs.rename(Path::new("/empty"), Path::new("/a"))),
            Errno::NOTDIR
        );
        assert_eq!(
            errno(fs.rename(Path::new("/other"), Path::new("/full"))),
            Errno::NOTEMPTY
        );
        assert_eq!(
            errno(fs.rename(Path::new("/full"), Path::new("/full/x/y"))),
            Errno::NOTDIR
        );
        assert_eq!(
            errno(fs.rename(Path::new("/other"), Path::new("/other/y"))),
            Errno::INVAL
        );
        assert_eq!(
            errno(fs.rename(Path::new("/c"), Path::new("/d"))),
            Errno::NOENT
        );
        fs.rename(Path::new("/a"), Path::new("/a")).unwrap();
        fs.rename(Path::new("/a"), Path::new("/b")).unwrap();
        assert_eq!(fs.read(Path::new("/b")).unwrap(), b"/a");
        assert_eq!(fs.kind(Path::new("/a")).unwrap(), None);
        fs.rename(Path::new("/full"), Path::new("/empty")).unwrap();
        assert_eq!(fs.read(Path::new("/empty/x")).unwrap(), b"/full/x");
    }

    #[test]
    fn a_crash_keeps_what_was_synced_alone() {
        let fs = Memory::new();
        fs.put(Path::new("/d/kept"), b"old").unwrap();
        // Written, never synced: its content and its name are lost.
        let mut lost = fs.create_new(Path::new("/d/lost"), 0o666).unwrap();
        lost.write_all(b"lost").unwrap();
        // Synced, its name never synced: lost too.
        let mut unnamed = fs.create_new(Path::new("/d/unnamed"), 0o666).unwrap();
        unnamed.write_all(b"data").unwrap();
        unnamed.sync_all().unwrap();
        // A durable file's new content, never synced, is lost.
        let mut kept = fs
            .open_append(Path::new("/d/kept"), Creation::Existing)
            .unwrap();
        kept.write_all(b" new").unwrap();
        fs.crash();
        assert_eq!(fs.names(Path::new("/d")).unwrap(), ["kept"]);
        assert_eq!(fs.read(Path::new("/d/kept")).unwrap(), b"old");
        // Synced, then named: both survive.
        let mut named = fs.create_new(Path::new("/d/named"), 0o666).unwrap();
        named.write_all(b"data").unwrap();
        named.sync_data().unwrap();
        fs.sync_directory(Path::new("/d")).unwrap();
        fs.crash();
        assert_eq!(fs.read(Path::new("/d/named")).unwrap(), b"data");
    }

    #[test]
    fn a_fault_passes_its_calls_then_fails_until_healed_and_every_call_is_recorded() {
        let fs = Memory::new();
        fs.fail_after(Operation::CreateDir, 1, Fault::Refuse(Errno::NOSPC));
        fs.create_dir(Path::new("/a")).unwrap();
        assert_eq!(errno(fs.create_dir(Path::new("/b"))), Errno::NOSPC);
        assert_eq!(errno(fs.create_dir(Path::new("/c"))), Errno::NOSPC);
        assert_eq!(fs.kind(Path::new("/b")).unwrap(), None);
        fs.heal();
        fs.create_dir(Path::new("/d")).unwrap();
        assert_eq!(
            fs.asked(Operation::CreateDir),
            [
                Path::new("/a"),
                Path::new("/b"),
                Path::new("/c"),
                Path::new("/d")
            ]
        );
        // A short write is a refusal to every operation but a write.
        fs.fail(
            Operation::Rename,
            Fault::Short {
                written: 1,
                error: Errno::IO,
            },
        );
        assert_eq!(
            errno(fs.rename(Path::new("/a"), Path::new("/e"))),
            Errno::IO
        );
        assert!(fs.kind(Path::new("/a")).unwrap().is_some());
    }

    #[test]
    fn a_handle_reads_and_writes_as_it_was_opened() {
        let fs = Memory::new();
        let path = Path::new("/f");
        let mut new = fs.create_new(path, 0o640).unwrap();
        assert_eq!(fs.metadata(path).unwrap().mode, 0o640);
        new.write_all(b"abc").unwrap();
        new.write_all(b"de").unwrap();
        assert_eq!(errno(new.read(&mut [0; 2])), Errno::BADF);
        new.set_len(4).unwrap();
        new.set_len(6).unwrap();
        assert_eq!(fs.read(path).unwrap(), b"abcd\0\0");
        let mut reader = fs.open(path).unwrap();
        assert_eq!(errno(reader.write_all(b"x")), Errno::BADF);
        assert_eq!(errno(reader.set_len(0)), Errno::BADF);
        let mut buffer = [0; 4];
        assert_eq!(reader.read(&mut buffer).unwrap(), 4);
        assert_eq!(reader.read(&mut buffer).unwrap(), 2);
        assert_eq!(reader.read(&mut buffer).unwrap(), 0);
        reader.read_exact_at(&mut buffer[..2], 1).unwrap();
        assert_eq!(&buffer[..2], b"bc");
        assert_eq!(
            reader.read_exact_at(&mut buffer, 3).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
        let mut appending = fs.open_append(path, Creation::Existing).unwrap();
        appending.set_len(2).unwrap();
        appending.write_all(b"z").unwrap();
        assert_eq!(appending.size().unwrap(), 3);
        assert_eq!(fs.read(path).unwrap(), b"abz");
        // A copy takes the content and the mode, and replaces a file.
        fs.put(Path::new("/g"), b"old").unwrap();
        assert_eq!(fs.copy(path, Path::new("/g")).unwrap(), 3);
        assert_eq!(fs.read(Path::new("/g")).unwrap(), b"abz");
        assert_eq!(fs.metadata(Path::new("/g")).unwrap().mode, 0o640);
    }
}
