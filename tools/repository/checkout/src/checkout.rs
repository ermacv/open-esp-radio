//! The checkout of this repository a tool acts on.
//!
//! Every repository tool is built from a checkout: its packages are path
//! dependencies of each other, so this crate's own directory lies in the same
//! checkout as the binary that links it. [`Checkout::discover`] is that
//! checkout, refusing to act on another one the tool was started in.

use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};

use oer_tools_os_durable::{FileSystem, Host, Kind};
use oer_tools_os_process::{Program, Result};

/// This package's directory, relative to the repository root: the marker of
/// a checkout of this repository.
const PACKAGE: &str = "tools/repository/checkout";

/// The checkout selected by a host command line.
#[cfg(feature = "clap")]
#[derive(Clone, Debug, Default, clap::Args)]
pub struct CheckoutArgs {
    /// Act on this checkout instead of the one this executable was built from.
    #[arg(long, global = true, value_name = "PATH")]
    pub root: Option<PathBuf>,
}

#[cfg(feature = "clap")]
impl CheckoutArgs {
    /// Resolve the explicit checkout or discover the executable's checkout.
    pub fn checkout(&self, tool: &str) -> Result<Checkout> {
        match &self.root {
            Some(root) => Checkout::new(root),
            None => Checkout::discover(tool),
        }
    }
}

/// A checkout of this repository.
#[derive(Clone, Debug)]
pub struct Checkout {
    /// The checkout's top directory, canonical.
    pub root: PathBuf,
}

impl Checkout {
    /// The checkout at `root`, which must hold the repository manifest.
    pub fn new(root: impl AsRef<Path>) -> Result<Self> {
        Self::in_files(&Host, root.as_ref())
    }

    /// The checkout at `root` in `fs`.
    fn in_files(fs: &dyn FileSystem, root: &Path) -> Result<Self> {
        let root = fs.canonicalize(root)?;
        if !is_file(fs, &root.join("Cargo.toml")) {
            return Err(format!("repository manifest missing: {}", root.display()).into());
        }
        Ok(Self { root })
    }

    /// The checkout this binary was built from. A target directory shared by
    /// two checkouts can leave one checkout's binary in the other; running it
    /// from inside a different checkout is refused instead of silently acting
    /// on the tree it was built from. `tool` names the tool in that error.
    pub fn discover(tool: &str) -> Result<Self> {
        let built = built_root();
        if let Some(invoked) = std::env::current_dir()
            .ok()
            .and_then(|directory| checkout_of(&directory))
            && invoked != built
        {
            return Err(format!(
                "this {tool} was built from {} but runs in {}; rebuild it there or pass --root",
                built.display(),
                invoked.display()
            )
            .into());
        }
        Self::new(built)
    }

    /// `program` started in the checkout's top directory.
    pub fn command(&self, program: impl AsRef<OsStr>) -> Program {
        let mut command = Program::new(program);
        command.current_dir(&self.root);
        command
    }
}

/// The top directory of the checkout this binary was built from:
/// canonical while it exists, else as the compiler saw it.
pub fn built_root() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    root.canonicalize().unwrap_or(root)
}

/// The top directory of the checkout of this repository containing
/// `directory`: the nearest ancestor that holds this package.
pub fn checkout_of(directory: &Path) -> Option<PathBuf> {
    checkout_in(&Host, directory)
}

/// [`checkout_of`] in `fs`.
fn checkout_in(fs: &dyn FileSystem, directory: &Path) -> Option<PathBuf> {
    directory
        .ancestors()
        .find(|candidate| is_file(fs, &candidate.join(PACKAGE).join("Cargo.toml")))
        .and_then(|candidate| fs.canonicalize(candidate).ok())
}

