//! A link's taken-address fact: the taken sidecars of every crate the link
//! holds (`tools/image/compiler-facts`, read by the format's types,
//! `oer_tools_image_taken`), merged, with the functions none of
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
pub use oer_tools_image_taken::{
    Bodiless, BodilessKind, Call, Class, Edge, Forging, Form, Generation, LIST_SCHEMA, Read,
    Refusal, Retyping, SIDECAR_SCHEMA, Target, list_path,
};
use oer_tools_image_taken::{Linked, List, Sidecar, Source};
use serde::{Deserialize, Serialize};

use crate::archive::{self, Prebuilt};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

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

/// The schema of an image's `taken.json`.
pub const IMAGE_SCHEMA: u32 = 2;

/// One link of an image's build: its stage, its binary and its fact.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Link {
    pub stage: String,
    pub binary: String,
    pub fact: Fact,
}

/// An image's `taken.json`: the fact of each link its build made.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Links {
    pub schema: u32,
    pub links: Vec<Link>,
}

impl Links {
    /// The fact of the link of `stage` whose binary is `binary`, or of the
    /// stage's one link where `binary` is `None`.
    ///
    /// # Errors
    ///
    /// The file is of another schema, or no link (or more than one, without
    /// a binary named) answers.
    pub fn fact(&self, stage: &str, binary: Option<&str>) -> Result<&Fact> {
        if self.schema != IMAGE_SCHEMA {
            return Err(format!(
                "taken.json of schema {} where {IMAGE_SCHEMA} is read",
                self.schema
            )
            .into());
        }
        find(&self.links, stage, binary)
    }
}

/// The fact of the link of `stage` among `links` whose binary is `binary`,
/// or of the stage's one link where `binary` is `None`.
///
/// # Errors
///
/// No link, or more than one, answers.
pub fn find<'a>(links: &'a [Link], stage: &str, binary: Option<&str>) -> Result<&'a Fact> {
    let mut found = links
        .iter()
        .filter(|link| link.stage == stage && binary.is_none_or(|binary| link.binary == binary));
    match (found.next(), found.next()) {
        (Some(link), None) => Ok(&link.fact),
        (None, _) => Err(format!("no link of the {stage} stage has its taken fact").into()),
        (Some(_), Some(_)) => Err(format!("several links of the {stage} stage").into()),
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
    listed: &Linked,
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
        match &listed.source {
            Source::Sidecar { path } => match sidecar(files, listed, path, &parsed.driver_id) {
                Ok(read) => {
                    units.push(Unit {
                        name: listed.name.clone(),
                        file: path.clone(),
                        coverage: Coverage::Checked,
                    });
                    sidecars.push(read);
                }
                Err(why) => units.push(missing(&listed.name, path, why)),
            },
            Source::Archive { path } => match files.read(path) {
                Ok(bytes) => {
                    units.push(Unit {
                        name: listed.name.clone(),
                        file: path.clone(),
                        coverage: Coverage::Checked,
                    });
                    archives.push((listed.name.clone(), bytes));
                }
                Err(error) => units.push(missing(&listed.name, path, error)),
            },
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
        for read in &sidecar.taken.instances {
            let generated = instances
                .entry(read.symbol.clone())
                .or_insert(Generation::NotGenerated);
            if read.generated == Generation::Generated {
                *generated = Generation::Generated;
            }
        }
        for callee in &sidecar.taken.bodiless {
            bodiless.entry(callee.symbol.clone()).or_insert(callee.kind);
        }
        edges.extend(sidecar.taken.edges.iter().cloned());
        targets.extend(sidecar.taken.targets.iter().cloned());
        calls.extend(sidecar.taken.calls.iter().cloned());
        retypings.extend(sidecar.taken.retypings.iter().cloned());
        refusals.extend(sidecar.taken.refusals.iter().cloned());
        for error in &sidecar.taken.errors {
            errors.insert(format!("{}: {error}", sidecar.taken.crate_name));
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
