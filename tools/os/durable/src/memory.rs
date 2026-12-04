//! A file system held in memory, for tests: a tree of directories and files
//! that answers each operation as Linux does, with the kernel's own error
//! numbers, and that a test can make fail ([`Memory::fail`]), ask what it
//! was asked ([`Memory::asked`]) and crash ([`Memory::crash`]).
//!
//! What it models: names, contents, the permission bits (a new file or
//! directory takes its mode less a umask of [`UMASK`]), owners (a new node
//! is the user's and group's [`OWNER`], until [`FileSystem::set_owner`]
//! gives it away) and what is durable.
//! A file's content is durable once a handle synced it; a directory's names
//! once the directory was synced. A crash keeps only what is durable.
//! Symbolic links ([`Memory::symlink`], [`FileSystem::create_symlink`]) are
//! followed as the kernel follows them: on every component of a path, and
//! on its last unless the operation names the link itself (`read_link`,
//! `symlink_metadata`, `rename`, `remove_file`, `remove_dir`,
//! `remove_dir_all`, a creation),
//! with `..` taken from the directory reached, and refused (`ELOOP`) past
//! [`MAX_LINKS`]. Where it differs from the host: a relative path starts at
//! the root; there is one caller, who may do anything, so no mode or owner
//! refuses an operation (a refusal is a [`Memory::fail`]), and no other
//! process; a directory's names come sorted; and a directory is refused at
//! its opening (`EISDIR`) where the host refuses its first read. Five
//! more, which no caller reaches:
//!
//! - `.`, `..` or a trailing `/` after a file: `/d/f/..` names `/d` and
//!   `/d/f/` the file, where the kernel refuses both (`ENOTDIR`);
//! - [`FileSystem::copy`] onto a dangling link replaces the link by a file,
//!   where the kernel creates the link's target;
//! - [`Memory::put`] and [`Memory::symlink`] refuse a link on their way
//!   (`ENOTDIR`), where the kernel follows it;
//! - [`FileSystem::set_owner`] keeps the set-user and set-group bits of a
//!   regular file, which chown(2) clears, the root's chown included;
//! - [`FileSystem::remove_dir_all`] refuses the root (`EBUSY`) at once,
//!   where the host empties it first.

use std::{
    collections::{BTreeMap, VecDeque},
    ffi::OsString,
    io,
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

pub use rustix::io::Errno;

use crate::fs::{Creation, File, FileSystem, Kind, Metadata, NEW_FILE_MODE};

/// The user and the group every new node belongs to: the root's, as the
/// tree's one caller is.
pub const OWNER: (u32, u32) = (0, 0);

/// The mode [`FileSystem::symlink_metadata`] answers for a link.
/// SOURCE: symlink(7), "the permissions of a symbolic link are 0777 and
/// are not used".
const LINK_MODE: u32 = 0o777;

/// The umask a new file's or directory's mode is created under.
pub const UMASK: u32 = 0o022;

/// The mode a new directory is asked for: std's own, before the umask.
const NEW_DIRECTORY_MODE: u32 = 0o777;

/// The root directory's node.
const ROOT: u64 = 0;

/// The symbolic links one resolution follows; one more is refused
/// (`ELOOP`). SOURCE: path_resolution(7), "a maximum of 40 symbolic
/// links".
pub const MAX_LINKS: usize = 40;

/// An operation of [`FileSystem`] or [`File`], as [`Memory`] records and
/// fails it.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Operation {
    Read,
    Open,
    Metadata,
    SymlinkMetadata,
    Canonicalize,
    ReadDir,
    ReadLink,
    CreateDir,
    RemoveDir,
    RemoveDirAll,
    CreateSymlink,
    SetMode,
    SetOwner,
    CreateNew,
    Create,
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
    /// The owner of each node [`FileSystem::set_owner`] gave away; every
    /// other node is [`OWNER`]'s.
    owners: BTreeMap<u64, (u32, u32)>,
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
    /// A symbolic link; its target is resolved where it is followed.
    Link { target: PathBuf },
}

/// Whether a resolution follows a symbolic link that is its last component.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Last {
    Follow,
    Name,
}

/// One step of a path's resolution.
enum Step {
    Root,
    Parent,
    Name(OsString),
}

/// What a path resolves to: the node, and the names that lead to it from
/// the root with no link among them.
struct Resolved {
    node: u64,
    names: Vec<OsString>,
}

