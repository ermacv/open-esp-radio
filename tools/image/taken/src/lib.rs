//! The format of the taken-address facts between the compiler wrapper
//! (`tools/image/compiler-facts`), which writes them, and the link's
//! assembler (`oer_tools_image_stack::taken`), which reads them: one
//! description of each crate's sidecar and of a link's list.
//!
//! The wrapper is built on the pinned compiler's `rustc-dev` and cannot be a
//! dependency of the link's analysis, so the format is this crate of its
//! own. A class stays text in the file (a signature, a method's path, a
//! trait object type: the compiler's own words for them); in the analysis it
//! is a [`Class`], compared as such.
//!
//! A class is what an indirect call may reach by the language's types:
//! - a function pointer's signature with its ABI, regions erased and
//!   `unsafe` dropped;
//! - a trait method, for a virtual call and a vtable's method entry;
//! - a trait object type, for a vtable's drop.

#![forbid(unsafe_code)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The sidecar's schema.
pub const SIDECAR_SCHEMA: u32 = 3;
/// The link list's schema.
pub const LIST_SCHEMA: u32 = 1;

/// The prefix of the target rustflag that names the facts driver.
///
/// The image build adds it to the rustflags of every crate it compiles for
/// the target, with the driver's identity, so that Cargo, which fingerprints
/// a unit's flags, compiles every crate again when the driver changes,
/// before a link reads facts another driver wrote. The driver removes it
/// before rustc reads the arguments.
const DRIVER_FLAG: &str = "--cfg=oer_compiler_facts_driver=";

/// The target rustflag naming the facts driver `identity`.
pub fn driver_flag(identity: &str) -> String {
    format!("{DRIVER_FLAG}\"{identity}\"")
}

/// Whether `argument` is a [`driver_flag`].
pub fn is_driver_flag(argument: &std::ffi::OsStr) -> bool {
    argument
        .to_str()
        .is_some_and(|argument| argument.starts_with(DRIVER_FLAG))
}

/// The sidecar of the crate whose output stem is `stem`
/// (`<out-dir>/<crate><extra-filename>`).
pub fn sidecar_path(stem: &Path) -> PathBuf {
    with_suffix(stem, ".taken.json")
}

/// The list of the link whose output is `output`.
pub fn list_path(output: &Path) -> PathBuf {
    with_suffix(output, ".taken-link.json")
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut path = path.as_os_str().to_owned();
    path.push(suffix);
    path.into()
}

/// What an indirect call of the class may reach.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Class {
    Pointer {
        signature: String,
    },
    Method {
        method: String,
    },
    Drop {
        object: String,
    },
    /// A function's address in a place whose type is no function pointer
    /// (an erased pointer): its class is not the place's.
    Erased {
        place: String,
    },
}

/// How a target's address is taken.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Form {
    /// A function item coerced to a function pointer.
    Reify,
    /// A non-capturing closure coerced to a function pointer.
    Closure,
    /// An entry of a vtable an unsizing or a constant makes.
    Vtable,
    /// A function's address inside a constant.
    Constant,
    /// A function's address inside a static's initializer.
    Static,
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct Target {
    pub symbol: String,
    pub form: Form,
    pub class: Class,
    /// The instance or the static that takes it.
    pub by: String,
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct Call {
    pub instance: String,
    pub class: Class,
}

/// A function pointer of one class given another class: whatever the first
/// class may reach, a call of the second may reach. The value is in general
/// a parameter, not a named function, so the record is an edge between the
/// two classes, which the consumer closes over.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct Retyping {
    pub instance: String,
    pub from: Class,
    pub to: Class,
}

/// A form that would make a function pointer from what holds none.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Forging {
    /// A cast to a pointer to a type holding a function pointer, from a
    /// pointer to a type that holds no function pointer at that place (the
    /// erasing direction is free), or from an integer.
    PointerCast,
    /// A transmute into a type holding a function pointer, from a type that
    /// holds no function pointer at that place.
    Transmute,
    /// A union whose fields hold function pointers of different classes.
    Union,
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct Refusal {
    pub instance: String,
    pub form: Forging,
    pub detail: String,
    pub span: String,
}

/// An instance whose body the collection read: one the crate generates,
/// or a callee with a body that it does not (rule 4: a body is read whether
/// it is generated or not).
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct Read {
    pub symbol: String,
    pub generated: Generation,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Generation {
    Generated,
    NotGenerated,
}

/// A direct call, or a drop's glue, from an instance read to its callee.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct Edge {
    pub caller: String,
    pub callee: String,
}

/// A callee the compiler has no body for, by what it is.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct Bodiless {
    pub symbol: String,
    pub kind: BodilessKind,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BodilessKind {
    /// A compiler-made body (drop glue, a shim).
    Shim,
    /// A foreign function: the linker's, the assembly's or the ROM's.
    Foreign,
    /// A variant's or a struct's constructor.
    Constructor,
    /// A function of another crate whose MIR its metadata does not carry.
    Item,
}

/// A crate the session loads from the toolchain's sysroot, by its archive.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct SysrootCrate {
    pub name: String,
    pub rlib: std::path::PathBuf,
}

/// One crate's collection.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Taken {
    pub crate_name: String,
    /// The prebuilt crates whose archives hold the bodiless functions.
    pub sysroot_crates: BTreeSet<SysrootCrate>,
    /// Every instance read, generated or not.
    pub instances: BTreeSet<Read>,
    pub edges: BTreeSet<Edge>,
    pub bodiless: BTreeSet<Bodiless>,
    pub targets: BTreeSet<Target>,
    pub calls: BTreeSet<Call>,
    pub retypings: BTreeSet<Retyping>,
    pub refusals: BTreeSet<Refusal>,
    pub errors: BTreeSet<String>,
}

/// A crate's taken sidecar: its collection, with what identifies the build
/// it was written for.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Sidecar {
    pub schema: u32,
    /// The crate's hash (SVH): the list of a link that holds the crate
    /// names the same, or the sidecar is not this archive's. `None` for a
    /// binary, whose list is written in its own session.
    pub crate_hash: Option<String>,
    pub metadata_hash: String,
    pub driver_id: String,
    #[serde(flatten)]
    pub taken: Taken,
}

/// One crate of a link.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Linked {
    pub name: String,
    /// The hash the crate's sidecar must name: `None` for the link's own
    /// crate, whose sidecar the list's session wrote before the list.
    pub hash: Option<String>,
    pub source: Source,
}

/// Where a linked crate's facts are read.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Source {
    /// A crate of the build: its sidecar, beside its archive.
    Sidecar { path: PathBuf },
    /// A crate of the toolchain: its archive, read for the functions no
    /// sidecar has a body for.
    Archive { path: PathBuf },
}

/// The crates a link holds: its own crate first.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct List {
    pub schema: u32,
    pub driver_id: String,
    pub crates: Vec<Linked>,
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod driver_flag_tests {
    use super::{driver_flag, is_driver_flag};
    use std::ffi::OsStr;

    #[test]
    fn the_driver_flag_is_its_own_and_no_other_cfg() {
        assert!(is_driver_flag(OsStr::new(&driver_flag("0123"))));
        assert_eq!(
            driver_flag("0123"),
            "--cfg=oer_compiler_facts_driver=\"0123\""
        );
        for other in ["--cfg=feature=\"x\"", "--cfg", "oer_compiler_facts_driver"] {
            assert!(!is_driver_flag(OsStr::new(other)), "{other}");
        }
    }
}
