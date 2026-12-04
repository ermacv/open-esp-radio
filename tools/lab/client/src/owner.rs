//! The owner a command's leases are charged to
//! (`oer_tools_lab_records::owner::Owner`).
//!
//! Every lease is charged to an owner, so an agent must use one name every
//! time. Each checkout registers its owner once (`cargo stand owner set
//! NAME`) in `owners.json` of the stand's state directory; nothing is
//! derived from directory names. [`OWNER_ENV`] overrides it for one command.
#![forbid(unsafe_code)]

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use oer_tools_lab_records::owner::Owner;
use oer_tools_os_durable::{FileSystem, Host, Kind, jsonl::Durability};
use oer_tools_os_process::lock::{FileLock, Mode, Moved, Released};
use serde::{Deserialize, Serialize};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// Names the owner of this command's requests, over the checkout's.
pub const OWNER_ENV: &str = "OER_STAND_OWNER";

/// No owner is registered for the checkout a lease was requested from.
#[derive(Debug)]
pub struct NoOwner(pub PathBuf);

impl std::fmt::Display for NoOwner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "no stand owner is registered for {}; register it once with \
             `cargo stand owner set NAME`, or set {OWNER_ENV}",
            self.0.display()
        )
    }
}

impl std::error::Error for NoOwner {}

#[derive(Default, Deserialize, Serialize)]
struct Registry {
    schema: u32,
    /// Checkout root → its owner.
    checkouts: BTreeMap<PathBuf, Owner>,
}

/// The registry of every checkout's owner, in a file system.
#[derive(Clone)]
pub struct Owners<'a> {
    fs: &'a dyn FileSystem,
    path: PathBuf,
}

impl std::fmt::Debug for Owners<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Owners")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl<'a> Owners<'a> {
    /// The registry in `path` of `fs`.
    pub fn at(fs: &'a dyn FileSystem, path: impl Into<PathBuf>) -> Self {
        Self {
            fs,
            path: path.into(),
        }
    }

    /// The stand's registry, `owners.json` in its state directory of `fs`.
    pub fn open(fs: &'a dyn FileSystem) -> Result<Self> {
        Ok(Self::at(
            fs,
            oer_tools_lab_model::paths::arbiter()?.join("owners.json"),
        ))
    }

    /// The registry; none when there is no file. One that does not parse
    /// (a write in progress, or one cut short) is refused with both
    /// remedies: a read during a write is run again, a cut file is removed.
    fn registry(&self) -> Result<Registry> {
        match self.fs.read(&self.path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|error| {
                format!(
                    "{} does not parse ({error}); if a `cargo stand owner set` is running, \
                     run again; otherwise remove it and register each checkout again with \
                     `cargo stand owner set NAME`",
                    self.path.display()
                )
                .into()
            }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Registry::default()),
            Err(error) => Err(error.into()),
        }
    }

    /// Register `owner` as the owner of the checkout at `checkout`. The
    /// registration stands once written; the release of the registry's lock
    /// answers beside it, for the caller to report. The lock is the host's.
    pub fn set(&self, checkout: &Path, owner: Owner) -> Result<Released> {
        let checkout = self.fs.canonicalize(checkout)?;
        if let Some(parent) = self.path.parent() {
            oer_tools_os_durable::create_directories(self.fs, parent, Durability::Cached)?;
        }
        let lock = FileLock::acquire(
            &self.path.with_extension("lock"),
            Mode::Exclusive,
            Moved::Variables(&oer_tools_lab_model::paths::ARBITER_VARIABLES),
        )?;
        self.register(checkout, owner)?;
        Ok(lock.release_beside())
    }

    /// Add `checkout`, canonical, and its `owner` to the registry, written
    /// plainly. The caller holds the registry's lock; a reader takes none,
    /// so one that reads while it writes may see a part, which does not
    /// parse and fails that read.
    fn register(&self, checkout: PathBuf, owner: Owner) -> Result<()> {
        let mut registry = self.registry()?;
        registry.schema = 1;
        registry.checkouts.insert(checkout, owner);
        oer_tools_os_durable::write(
            self.fs,
            &self.path,
            &serde_json::to_vec_pretty(&registry)?,
            oer_tools_os_durable::NEW_FILE_MODE,
        )
        .map_err(|error| format!("write {}: {error}", self.path.display()))?;
        Ok(())
    }

    /// The registered checkouts that are still directories. A checkout that
    /// cannot be looked at is an error, never gone.
    pub fn checkouts(&self) -> Result<Vec<PathBuf>> {
        let mut checkouts = Vec::new();
        for checkout in self.registry()?.checkouts.into_keys() {
            if self.fs.kind(&checkout)? == Some(Kind::Directory) {
                checkouts.push(checkout);
            }
        }
        Ok(checkouts)
    }

    /// The owner registered for the checkout containing `directory`, the
    /// innermost one when checkouts nest.
    pub fn of(&self, directory: &Path) -> Result<Option<Owner>> {
        let directory = self.fs.canonicalize(directory)?;
        Ok(self
            .registry()?
            .checkouts
            .into_iter()
            .filter(|(checkout, _)| directory.starts_with(checkout))
            .max_by_key(|(checkout, _)| checkout.components().count())
            .map(|(_, owner)| owner))
    }
}