/// The steps of `path`; the empty path names nothing.
fn steps(path: &Path) -> io::Result<VecDeque<Step>> {
    if path.as_os_str().is_empty() {
        return Err(refused(Errno::NOENT));
    }
    let mut steps = VecDeque::new();
    for component in path.components() {
        match component {
            Component::RootDir => steps.push_back(Step::Root),
            Component::CurDir => {}
            Component::ParentDir => steps.push_back(Step::Parent),
            Component::Normal(name) => steps.push_back(Step::Name(name.to_owned())),
            Component::Prefix(_) => return Err(refused(Errno::INVAL)),
        }
    }
    Ok(steps)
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
                owners: BTreeMap::new(),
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
        let names = plain_names(path)?;
        let (name, directories) = names.split_last().ok_or_else(|| refused(Errno::ISDIR))?;
        let mut tree = self.lock();
        let directory = tree.directories(directories)?;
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
            Some(Node::Link { .. }) => return Err(refused(Errno::EXIST)),
            None => return Err(refused(Errno::NOENT)),
        }
        tree.make_durable(file);
        tree.make_durable_on_the_way(directories)
    }

    /// Place a symbolic link at `link` that names `target`, as one already
    /// on the disk: every missing directory is made, and the link and every
    /// name on its way are durable. A name already there is refused
    /// (`EEXIST`). Nothing is recorded or failed.
    pub fn symlink(&self, target: &Path, link: &Path) -> io::Result<()> {
        let names = plain_names(link)?;
        let (name, directories) = names.split_last().ok_or_else(|| refused(Errno::EXIST))?;
        let mut tree = self.lock();
        let directory = tree.directories(directories)?;
        if tree.entry(directory, name)?.is_some() {
            return Err(refused(Errno::EXIST));
        }
        tree.link(
            directory,
            name,
            Node::Link {
                target: target.to_owned(),
            },
        )?;
        tree.make_durable_on_the_way(directories)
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
                Node::Link { .. } => {}
            }
        }
    }

    /// The names in the directory `path`, in order.
    pub fn names(&self, path: &Path) -> io::Result<Vec<OsString>> {
        let tree = self.lock();
        let node = tree.resolve(path, Last::Follow)?.node;
        tree.entries(node)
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
    fn create_file(&self, operation: Operation, path: &Path, mode: u32) -> io::Result<u64> {
        let mut tree = self.ask(operation, path)?;
        let (directory, _, name) = tree.holder(path, Errno::EXIST)?;
        if tree.entry(directory, &name)?.is_some() {
            return Err(refused(Errno::EXIST));
        }
        tree.link(
            directory,
            &name,
            Node::File {
                data: Vec::new(),
                durable: Vec::new(),
                mode: mode & !UMASK & 0o7777,
            },
        )
    }
}