/// Whether `path` is a file in `fs`, through a link: what `Path::is_file` says.
fn is_file(fs: &dyn FileSystem, path: &Path) -> bool {
    matches!(fs.kind(path), Ok(Some(Kind::File)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_marker_is_this_package() {
        assert!(env!("CARGO_MANIFEST_DIR").ends_with(PACKAGE));
    }

    /// A checkout in memory at `/work/checkout`: its manifest and this
    /// package's.
    fn tree() -> oer_tools_os_durable::Memory {
        let fs = oer_tools_os_durable::Memory::new();
        let root = Path::new("/work/checkout");
        fs.put(&root.join("Cargo.toml"), b"").unwrap();
        fs.put(&root.join(PACKAGE).join("Cargo.toml"), b"").unwrap();
        fs.create_dir(&root.join("hil")).unwrap();
        fs.create_dir(&root.join("hil/host")).unwrap();
        fs
    }

    #[test]
    fn a_checkout_holds_the_repository_manifest_and_is_found_from_its_subdirectories() {
        let fs = tree();
        let root = Path::new("/work/checkout");
        let checkout = Checkout::in_files(&fs, root).unwrap();
        assert_eq!(checkout.root, root);
        for directory in [
            root.to_path_buf(),
            root.join("hil/host"),
            root.join(PACKAGE),
        ] {
            assert_eq!(checkout_in(&fs, &directory).as_deref(), Some(root));
        }
    }

    #[test]
    fn a_checkout_is_found_through_a_link_as_its_canonical_directory() {
        let fs = tree();
        fs.symlink(Path::new("/work/checkout"), Path::new("/home/linked"))
            .unwrap();
        let found = checkout_in(&fs, Path::new("/home/linked/hil/host")).unwrap();
        assert_eq!(found, Path::new("/work/checkout"));
        assert_eq!(Checkout::in_files(&fs, &found).unwrap().root, found);
        assert_eq!(
            Checkout::in_files(&fs, Path::new("/home/linked"))
                .unwrap()
                .root,
            found
        );
    }

    #[test]
    fn a_directory_outside_any_checkout_has_none() {
        let fs = tree();
        fs.create_dir(Path::new("/elsewhere")).unwrap();
        assert_eq!(checkout_in(&fs, Path::new("/elsewhere")), None);
        assert!(Checkout::in_files(&fs, Path::new("/elsewhere")).is_err());
        // A manifest alone is not a checkout of this repository.
        fs.put(Path::new("/other/Cargo.toml"), b"").unwrap();
        assert_eq!(checkout_in(&fs, Path::new("/other")), None);
        assert!(Checkout::in_files(&fs, Path::new("/missing")).is_err());
    }

    #[test]
    fn a_nested_checkout_is_found_from_its_subdirectories() {
        let fs = tree();
        let nested = Path::new("/work/checkout/target/worktrees/nested");
        fs.put(&nested.join(PACKAGE).join("Cargo.toml"), b"")
            .unwrap();
        fs.put(&nested.join("Cargo.toml"), b"").unwrap();
        fs.create_dir(&nested.join("hil")).unwrap();
        fs.create_dir(&nested.join("hil/host")).unwrap();
        let found = checkout_in(&fs, &nested.join("hil/host")).unwrap();
        assert_eq!(found, nested);
        assert_eq!(Checkout::in_files(&fs, &found).unwrap().root, found);
    }
}

#[cfg(all(test, feature = "clap"))]
mod cli_tests {
    use super::*;
    use clap::{CommandFactory as _, Parser as _};

    #[derive(clap::Parser)]
    struct Cli {
        #[command(flatten)]
        checkout: CheckoutArgs,
        #[command(subcommand)]
        command: Command,
    }
    #[derive(clap::Subcommand)]
    enum Command {
        Queue,
    }

    #[test]
    fn the_checkout_is_a_single_global_argument() {
        Cli::command().debug_assert();
        for words in [
            vec!["tool", "--root", "/c", "queue"],
            vec!["tool", "queue", "--root=/c"],
        ] {
            let cli = Cli::try_parse_from(words).unwrap();
            assert_eq!(cli.checkout.root, Some(PathBuf::from("/c")));
        }
        assert!(Cli::try_parse_from(["tool", "--root"]).is_err());
    }
}
