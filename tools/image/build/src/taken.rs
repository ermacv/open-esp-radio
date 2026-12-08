//! The image's taken-address fact (`taken.json`), assembled from the taken
//! sidecars of every unit the image's build compiles for its target
//! (`tools/image/compiler-facts`), with the functions none of them has a
//! body for read in the toolchain's archives ([`oer_tools_image_stack::archive`]).
//!
//! The fact is a stage's (the runtime's, the bootstrap's: each its own
//! ELF), and merges that stage's units' lists: a symbol read in any unit is
//! a body, generated where any unit generates it; a callee is bodiless only
//! where no unit read it; every other list is the union of the units'.
//! Each unit's coverage (checked, or missing with why) is kept.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use oer_tools_analysis_riscv_decode::Extensions;
use serde::Serialize;
use serde_json::Value;

use crate::Result;

/// The sidecar's schema this fact reads.
pub(crate) const SCHEMA: u64 = 2;

/// One unit of the build and its taken sidecar, or why it has none.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Unit {
    pub(crate) stage: String,
    pub(crate) package_id: String,
    pub(crate) target: String,
    pub(crate) features: Vec<String>,
    pub(crate) status: String,
    #[serde(skip)]
    pub(crate) facts: Option<Value>,
    pub(crate) error: Option<String>,
}

#[derive(Serialize)]
struct Read {
    symbol: String,
    generated: bool,
}

#[derive(Serialize)]
struct Bodiless {
    symbol: String,
    kind: String,
}

/// The image's facts, a stage each.
#[derive(Serialize)]
struct Image<'a> {
    schema: u32,
    stages: BTreeMap<&'a str, Fact<'a>>,
}

/// One stage's fact.
#[derive(Serialize)]
struct Fact<'a> {
    units: Vec<&'a Unit>,
    sysroot_crates: BTreeMap<String, PathBuf>,
    instances: Vec<Read>,
    edges: Vec<Value>,
    bodiless: Vec<Bodiless>,
    targets: Vec<Value>,
    calls: Vec<Value>,
    retypings: Vec<Value>,
    refusals: Vec<Value>,
    errors: Vec<String>,
    prebuilt: oer_tools_image_stack::archive::Prebuilt,
}

fn list<'a>(facts: &'a Value, name: &str) -> impl Iterator<Item = &'a Value> {
    facts[name].as_array().into_iter().flatten()
}

/// The sysroot crates the units name, each with its archive.
pub(crate) fn sysroot_crates<'a>(
    units: impl IntoIterator<Item = &'a Unit>,
) -> BTreeMap<String, PathBuf> {
    let mut crates = BTreeMap::new();
    for facts in units.into_iter().filter_map(|unit| unit.facts.as_ref()) {
        for entry in list(facts, "sysroot_crates") {
            if let (Some(name), Some(rlib)) = (entry["name"].as_str(), entry["rlib"].as_str()) {
                crates.insert(name.to_owned(), PathBuf::from(rlib));
            }
        }
    }
    crates
}

/// The facts of `units`, a stage each, whose sysroot crates' archives are
/// `archives` (`(crate, bytes)`), as JSON.
pub(crate) fn fact(
    units: &[Unit],
    archives: &[(String, Vec<u8>)],
    extensions: Extensions,
) -> Result<Vec<u8>> {
    let mut stages: BTreeMap<&str, Vec<&Unit>> = BTreeMap::new();
    for unit in units {
        stages.entry(unit.stage.as_str()).or_default().push(unit);
    }
    let mut image = Image {
        schema: 1,
        stages: BTreeMap::new(),
    };
    for (stage, units) in stages {
        image
            .stages
            .insert(stage, stage_fact(units, archives, extensions)?);
    }
    Ok(serde_json::to_vec(&image)?)
}

/// The fact of one stage's `units`.
fn stage_fact<'a>(
    units: Vec<&'a Unit>,
    archives: &[(String, Vec<u8>)],
    extensions: Extensions,
) -> Result<Fact<'a>> {
    let mut instances: BTreeMap<String, bool> = BTreeMap::new();
    let mut bodiless: BTreeMap<String, String> = BTreeMap::new();
    let mut sets: BTreeMap<&str, BTreeMap<String, Value>> = BTreeMap::new();
    let mut errors = BTreeSet::new();
    for facts in units.iter().filter_map(|unit| unit.facts.as_ref()) {
        for read in list(facts, "instances") {
            let Some(symbol) = read["symbol"].as_str() else {
                continue;
            };
            let generated = read["generated"] == "generated";
            *instances.entry(symbol.to_owned()).or_default() |= generated;
        }
        for callee in list(facts, "bodiless") {
            if let (Some(symbol), Some(kind)) = (callee["symbol"].as_str(), callee["kind"].as_str())
            {
                bodiless
                    .entry(symbol.to_owned())
                    .or_insert_with(|| kind.to_owned());
            }
        }
        for name in ["edges", "targets", "calls", "retypings", "refusals"] {
            let set = sets.entry(name).or_default();
            for entry in list(facts, name) {
                set.insert(serde_json::to_string(entry)?, entry.clone());
            }
        }
        let unit = facts["crate_name"].as_str().unwrap_or_default();
        for error in list(facts, "errors") {
            errors.insert(format!("{unit}: {}", error.as_str().unwrap_or_default()));
        }
    }
    // A callee some unit read has a body.
    bodiless.retain(|symbol, _| !instances.contains_key(symbol));
    let prebuilt = oer_tools_image_stack::archive::read(
        archives,
        &bodiless.keys().cloned().collect(),
        extensions,
    )?;
    let mut take = |name: &str| -> Vec<Value> {
        sets.remove(name)
            .map(|set| set.into_values().collect())
            .unwrap_or_default()
    };
    let fact = Fact {
        sysroot_crates: sysroot_crates(units.iter().copied()),
        edges: take("edges"),
        targets: take("targets"),
        calls: take("calls"),
        retypings: take("retypings"),
        refusals: take("refusals"),
        instances: instances
            .into_iter()
            .map(|(symbol, generated)| Read { symbol, generated })
            .collect(),
        bodiless: bodiless
            .into_iter()
            .map(|(symbol, kind)| Bodiless { symbol, kind })
            .collect(),
        errors: errors.into_iter().collect(),
        prebuilt,
        units,
    };
    Ok(fact)
}

/// Write the fact of `units` into `output` as `taken.json`, reading the
/// archives the units name: a thin line, held by no test (the fact is
/// tested as data by [`fact`]).
pub(crate) fn publish(units: &[Unit], output: &Path, rust_target: &str) -> Result<()> {
    let mut archives = Vec::new();
    for (name, rlib) in sysroot_crates(units) {
        archives.push((name, std::fs::read(&rlib)?));
    }
    let extensions = crate::target_features::target_set(rust_target)?;
    std::fs::write(
        output.join("taken.json"),
        fact(units, &archives, extensions)?,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests;