/// `path`'s names, for a placement that resolves nothing: `..`, a prefix
/// or the empty path is refused.
fn plain_names(path: &Path) -> io::Result<Vec<OsString>> {
    steps(path)?
        .into_iter()
        .filter_map(|step| match step {
            Step::Root => None,
            Step::Parent => Some(Err(refused(Errno::INVAL))),
            Step::Name(name) => Some(Ok(name)),
        })
        .collect()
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
            Some(Node::File { .. } | Node::Link { .. }) => Err(refused(Errno::NOTDIR)),
            None => Err(refused(Errno::NOENT)),
        }
    }

    /// The names in the directory `node`, sorted.
    fn entries(&self, node: u64) -> io::Result<Vec<OsString>> {
        match self.nodes.get(&node) {
            Some(Node::Directory { entries, .. }) => Ok(entries.keys().cloned().collect()),
            Some(Node::File { .. } | Node::Link { .. }) => Err(refused(Errno::NOTDIR)),
            None => Err(refused(Errno::NOENT)),
        }
    }

    /// What `path` resolves to, as the kernel resolves it: from the root
    /// (a relative path too), each link followed where it stands (its last
    /// component only for [`Last::Follow`]), and `..` taken from the
    /// directory reached, the root's own being the root.
    fn resolve(&self, path: &Path, last: Last) -> io::Result<Resolved> {
        let mut pending = steps(path)?;
        // The directories reached below the root, each with its name.
        let mut reached: Vec<(u64, OsString)> = Vec::new();
        let mut links = 0_usize;
        while let Some(step) = pending.pop_front() {
            match step {
                Step::Root => reached.clear(),
                Step::Parent => {
                    reached.pop();
                }
                Step::Name(name) => {
                    let directory = reached.last().map_or(ROOT, |(node, _)| *node);
                    let node = self
                        .entry(directory, &name)?
                        .ok_or_else(|| refused(Errno::NOENT))?;
                    match self.nodes.get(&node) {
                        Some(Node::Link { target })
                            if !pending.is_empty() || last == Last::Follow =>
                        {
                            links = links.saturating_add(1);
                            if links > MAX_LINKS {
                                return Err(refused(Errno::LOOP));
                            }
                            let mut followed = steps(target)?;
                            followed.append(&mut pending);
                            pending = followed;
                        }
                        _ => reached.push((node, name)),
                    }
                }
            }
        }
        Ok(Resolved {
            node: reached.last().map_or(ROOT, |(node, _)| *node),
            names: reached.into_iter().map(|(_, name)| name).collect(),
        })
    }

    /// The directory that holds the last component of `path`, resolved
    /// through links, its names, and that component, which is not
    /// resolved; a path that ends in no name (the root, `..`) answers
    /// `none`.
    fn holder(&self, path: &Path, none: Errno) -> io::Result<(u64, Vec<OsString>, OsString)> {
        if path.as_os_str().is_empty() {
            return Err(refused(Errno::NOENT));
        }
        let name = path.file_name().ok_or_else(|| refused(none))?;
        let parent = match path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            _ => Path::new("/"),
        };
        let Resolved { node, names } = self.resolve(parent, Last::Follow)?;
        Ok((node, names, name.to_owned()))
    }

    /// The path a creation through `path` makes, as the kernel's `O_CREAT`
    /// without `O_EXCL` makes it: `path` itself, or the target its dangling
    /// link names, followed to the name no entry holds.
    fn created(&self, path: &Path) -> io::Result<PathBuf> {
        let mut path = path.to_path_buf();
        for _ in 0..=MAX_LINKS {
            let (directory, _, name) = self.holder(&path, Errno::ISDIR)?;
            match self
                .entry(directory, &name)?
                .map(|node| self.nodes.get(&node))
            {
                Some(Some(Node::Link { target })) => {
                    // A relative target is taken from the link's directory;
                    // an absolute one replaces the path.
                    path = path.parent().unwrap_or(Path::new("/")).join(target);
                }
                _ => return Ok(path),
            }
        }
        Err(refused(Errno::LOOP))
    }

    /// The directories `names` lead to from the root, each made where
    /// missing; a link on the way is refused (`ENOTDIR`).
    fn directories(&mut self, names: &[OsString]) -> io::Result<u64> {
        let mut directory = ROOT;
        for next in names {
            directory = match self.entry(directory, next)? {
                Some(node) => node,
                None => self.link(
                    directory,
                    next,
                    Node::Directory {
                        entries: BTreeMap::new(),
                        durable: BTreeMap::new(),
                        mode: NEW_DIRECTORY_MODE & !UMASK,
                    },
                )?,
            };
        }
        Ok(directory)
    }

    /// Make the root and every directory `names` lead to durable.
    fn make_durable_on_the_way(&mut self, names: &[OsString]) -> io::Result<()> {
        let mut directory = ROOT;
        self.make_durable(directory);
        for next in names {
            directory = self
                .entry(directory, next)?
                .ok_or_else(|| refused(Errno::NOENT))?;
            self.make_durable(directory);
        }
        Ok(())
    }

    /// Add `node` to the directory `directory` as `name`.
    fn link(&mut self, directory: u64, name: &OsString, node: Node) -> io::Result<u64> {
        let id = self.next;
        self.next = id.checked_add(1).ok_or_else(|| refused(Errno::NOSPC))?;
        match self.nodes.get_mut(&directory) {
            Some(Node::Directory { entries, .. }) => {
                entries.insert(name.clone(), id);
            }
            Some(Node::File { .. } | Node::Link { .. }) => return Err(refused(Errno::NOTDIR)),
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
            Some(Node::Link { .. }) | None => {}
        }
    }

    /// Whether `node` is a directory; a link is not.
    fn is_directory(&self, node: u64) -> io::Result<bool> {
        match self.nodes.get(&node) {
            Some(Node::Directory { .. }) => Ok(true),
            Some(Node::File { .. } | Node::Link { .. }) => Ok(false),
            None => Err(refused(Errno::NOENT)),
        }
    }

    /// The content of the file `node`; a directory is refused, and a
    /// link, which a resolution that follows links never ends on, too.
    fn data(&self, node: u64) -> io::Result<&Vec<u8>> {
        match self.nodes.get(&node) {
            Some(Node::File { data, .. }) => Ok(data),
            Some(Node::Directory { .. }) => Err(refused(Errno::ISDIR)),
            Some(Node::Link { .. }) => Err(refused(Errno::LOOP)),
            None => Err(refused(Errno::NOENT)),
        }
    }

    fn data_mut(&mut self, node: u64) -> io::Result<&mut Vec<u8>> {
        match self.nodes.get_mut(&node) {
            Some(Node::File { data, .. }) => Ok(data),
            Some(Node::Directory { .. }) => Err(refused(Errno::ISDIR)),
            Some(Node::Link { .. }) => Err(refused(Errno::LOOP)),
            None => Err(refused(Errno::NOENT)),
        }
    }

    /// What [`FileSystem::metadata`] answers of `node`, a link's own for
    /// a link.
    fn metadata(&self, node: u64) -> io::Result<Metadata> {
        let (uid, gid) = self.owners.get(&node).copied().unwrap_or(OWNER);
        let (kind, len, mode) = match self.nodes.get(&node) {
            Some(Node::File { data, mode, .. }) => (Kind::File, length(data.len())?, *mode),
            Some(Node::Directory { mode, .. }) => (Kind::Directory, 0, *mode),
            Some(Node::Link { target }) => {
                (Kind::Link, length(target.as_os_str().len())?, LINK_MODE)
            }
            None => return Err(refused(Errno::NOENT)),
        };
        Ok(Metadata {
            kind,
            len,
            mode,
            uid,
            gid,
        })
    }

    fn is_empty_directory(&self, node: u64) -> bool {
        matches!(self.nodes.get(&node), Some(Node::Directory { entries, .. }) if entries.is_empty())
    }
}

