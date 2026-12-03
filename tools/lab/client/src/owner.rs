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
    fs,
    path::{Path, PathBuf},
};

use oer_tools_lab_records::owner::Owner;
use oer_tools_os_process::lock::{FileLock, Mode, Moved, Released};
use serde::{Deserialize, Serialize};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// Names the owner of this command's requests, over the checkout's.
pub const OWNER_ENV: &str = "OER_STAND_OWNER";
/// Owner of the explicitly admitted child operation.
pub const OWNER_KEY: &str = "stand.owner";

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

/// The registry of every checkout's owner.
#[derive(Clone, Debug)]
pub struct Owners {
    path: PathBuf,
}

impl Owners {
    /// The registry in `path`: a test's own.
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// The stand's registry, `owners.json` in its state directory.
    pub fn open() -> Result<Self> {
        Ok(Self::at(
            oer_tools_lab_model::paths::arbiter()?.join("owners.json"),
        ))
    }

    fn registry(&self) -> Result<Registry> {
        match fs::read(&self.path) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Registry::default()),
            Err(error) => Err(error.into()),
        }
    }

    /// Register `owner` as the owner of the checkout at `checkout`. The
    /// registration stands once written; the release of the registry's lock
    /// answers beside it, for the caller to report.
    pub fn set(&self, checkout: &Path, owner: Owner) -> Result<Released> {
        let checkout = checkout.canonicalize()?;
        if let Some(parent) = self.path.parent() {
            oer_tools_os_durable::create_directories(parent)?;
        }
        let lock = FileLock::acquire(
            &self.path.with_extension("lock"),
            Mode::Exclusive,
            Moved::Variables(&oer_tools_lab_model::paths::ARBITER_VARIABLES),
        )?;
        let mut registry = self.registry()?;
        registry.schema = 1;
        registry.checkouts.insert(checkout, owner);
        oer_tools_os_durable::atomic_write(&self.path, &serde_json::to_vec_pretty(&registry)?)
            .map_err(|error| match error {
                // Not replaced, or replaced and not known to be durable: either
                // fails this call.
                error @ (oer_tools_os_durable::ReplaceError::NotReplaced(_)
                | oer_tools_os_durable::ReplaceError::NotKnownDurable(_)) => {
                    Box::<dyn std::error::Error + Send + Sync>::from(error)
                }
            })?;
        Ok(lock.release_beside())
    }

    /// The registered checkouts that still exist.
    pub fn checkouts(&self) -> Result<Vec<PathBuf>> {
        Ok(self
            .registry()?
            .checkouts
            .into_keys()
            .filter(|checkout| checkout.is_dir())
            .collect())
    }

    /// The owner registered for the checkout containing `directory`, the
    /// innermost one when checkouts nest.
    pub fn of(&self, directory: &Path) -> Result<Option<Owner>> {
        let directory = directory.canonicalize()?;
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
    let context = oer_tools_os_process::Context::current()?;
    if let Some(owner) = explicit
        .map(str::to_owned)
        .or_else(|| context.get(OWNER_KEY).map(str::to_owned))
        .or_else(|| {
            std::env::var(OWNER_ENV)
                .ok()
                .filter(|owner| !owner.trim().is_empty())
        })
    {
        return Ok(Owner::new(owner.trim())?);
    }
    let owners = Owners::open()?;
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
    Ok(Owners::open()?.of(&directory)?.ok_or(NoOwner(directory))?)
}

/// The owner [`OWNER_ENV`] names, else the checkout's registered one.
pub fn from_environment() -> Result<Owner> {
    if let Some(owner) = oer_tools_os_process::Context::current()?.get(OWNER_KEY) {
        return Ok(Owner::new(owner)?);
    }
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

    #[test]
    fn a_checkout_names_its_owner_for_every_directory_inside_it() {
        let directory = tempfile::tempdir().unwrap();
        let owners = Owners::at(directory.path().join("arbiter/owners.json"));
        let checkout = directory.path().join("checkout");
        fs::create_dir_all(checkout.join("hil/host")).unwrap();
        assert_eq!(owners.of(&checkout).unwrap(), None);
        let released = owners.set(&checkout, Owner::new("wifi").unwrap()).unwrap();
        assert!(matches!(released, Released::Unlocked));
        assert_eq!(
            owners.of(&checkout.join("hil/host")).unwrap(),
            Some(Owner::new("wifi").unwrap())
        );
        assert_eq!(owners.of(directory.path()).unwrap(), None);
    }
}
