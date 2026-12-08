//! A link's taken-address fact: the taken sidecars of every crate the link
//! holds (`tools/image/compiler-facts`), merged, with the functions none of
//! them has a body for read in the toolchain's archives ([`crate::archive`]).
//!
//! Compiler facts are an input of the link. The wrapper writes, beside the
//! output of a crate that links, the list of the crates that link holds
//! ([`list_path`]): its own crate first, each crate it loads from the build
//! with its sidecar and the crate hash that sidecar must name, and each
//! crate of the toolchain with its archive. [`assemble`] is the one
//! assembler: the link's analysis calls it with the list beside its output,
//! the image pipeline with the same list for its report.
//!
//! A crate whose sidecar is missing, unreadable, of another schema or
//! driver, or names another hash than the list (written for another build
//! of the crate) is a unit [`Coverage::Missing`] named with why: its facts
//! are not in the fact, which the analysis answers as a hole naming it. A
//! list that is missing or unreadable is one such unit, the list itself.
//!
//! The merge: a symbol read in any unit is a body, generated where any unit
//! generates it; a callee is bodiless only where no unit read it; every
//! other list is the union of the units'.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use oer_tools_analysis_riscv_decode::Extensions;
use serde::{Deserialize, Serialize};

use crate::archive::{self, Prebuilt};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// The sidecar's schema this assembler reads.
pub const SIDECAR_SCHEMA: u32 = 3;
/// The list's schema this assembler reads.
pub const LIST_SCHEMA: u32 = 1;

/// What code built for the bare-metal RV32 `rust_target` may hold, by the
/// letters of its name (`riscv32imafc` holds `rv32imafc`), as the decoder
/// decodes them: the set of the toolchain's prebuilt archives.
pub fn target_set(rust_target: &str) -> Result<Extensions> {
    let letters = rust_target
        .strip_prefix("riscv32")
        .and_then(|rest| rest.strip_suffix("-unknown-none-elf"))
        .ok_or_else(|| format!("`{rust_target}` is no bare-metal RV32 target"))?;
    let isa = format!("rv32{letters}");
    match oer_tools_analysis_riscv_decode::FileSet::read(Some(&isa))
        .map_err(|error| format!("the letters of `{rust_target}`: {error:?}"))?
    {
        oer_tools_analysis_riscv_decode::FileSet::Declared(declared) => Ok(declared.set),
        oer_tools_analysis_riscv_decode::FileSet::Undeclared => {
            Err(format!("`{rust_target}` declares no set").into())
        }
    }
}

/// The list of the link whose output is `output`.
pub fn list_path(output: &Path) -> PathBuf {
    let mut path = output.as_os_str().to_owned();
    path.push(".taken-link.json");
    path.into()
}

/// What an indirect call of the class may reach, by the language's types.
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
    /// A function's address in a place whose type is no function pointer.
    Erased {
        place: String,
    },
}

/// How a target's address is taken.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Form {
    Reify,
    Closure,
    Vtable,
    Constant,
    Static,
}

/// A function whose address is taken, with its class.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct Target {
    pub symbol: String,
    pub form: Form,
    pub class: Class,
    pub by: String,
}

/// An indirect call an instance makes, with its class.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct Call {
    pub instance: String,
    pub class: Class,
}

/// A function pointer of one class given another class.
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
    PointerCast,
    Transmute,
    Union,
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct Refusal {
    pub instance: String,
    pub form: Forging,
    pub detail: String,
    pub span: String,
}

/// A direct call, or a drop's glue, from an instance read to its callee.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct Edge {
    pub caller: String,
    pub callee: String,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BodilessKind {
    Shim,
    Foreign,
    Constructor,
    Item,
}

/// A callee no unit has a body for, by what it is.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct Bodiless {
    pub symbol: String,
    pub kind: BodilessKind,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Generation {
    Generated,
    NotGenerated,
}

/// A body some unit read: generated where any unit generates it.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct Read {
    pub symbol: String,
    pub generated: Generation,
}