impl FileSystem for Memory {
    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        let tree = self.ask(Operation::Read, path)?;
        let node = tree.resolve(path, Last::Follow)?.node;
        tree.data(node).cloned()
    }

    fn open(&self, path: &Path) -> io::Result<Box<dyn File>> {
        let node = {
            let tree = self.ask(Operation::Open, path)?;
            let node = tree.resolve(path, Last::Follow)?.node;
            tree.data(node)?;
            node
        };
        Ok(self.handle(node, path, Access::Read))
    }

    fn metadata(&self, path: &Path) -> io::Result<Metadata> {
        let tree = self.ask(Operation::Metadata, path)?;
        let node = tree.resolve(path, Last::Follow)?.node;
        tree.metadata(node)
    }

    fn symlink_metadata(&self, path: &Path) -> io::Result<Metadata> {
        let tree = self.ask(Operation::SymlinkMetadata, path)?;
        let node = tree.resolve(path, Last::Name)?.node;
        tree.metadata(node)
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        let tree = self.ask(Operation::Canonicalize, path)?;
        Ok(absolute(&tree.resolve(path, Last::Follow)?.names))
    }

    fn read_dir(&self, path: &Path) -> io::Result<Vec<OsString>> {
        let tree = self.ask(Operation::ReadDir, path)?;
        let node = tree.resolve(path, Last::Follow)?.node;
        tree.entries(node)
    }

    fn read_link(&self, path: &Path) -> io::Result<PathBuf> {
        let tree = self.ask(Operation::ReadLink, path)?;
        match tree.nodes.get(&tree.resolve(path, Last::Name)?.node) {
            Some(Node::Link { target }) => Ok(target.clone()),
            Some(Node::File { .. } | Node::Directory { .. }) => Err(refused(Errno::INVAL)),
            None => Err(refused(Errno::NOENT)),
        }
    }

    fn create_dir(&self, path: &Path) -> io::Result<()> {
        let mut tree = self.ask(Operation::CreateDir, path)?;
        let (directory, _, name) = tree.holder(path, Errno::EXIST)?;
        if tree.entry(directory, &name)?.is_some() {
            return Err(refused(Errno::EXIST));
        }
        tree.link(
            directory,
            &name,
            Node::Directory {
                entries: BTreeMap::new(),
                durable: BTreeMap::new(),
                mode: NEW_DIRECTORY_MODE & !UMASK,
            },
        )?;
        Ok(())
    }

    fn remove_dir(&self, path: &Path) -> io::Result<()> {
        let mut tree = self.ask(Operation::RemoveDir, path)?;
        let (directory, _, name) = tree.holder(path, Errno::BUSY)?;
        let node = tree
            .entry(directory, &name)?
            .ok_or_else(|| refused(Errno::NOENT))?;
        if !tree.is_directory(node)? {
            return Err(refused(Errno::NOTDIR));
        }
        if !tree.is_empty_directory(node) {
            return Err(refused(Errno::NOTEMPTY));
        }
        tree.unlink(directory, &name);
        Ok(())
    }

    fn remove_dir_all(&self, path: &Path) -> io::Result<()> {
        let mut tree = self.ask(Operation::RemoveDirAll, path)?;
        let (directory, _, name) = tree.holder(path, Errno::BUSY)?;
        // What lay below it is reached by no name once its own is gone,
        // and a crash brings it back as its directories last synced it, as
        // it would after the host's walk: unlinking its name is the whole
        // removal.
        tree.entry(directory, &name)?
            .ok_or_else(|| refused(Errno::NOENT))?;
        tree.unlink(directory, &name);
        Ok(())
    }

    fn create_symlink(&self, target: &Path, link: &Path) -> io::Result<()> {
        let mut tree = self.ask(Operation::CreateSymlink, link)?;
        let (directory, _, name) = tree.holder(link, Errno::EXIST)?;
        if tree.entry(directory, &name)?.is_some() {
            return Err(refused(Errno::EXIST));
        }
        tree.link(
            directory,
            &name,
            Node::Link {
                target: target.to_owned(),
            },
        )?;
        Ok(())
    }

    fn set_mode(&self, path: &Path, mode: u32) -> io::Result<()> {
        let mut tree = self.ask(Operation::SetMode, path)?;
        let node = tree.resolve(path, Last::Follow)?.node;
        match tree.nodes.get_mut(&node) {
            Some(Node::File { mode: held, .. } | Node::Directory { mode: held, .. }) => {
                *held = mode & 0o7777;
                Ok(())
            }
            Some(Node::Link { .. }) => Err(refused(Errno::LOOP)),
            None => Err(refused(Errno::NOENT)),
        }
    }

    fn set_owner(&self, path: &Path, uid: u32, gid: u32) -> io::Result<()> {
        let mut tree = self.ask(Operation::SetOwner, path)?;
        let node = tree.resolve(path, Last::Follow)?.node;
        tree.owners.insert(node, (uid, gid));
        Ok(())
    }

    fn create_new(&self, path: &Path, mode: u32) -> io::Result<Box<dyn File>> {
        let node = self.create_file(Operation::CreateNew, path, mode)?;
        Ok(self.handle(node, path, Access::Write))
    }

    fn create(&self, path: &Path, mode: u32) -> io::Result<Box<dyn File>> {
        let mut tree = self.ask(Operation::Create, path)?;
        // The file is opened through a link, as the kernel's open does.
        let node = match tree.resolve(path, Last::Follow) {
            Ok(resolved) => {
                match tree.nodes.get_mut(&resolved.node) {
                    Some(Node::File { data, .. }) => data.clear(),
                    Some(Node::Directory { .. }) => return Err(refused(Errno::ISDIR)),
                    Some(Node::Link { .. }) => return Err(refused(Errno::LOOP)),
                    None => return Err(refused(Errno::NOENT)),
                }
                resolved.node
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let created = tree.created(path)?;
                let (directory, _, name) = tree.holder(&created, Errno::ISDIR)?;
                tree.link(
                    directory,
                    &name,
                    Node::File {
                        data: Vec::new(),
                        durable: Vec::new(),
                        mode: mode & !UMASK & 0o7777,
                    },
                )?
            }
            Err(error) => return Err(error),
        };
        drop(tree);
        Ok(self.handle(node, path, Access::Write))
    }

    fn open_append(&self, path: &Path, creation: Creation) -> io::Result<Box<dyn File>> {
        let node = match creation {
            Creation::New => self.create_file(Operation::OpenAppend, path, NEW_FILE_MODE)?,
            Creation::Existing => {
                let tree = self.ask(Operation::OpenAppend, path)?;
                let node = tree.resolve(path, Last::Follow)?.node;
                tree.data(node)?;
                node
            }
        };
        Ok(self.handle(node, path, Access::ReadAppend))
    }

    fn copy(&self, from: &Path, to: &Path) -> io::Result<u64> {
        let mut tree = self.ask(Operation::Copy, from)?;
        let source = tree.resolve(from, Last::Follow)?.node;
        let (bytes, source_mode) = match tree.nodes.get(&source) {
            Some(Node::File { data, mode, .. }) => (data.clone(), *mode),
            Some(Node::Directory { .. }) => return Err(refused(Errno::INVAL)),
            Some(Node::Link { .. }) => return Err(refused(Errno::LOOP)),
            None => return Err(refused(Errno::NOENT)),
        };
        let copied = length(bytes.len())?;
        // The target is opened through a link, as the kernel's open does.
        let target = match tree.resolve(to, Last::Follow) {
            Ok(resolved) => Some(resolved.node),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        match target {
            Some(target) => match tree.nodes.get_mut(&target) {
                Some(Node::File { data, mode, .. }) => {
                    *data = bytes;
                    *mode = source_mode;
                }
                Some(Node::Directory { .. }) => return Err(refused(Errno::ISDIR)),
                Some(Node::Link { .. }) => return Err(refused(Errno::LOOP)),
                None => return Err(refused(Errno::NOENT)),
            },
            None => {
                let (directory, _, name) = tree.holder(to, Errno::ISDIR)?;
                tree.link(
                    directory,
                    &name,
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
        let (from_directory, mut from_names, from_name) = tree.holder(from, Errno::BUSY)?;
        let moved = tree
            .entry(from_directory, &from_name)?
            .ok_or_else(|| refused(Errno::NOENT))?;
        let (to_directory, mut to_names, to_name) = tree.holder(to, Errno::BUSY)?;
        let replaced = tree.entry(to_directory, &to_name)?;
        from_names.push(from_name.clone());
        to_names.push(to_name.clone());
        if from_names == to_names {
            return Ok(());
        }
        if to_names.starts_with(&from_names) {
            return Err(refused(Errno::INVAL));
        }
        if let Some(replaced) = replaced {
            match (tree.is_directory(moved)?, tree.is_directory(replaced)?) {
                (true, true) if !tree.is_empty_directory(replaced) => {
                    return Err(refused(Errno::NOTEMPTY));
                }
                (true, false) => return Err(refused(Errno::NOTDIR)),
                (false, true) => return Err(refused(Errno::ISDIR)),
                _ => {}
            }
        }
        tree.unlink(from_directory, &from_name);
        match tree.nodes.get_mut(&to_directory) {
            Some(Node::Directory { entries, .. }) => {
                entries.insert(to_name, moved);
                Ok(())
            }
            Some(Node::File { .. } | Node::Link { .. }) => Err(refused(Errno::NOTDIR)),
            None => Err(refused(Errno::NOENT)),
        }
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        let mut tree = self.ask(Operation::RemoveFile, path)?;
        let (directory, _, name) = tree.holder(path, Errno::BUSY)?;
        let node = tree
            .entry(directory, &name)?
            .ok_or_else(|| refused(Errno::NOENT))?;
        if tree.is_directory(node)? {
            return Err(refused(Errno::ISDIR));
        }
        tree.unlink(directory, &name);
        Ok(())
    }

    fn sync_directory(&self, path: &Path) -> io::Result<()> {
        let mut tree = self.ask(Operation::SyncDirectory, path)?;
        let node = tree.resolve(path, Last::Follow)?.node;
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
        // `..` is taken from the directory reached: one that is not there
        // cannot be left.
        assert_eq!(
            errno(fs.canonicalize(Path::new("d/./x/../f"))),
            Errno::NOENT
        );
        fs.create_dir(Path::new("/d/x")).unwrap();
        assert_eq!(
            fs.canonicalize(Path::new("d/./x/../f")).unwrap(),
            Path::new("/d/f")
        );
        assert_eq!(
            fs.metadata(Path::new("/d/f")).unwrap(),
            Metadata {
                kind: Kind::File,
                len: 1,
                mode: 0o644,
                uid: 0,
                gid: 0,
            }
        );
        assert_eq!(fs.kind(Path::new("/d")).unwrap(), Some(Kind::Directory));
        assert_eq!(fs.kind(Path::new("/d/f")).unwrap(), Some(Kind::File));
        assert_eq!(fs.kind(Path::new("/d/g")).unwrap(), None);
        // Only an absent name is none: a path through a file is refused.
        assert_eq!(errno(fs.kind(Path::new("/d/f/g"))), Errno::NOTDIR);
    }

    #[test]
    fn a_link_is_followed_wherever_it_stands_and_named_where_the_operation_names_it() {
        let fs = Memory::new();
        fs.put(Path::new("/real/dir/f"), b"data").unwrap();
        fs.symlink(Path::new("/real/dir"), Path::new("/by-id/dir"))
            .unwrap();
        fs.symlink(Path::new("dir/f"), Path::new("/real/f"))
            .unwrap();
        fs.symlink(Path::new("../real/f"), Path::new("/by-id/relative"))
            .unwrap();
        // Through a link on the way and at the end.
        assert_eq!(fs.read(Path::new("/by-id/dir/f")).unwrap(), b"data");
        assert_eq!(fs.read(Path::new("/real/f")).unwrap(), b"data");
        assert_eq!(fs.read(Path::new("/by-id/relative")).unwrap(), b"data");
        assert_eq!(
            fs.kind(Path::new("/by-id/dir")).unwrap(),
            Some(Kind::Directory)
        );
        assert_eq!(fs.metadata(Path::new("/real/f")).unwrap().len, 4);
        assert_eq!(fs.read_dir(Path::new("/by-id/dir")).unwrap(), ["f"]);
        let opened = fs.open(Path::new("/by-id/relative")).unwrap();
        assert_eq!(opened.size().unwrap(), 4);
        // `..` leaves the directory the link reached, not the link's own.
        assert_eq!(
            fs.canonicalize(Path::new("/by-id/dir/../dir/f")).unwrap(),
            Path::new("/real/dir/f")
        );
        assert_eq!(
            fs.canonicalize(Path::new("/by-id/relative")).unwrap(),
            Path::new("/real/dir/f")
        );
        // The link itself: its target, and its own name to remove.
        assert_eq!(
            fs.read_link(Path::new("/by-id/relative")).unwrap(),
            Path::new("../real/f")
        );
        assert_eq!(errno(fs.read_link(Path::new("/real/dir/f"))), Errno::INVAL);
        assert_eq!(errno(fs.read_link(Path::new("/by-id/none"))), Errno::NOENT);
        assert_eq!(
            errno(fs.create_new(Path::new("/real/f"), 0o600)),
            Errno::EXIST
        );
        fs.remove_file(Path::new("/by-id/dir")).unwrap();
        assert_eq!(fs.read(Path::new("/real/dir/f")).unwrap(), b"data");
        assert_eq!(fs.kind(Path::new("/by-id/dir")).unwrap(), None);
        // A link to nothing names nothing.
        fs.symlink(Path::new("/gone"), Path::new("/dangling"))
            .unwrap();
        assert_eq!(fs.kind(Path::new("/dangling")).unwrap(), None);
        assert_eq!(
            fs.read_link(Path::new("/dangling")).unwrap(),
            Path::new("/gone")
        );
    }

    #[test]
    fn a_link_is_looked_at_itself_and_modes_and_owners_are_set_through_it() {
        let fs = Memory::new();
        fs.put(Path::new("/d/f"), b"x").unwrap();
        fs.create_symlink(Path::new("f"), Path::new("/d/l"))
            .unwrap();
        assert_eq!(
            errno(fs.create_symlink(Path::new("g"), Path::new("/d/l"))),
            Errno::EXIST
        );
        assert_eq!(
            errno(fs.create_symlink(Path::new("g"), Path::new("/e/l"))),
            Errno::NOENT
        );
        assert_eq!(
            fs.symlink_metadata(Path::new("/d/l")).unwrap(),
            Metadata {
                kind: Kind::Link,
                len: 1,
                mode: 0o777,
                uid: 0,
                gid: 0,
            }
        );
        assert_eq!(
            fs.symlink_metadata(Path::new("/d/f")).unwrap().kind,
            Kind::File
        );
        assert_eq!(fs.metadata(Path::new("/d/l")).unwrap().kind, Kind::File);
        fs.set_mode(Path::new("/d/l"), 0o4750).unwrap();
        fs.set_owner(Path::new("/d/l"), 1000, 100).unwrap();
        let file = fs.metadata(Path::new("/d/f")).unwrap();
        assert_eq!((file.mode, file.uid, file.gid), (0o4750, 1000, 100));
        let link = fs.symlink_metadata(Path::new("/d/l")).unwrap();
        assert_eq!((link.mode, link.uid, link.gid), (0o777, 0, 0));
        fs.create_symlink(Path::new("missing"), Path::new("/d/dangling"))
            .unwrap();
        // `kind` follows the link: a dangling one names nothing; only
        // `symlink_metadata` answers the link.
        assert_eq!(fs.kind(Path::new("/d/dangling")).unwrap(), None);
        assert_eq!(fs.kind(Path::new("/d/l")).unwrap(), Some(Kind::File));
        assert_eq!(
            fs.symlink_metadata(Path::new("/d/dangling")).unwrap().kind,
            Kind::Link
        );
        assert_eq!(
            errno(fs.set_mode(Path::new("/d/dangling"), 0o600)),
            Errno::NOENT
        );
        assert_eq!(
            errno(fs.set_owner(Path::new("/d/dangling"), 1, 1)),
            Errno::NOENT
        );
    }

    #[test]
    fn only_an_empty_directory_is_removed_as_one() {
        let fs = Memory::new();
        fs.put(Path::new("/d/e/f"), b"x").unwrap();
        fs.symlink(Path::new("/d/e"), Path::new("/d/l")).unwrap();
        assert_eq!(errno(fs.remove_dir(Path::new("/d/e"))), Errno::NOTEMPTY);
        assert_eq!(errno(fs.remove_dir(Path::new("/d/e/f"))), Errno::NOTDIR);
        assert_eq!(errno(fs.remove_dir(Path::new("/d/l"))), Errno::NOTDIR);
        assert_eq!(errno(fs.remove_dir(Path::new("/d/g"))), Errno::NOENT);
        fs.remove_file(Path::new("/d/e/f")).unwrap();
        fs.remove_dir(Path::new("/d/e")).unwrap();
        assert_eq!(fs.kind(Path::new("/d/e")).unwrap(), None);
        assert_eq!(fs.names(Path::new("/d")).unwrap(), ["l"]);
        fs.fail(Operation::RemoveDir, Fault::Refuse(Errno::IO));
        assert_eq!(errno(fs.remove_dir(Path::new("/d"))), Errno::IO);
        assert_eq!(fs.asked(Operation::RemoveDir).len(), 6);
    }

    #[test]
    fn a_directory_removed_and_never_synced_is_back_whole_after_a_crash() {
        let fs = Memory::new();
        fs.put(Path::new("/d/e/f"), b"x").unwrap();
        fs.remove_file(Path::new("/d/e/f")).unwrap();
        fs.remove_dir(Path::new("/d/e")).unwrap();
        fs.crash();
        assert_eq!(fs.kind(Path::new("/d/e")).unwrap(), Some(Kind::Directory));
        assert_eq!(fs.names(Path::new("/d")).unwrap(), ["e"]);
        assert_eq!(fs.read(Path::new("/d/e/f")).unwrap(), b"x");
        // Synced, the removal survives the crash.
        fs.remove_file(Path::new("/d/e/f")).unwrap();
        fs.remove_dir(Path::new("/d/e")).unwrap();
        fs.sync_directory(Path::new("/d")).unwrap();
        fs.crash();
        assert_eq!(fs.kind(Path::new("/d/e")).unwrap(), None);
        assert!(fs.names(Path::new("/d")).unwrap().is_empty());
        assert_eq!(errno(fs.create_dir(Path::new("/d/e/g"))), Errno::NOENT);
        fs.create_dir(Path::new("/d/e")).unwrap();
    }

    #[test]
    fn a_tree_is_removed_with_each_link_in_it_as_itself() {
        let fs = Memory::new();
        fs.put(Path::new("/t/a/b"), b"b").unwrap();
        fs.put(Path::new("/t/c"), b"c").unwrap();
        fs.put(Path::new("/keep/k"), b"k").unwrap();
        fs.symlink(Path::new("/keep"), Path::new("/t/a/link"))
            .unwrap();
        fs.symlink(Path::new("/keep"), Path::new("/l")).unwrap();
        // A link at the path is removed, not what it names.
        fs.remove_dir_all(Path::new("/l")).unwrap();
        assert_eq!(fs.kind(Path::new("/l")).unwrap(), None);
        assert_eq!(fs.read(Path::new("/keep/k")).unwrap(), b"k");
        // A file at the path is removed as itself.
        fs.remove_dir_all(Path::new("/t/c")).unwrap();
        assert_eq!(fs.names(Path::new("/t")).unwrap(), ["a"]);
        // A tree goes whole; a link inside it is removed as itself.
        fs.remove_dir_all(Path::new("/t")).unwrap();
        assert_eq!(fs.kind(Path::new("/t")).unwrap(), None);
        assert_eq!(fs.names(Path::new("/")).unwrap(), ["keep"]);
        assert_eq!(fs.read(Path::new("/keep/k")).unwrap(), b"k");
        assert_eq!(errno(fs.remove_dir_all(Path::new("/t"))), Errno::NOENT);
        assert_eq!(errno(fs.remove_dir_all(Path::new("/"))), Errno::BUSY);
        // Never synced, the removal is undone by a crash.
        fs.crash();
        assert_eq!(fs.read(Path::new("/t/a/b")).unwrap(), b"b");
        assert_eq!(fs.read(Path::new("/t/c")).unwrap(), b"c");
        assert_eq!(
            fs.read_link(Path::new("/t/a/link")).unwrap(),
            Path::new("/keep")
        );
        fs.fail(Operation::RemoveDirAll, Fault::Refuse(Errno::IO));
        assert_eq!(errno(fs.remove_dir_all(Path::new("/t"))), Errno::IO);
        assert_eq!(fs.read(Path::new("/t/a/b")).unwrap(), b"b");
        assert_eq!(fs.asked(Operation::RemoveDirAll).len(), 6);
    }

    #[test]
    fn a_resolution_follows_forty_links_and_refuses_the_next() {
        let fs = Memory::new();
        fs.put(Path::new("/target"), b"end").unwrap();
        fs.symlink(Path::new("/target"), Path::new("/l0")).unwrap();
        for link in 1..=MAX_LINKS {
            let previous = format!("/l{}", link - 1);
            fs.symlink(Path::new(&previous), Path::new(&format!("/l{link}")))
                .unwrap();
        }
        // `/l39` is 40 links from its file, `/l40` 41.
        assert_eq!(fs.read(Path::new("/l39")).unwrap(), b"end");
        assert_eq!(errno(fs.read(Path::new("/l40"))), Errno::LOOP);
        fs.symlink(Path::new("/itself"), Path::new("/itself"))
            .unwrap();
        assert_eq!(errno(fs.kind(Path::new("/itself"))), Errno::LOOP);
        assert_eq!(errno(fs.canonicalize(Path::new("/itself"))), Errno::LOOP);
        assert_eq!(errno(fs.read_dir(Path::new("/itself"))), Errno::LOOP);
        assert_eq!(errno(fs.open(Path::new("/itself/x"))), Errno::LOOP);
        // Named, not followed: the link answers.
        assert_eq!(
            fs.read_link(Path::new("/itself")).unwrap(),
            Path::new("/itself")
        );
    }

    #[test]
    fn a_directory_lists_its_names_and_anything_else_is_refused() {
        let fs = Memory::new();
        fs.put(Path::new("/d/b"), b"").unwrap();
        fs.put(Path::new("/d/a/x"), b"").unwrap();
        assert_eq!(fs.read_dir(Path::new("/d")).unwrap(), ["a", "b"]);
        assert_eq!(errno(fs.read_dir(Path::new("/d/b"))), Errno::NOTDIR);
        assert_eq!(errno(fs.read_dir(Path::new("/e"))), Errno::NOENT);
        fs.fail(Operation::ReadDir, Fault::Refuse(Errno::ACCESS));
        assert_eq!(errno(fs.read_dir(Path::new("/d"))), Errno::ACCESS);
        fs.fail(Operation::ReadLink, Fault::Refuse(Errno::ACCESS));
        assert_eq!(errno(fs.read_link(Path::new("/d"))), Errno::ACCESS);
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
        // A creation cuts a file there to empty and keeps its mode; a new
        // one takes the mode asked, less the umask.
        let mut created = fs.create(path, 0o600).unwrap();
        assert_eq!(fs.read(path).unwrap(), b"");
        created.write_all(b"abz").unwrap();
        assert_eq!(fs.metadata(path).unwrap().mode, 0o640);
        fs.create(Path::new("/h"), 0o666).unwrap();
        assert_eq!(fs.metadata(Path::new("/h")).unwrap().mode, 0o644);
        assert_eq!(errno(fs.create(Path::new("/"), 0o666)), Errno::ISDIR);
        assert_eq!(errno(fs.create(Path::new("/none/f"), 0o666)), Errno::NOENT);
        // Through a dangling link it makes the link's target and keeps the
        // link, a relative target taken from the link's directory.
        fs.create_dir(Path::new("/d")).unwrap();
        fs.symlink(Path::new("t"), Path::new("/d/relative"))
            .unwrap();
        fs.symlink(Path::new("/d/relative"), Path::new("/absolute"))
            .unwrap();
        fs.create(Path::new("/absolute"), 0o666)
            .unwrap()
            .write_all(b"through")
            .unwrap();
        assert_eq!(fs.read(Path::new("/d/t")).unwrap(), b"through");
        for link in ["/absolute", "/d/relative"] {
            assert_eq!(
                fs.symlink_metadata(Path::new(link)).unwrap().kind,
                Kind::Link
            );
        }
        // A copy takes the content and the mode, and replaces a file.
        fs.put(Path::new("/g"), b"old").unwrap();
        assert_eq!(fs.copy(path, Path::new("/g")).unwrap(), 3);
        assert_eq!(fs.read(Path::new("/g")).unwrap(), b"abz");
        assert_eq!(fs.metadata(Path::new("/g")).unwrap().mode, 0o640);
    }
}