/// The owner of a command run for the checkout at `root`: `explicit` (an
/// `--owner`), else [`OWNER_ENV`] (an enclosing lease's), else the owner
/// registered for the checkout, else that of the main checkout of a
/// worktree that registered none. Nothing is derived from directory names.
pub fn resolve(
    parent: oer_tools_os_process::Parent,
    explicit: Option<&str>,
    root: &Path,
) -> Result<Owner> {
    if let Some(owner) = explicit.map(str::to_owned).or_else(|| {
        std::env::var(OWNER_ENV)
            .ok()
            .filter(|owner| !owner.trim().is_empty())
    }) {
        return Ok(Owner::new(owner.trim())?);
    }
    let owners = Owners::open(&Host)?;
    if let Some(owner) = owners.of(root)? {
        return Ok(owner);
    }
    // A worktree added from a registered checkout acts for that checkout's
    // owner until it registers one of its own.
    if let Some(main) = main_checkout(parent, root)
        && main != root
        && let Some(owner) = owners.of(&main)?
    {
        return Ok(owner);
    }
    Err(NoOwner(root.to_owned()).into())
}

/// The main checkout of the worktree at `root`: the directory holding the
/// repository's common `.git`.
fn main_checkout(parent: oer_tools_os_process::Parent, root: &Path) -> Option<PathBuf> {
    let common = oer_tools_repository_checkout::git::text(
        parent,
        root,
        ["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .ok()?;
    checkout_of_common_dir(Path::new(&common))
}

/// The checkout whose `.git` directory is `common`.
fn checkout_of_common_dir(common: &Path) -> Option<PathBuf> {
    (common.file_name()? == ".git").then(|| common.parent().map(Path::to_owned))?
}

/// The owner registered for the checkout this process runs in.
pub fn of_current_checkout() -> Result<Owner> {
    let directory = std::env::current_dir()?;
    Ok(Owners::open(&Host)?
        .of(&directory)?
        .ok_or(NoOwner(directory))?)
}

/// The owner [`OWNER_ENV`] names, else the checkout's registered one.
pub fn from_environment() -> Result<Owner> {
    match std::env::var(OWNER_ENV)
        .ok()
        .filter(|owner| !owner.trim().is_empty())
    {
        Some(owner) => Ok(Owner::new(owner.trim())?),
        None => of_current_checkout(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_tools_os_durable::{Errno, Fault, Memory, Operation};

    /// The registry in `fs`, in its directory.
    fn registry(fs: &Memory) -> Owners<'_> {
        fs.create_dir(Path::new("/state")).unwrap();
        fs.create_dir(Path::new("/state/arbiter")).unwrap();
        Owners::at(fs, "/state/arbiter/owners.json")
    }

    #[test]
    fn a_registry_cut_short_is_refused_with_its_remedy_never_read_as_empty() {
        let fs = Memory::new();
        let owners = registry(&fs);
        owners
            .register(PathBuf::from("/src/a"), Owner::new("wifi").unwrap())
            .unwrap();
        fs.fail(
            Operation::Write,
            Fault::Short {
                written: 5,
                error: Errno::NOSPC,
            },
        );
        let error = owners
            .register(PathBuf::from("/src/b"), Owner::new("phy").unwrap())
            .unwrap_err()
            .to_string();
        assert!(
            error.starts_with("write /state/arbiter/owners.json: "),
            "{error}"
        );
        fs.heal();
        for refused in [
            owners.of(Path::new("/")).unwrap_err().to_string(),
            owners.checkouts().unwrap_err().to_string(),
            owners
                .register(PathBuf::from("/src/b"), Owner::new("phy").unwrap())
                .unwrap_err()
                .to_string(),
        ] {
            assert!(
                refused.starts_with("/state/arbiter/owners.json does not parse")
                    && refused.contains("if a `cargo stand owner set` is running, run again;")
                    && refused.ends_with("with `cargo stand owner set NAME`"),
                "{refused}"
            );
        }
        // Removed, the next registration writes it again.
        fs.remove_file(Path::new("/state/arbiter/owners.json"))
            .unwrap();
        owners
            .register(PathBuf::from("/src/b"), Owner::new("phy").unwrap())
            .unwrap();
        fs.put(Path::new("/src/b/file"), b"").unwrap();
        assert_eq!(
            owners.of(Path::new("/src/b")).unwrap(),
            Some(Owner::new("phy").unwrap())
        );
    }

    #[test]
    fn a_checkout_names_its_owner_for_every_directory_inside_it() {
        let fs = Memory::new();
        let owners = registry(&fs);
        let checkout = Path::new("/src/checkout");
        fs.put(&checkout.join("hil/host/file"), b"").unwrap();
        assert_eq!(owners.of(checkout).unwrap(), None);
        owners
            .register(
                fs.canonicalize(checkout).unwrap(),
                Owner::new("wifi").unwrap(),
            )
            .unwrap();
        assert_eq!(
            owners.of(&checkout.join("hil/host")).unwrap(),
            Some(Owner::new("wifi").unwrap())
        );
        // A directory named through `..` is the one it names.
        assert_eq!(
            owners
                .of(Path::new("/src/checkout/hil/../hil/host"))
                .unwrap(),
            Some(Owner::new("wifi").unwrap())
        );
        // And one that leaves the checkout through `..` is outside it.
        fs.put(Path::new("/src/other/file"), b"").unwrap();
        assert_eq!(
            owners.of(Path::new("/src/checkout/../other")).unwrap(),
            None
        );
        assert_eq!(owners.of(Path::new("/src")).unwrap(), None);
        assert_eq!(owners.checkouts().unwrap(), [checkout]);
    }

    #[test]
    fn the_innermost_registered_checkout_owns_a_directory() {
        let fs = Memory::new();
        let owners = registry(&fs);
        fs.put(Path::new("/src/outer/inner/file"), b"").unwrap();
        owners
            .register(PathBuf::from("/src/outer"), Owner::new("outer").unwrap())
            .unwrap();
        owners
            .register(
                PathBuf::from("/src/outer/inner"),
                Owner::new("inner").unwrap(),
            )
            .unwrap();
        assert_eq!(
            owners.of(Path::new("/src/outer/inner")).unwrap(),
            Some(Owner::new("inner").unwrap())
        );
        assert_eq!(
            owners.of(Path::new("/src/outer")).unwrap(),
            Some(Owner::new("outer").unwrap())
        );
    }

    #[test]
    fn a_registry_that_cannot_be_read_is_refused_and_a_gone_checkout_is_left_out() {
        let fs = Memory::new();
        let owners = registry(&fs);
        owners
            .register(PathBuf::from("/src/gone"), Owner::new("wifi").unwrap())
            .unwrap();
        assert!(owners.checkouts().unwrap().is_empty());
        fs.fail(Operation::Read, Fault::Refuse(Errno::ACCESS));
        let error = owners.checkouts().unwrap_err();
        let error = error.downcast_ref::<std::io::Error>().unwrap();
        assert_eq!(error.raw_os_error(), Some(Errno::ACCESS.raw_os_error()));
    }

    #[test]
    fn a_checkout_that_cannot_be_looked_at_is_refused_not_gone() {
        let fs = Memory::new();
        let owners = registry(&fs);
        fs.put(Path::new("/src/checkout/file"), b"").unwrap();
        owners
            .register(PathBuf::from("/src/checkout"), Owner::new("wifi").unwrap())
            .unwrap();
        fs.fail(Operation::Metadata, Fault::Refuse(Errno::ACCESS));
        let error = owners.checkouts().unwrap_err();
        let error = error.downcast_ref::<std::io::Error>().unwrap();
        assert_eq!(error.raw_os_error(), Some(Errno::ACCESS.raw_os_error()));
        fs.heal();
        assert_eq!(owners.checkouts().unwrap(), [Path::new("/src/checkout")]);
    }
}