/// A crate's taken sidecar, as the wrapper writes it.
#[derive(Deserialize)]
struct Sidecar {
    schema: u32,
    crate_hash: Option<String>,
    driver_id: String,
    crate_name: String,
    instances: Vec<Read>,
    edges: Vec<Edge>,
    bodiless: Vec<Bodiless>,
    targets: Vec<Target>,
    calls: Vec<Call>,
    retypings: Vec<Retyping>,
    refusals: Vec<Refusal>,
    errors: Vec<String>,
}

/// One crate of a link, as its list names it.
#[derive(Deserialize)]
struct Listed {
    name: String,
    /// The hash its sidecar must name: none for the link's own crate,
    /// whose sidecar the list's session wrote.
    hash: Option<String>,
    sidecar: Option<PathBuf>,
    archive: Option<PathBuf>,
}

#[derive(Deserialize)]
struct List {
    schema: u32,
    driver_id: String,
    crates: Vec<Listed>,
}

/// Whether a unit's facts are in the fact.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "kebab-case")]
pub enum Coverage {
    Checked,
    /// Not in the fact: every indirect site the fact would class is a hole
    /// naming the unit.
    Missing {
        why: String,
    },
}

/// A unit of the link: a crate's sidecar, a toolchain archive, or the list.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Unit {
    pub name: String,
    pub file: PathBuf,
    #[serde(flatten)]
    pub coverage: Coverage,
}

/// A link's taken-address fact.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Fact {
    pub units: Vec<Unit>,
    pub instances: Vec<Read>,
    pub edges: Vec<Edge>,
    pub bodiless: Vec<Bodiless>,
    pub targets: Vec<Target>,
    pub calls: Vec<Call>,
    pub retypings: Vec<Retyping>,
    pub refusals: Vec<Refusal>,
    /// The units' inspection errors, each with its crate.
    pub errors: Vec<String>,
    pub prebuilt: Prebuilt,
}

impl Fact {
    /// The units whose facts are not in the fact.
    pub fn missing(&self) -> impl Iterator<Item = &Unit> {
        self.units
            .iter()
            .filter(|unit| matches!(unit.coverage, Coverage::Missing { .. }))
    }
}

/// The files the assembler reads: the list, the sidecars and the archives.
pub trait Files {
    fn read(&self, path: &Path) -> std::io::Result<Vec<u8>>;
}

/// The host's files: a thin line, held by no test.
pub struct Host;

impl Files for Host {
    fn read(&self, path: &Path) -> std::io::Result<Vec<u8>> {
        std::fs::read(path)
    }
}

fn missing(name: &str, file: &Path, why: impl ToString) -> Unit {
    Unit {
        name: name.to_owned(),
        file: file.to_owned(),
        coverage: Coverage::Missing {
            why: why.to_string(),
        },
    }
}

/// The sidecar `file` of the crate `listed`, from the list of `driver_id`.
fn sidecar(
    files: &impl Files,
    listed: &Listed,
    file: &Path,
    driver_id: &str,
) -> std::result::Result<Sidecar, String> {
    let bytes = files.read(file).map_err(|error| error.to_string())?;
    let sidecar: Sidecar = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
    if sidecar.schema != SIDECAR_SCHEMA {
        return Err(format!(
            "schema {} where {SIDECAR_SCHEMA} is read",
            sidecar.schema
        ));
    }
    if sidecar.driver_id != driver_id {
        return Err("written by another driver".into());
    }
    if let Some(hash) = &listed.hash
        && sidecar.crate_hash.as_ref() != Some(hash)
    {
        return Err(format!(
            "names the crate hash {:?} where its link holds {hash}",
            sidecar.crate_hash
        ));
    }
    Ok(sidecar)
}

/// The fact of the link whose list is `list`, read through `files`, with
/// the archives read for `extensions`.
pub fn assemble(list: &Path, files: &impl Files, extensions: Extensions) -> Result<Fact> {
    let parsed = files
        .read(list)
        .map_err(|error| error.to_string())
        .and_then(|bytes| serde_json::from_slice::<List>(&bytes).map_err(|error| error.to_string()))
        .and_then(|parsed| {
            if parsed.schema == LIST_SCHEMA {
                Ok(parsed)
            } else {
                Err(format!(
                    "schema {} where {LIST_SCHEMA} is read",
                    parsed.schema
                ))
            }
        });
    let parsed = match parsed {
        Ok(parsed) => parsed,
        Err(why) => {
            return Ok(Fact {
                units: Vec::from([missing("the link's list", list, why)]),
                ..Fact::default()
            });
        }
    };
    let mut units = Vec::new();
    let mut sidecars = Vec::new();
    let mut archives = Vec::new();
    for listed in &parsed.crates {
        match (&listed.sidecar, &listed.archive) {
            (Some(file), None) => match sidecar(files, listed, file, &parsed.driver_id) {
                Ok(read) => {
                    units.push(Unit {
                        name: listed.name.clone(),
                        file: file.clone(),
                        coverage: Coverage::Checked,
                    });
                    sidecars.push(read);
                }
                Err(why) => units.push(missing(&listed.name, file, why)),
            },
            (None, Some(file)) => match files.read(file) {
                Ok(bytes) => {
                    units.push(Unit {
                        name: listed.name.clone(),
                        file: file.clone(),
                        coverage: Coverage::Checked,
                    });
                    archives.push((listed.name.clone(), bytes));
                }
                Err(error) => units.push(missing(&listed.name, file, error)),
            },
            _ => units.push(missing(
                &listed.name,
                list,
                "listed with neither one sidecar nor one archive",
            )),
        }
    }
    merge(units, &sidecars, &archives, extensions)
}

/// The fact of the units' `sidecars`, whose toolchain archives are
/// `archives` (`(crate, bytes)`).
fn merge(
    units: Vec<Unit>,
    sidecars: &[Sidecar],
    archives: &[(String, Vec<u8>)],
    extensions: Extensions,
) -> Result<Fact> {
    let mut instances: BTreeMap<String, Generation> = BTreeMap::new();
    let mut bodiless: BTreeMap<String, BodilessKind> = BTreeMap::new();
    let mut edges = BTreeSet::new();
    let mut targets = BTreeSet::new();
    let mut calls = BTreeSet::new();
    let mut retypings = BTreeSet::new();
    let mut refusals = BTreeSet::new();
    let mut errors = BTreeSet::new();
    for sidecar in sidecars {
        for read in &sidecar.instances {
            let generated = instances
                .entry(read.symbol.clone())
                .or_insert(Generation::NotGenerated);
            if read.generated == Generation::Generated {
                *generated = Generation::Generated;
            }
        }
        for callee in &sidecar.bodiless {
            bodiless.entry(callee.symbol.clone()).or_insert(callee.kind);
        }
        edges.extend(sidecar.edges.iter().cloned());
        targets.extend(sidecar.targets.iter().cloned());
        calls.extend(sidecar.calls.iter().cloned());
        retypings.extend(sidecar.retypings.iter().cloned());
        refusals.extend(sidecar.refusals.iter().cloned());
        for error in &sidecar.errors {
            errors.insert(format!("{}: {error}", sidecar.crate_name));
        }
    }
    // A callee some unit read has a body.
    bodiless.retain(|symbol, _| !instances.contains_key(symbol));
    let prebuilt = archive::read(archives, &bodiless.keys().cloned().collect(), extensions)?;
    Ok(Fact {
        units,
        instances: instances
            .into_iter()
            .map(|(symbol, generated)| Read { symbol, generated })
            .collect(),
        edges: edges.into_iter().collect(),
        bodiless: bodiless
            .into_iter()
            .map(|(symbol, kind)| Bodiless { symbol, kind })
            .collect(),
        targets: targets.into_iter().collect(),
        calls: calls.into_iter().collect(),
        retypings: retypings.into_iter().collect(),
        refusals: refusals.into_iter().collect(),
        errors: errors.into_iter().collect(),
        prebuilt,
    })
}

#[cfg(test)]
mod tests;
