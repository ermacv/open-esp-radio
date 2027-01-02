//! What a runner says of a program's path: a line of JSON that tells what there is, and behind it
//! the stretches of code that ran, two words each, the least octet first.
//!
//! ```text
//! {"path":2,"elf":"<sha-256>","cache":{…},"functions":[["a::b",120],…],"cases":[{"name":"…","frames":32,"goes":[3,…]}],"left-out":[…]}\n
//! <function, the top bit the other hart><where it begins, by halfwords; its end above it> …
//! ```

use serde::{Deserialize, Serialize};

use crate::cache::Geometry;

/// The form's version: whoever changes what is said, or how, raises it.
pub const VERSION: u32 = 2;

/// What ran for the frames of a role.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Path {
    /// The digest of the program that was run ([`digest`]).
    pub elf: String,
    /// The cache of the code of each hart of the chip that it was run for.
    pub cache: Geometry,
    pub functions: Vec<Function>,
    pub cases: Vec<Case>,
    /// What of the path did not run.
    pub left_out: Vec<LeftOut>,
}

/// A case of the path that the image whose numbers the program has has no room for.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct LeftOut {
    pub case: String,
    /// What it asks for, and what there is.
    pub why: String,
    /// The smaller one that ran in its place; none where the way has nothing that the image has room for.
    pub instead: Option<String>,
}

/// A function of the path.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Function {
    /// Its path without types. Two of one name are two instances of a generic one.
    pub name: String,
    pub octets: u32,
}

/// A case: the same again and again.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Case {
    pub name: String,
    /// The frames of a go.
    pub frames: u32,
    /// What ran in each, in its order.
    pub goes: Vec<Vec<Run>>,
}

/// A stretch of code that ran from its first octet to its last without a jump.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Run {
    /// By its place among the [`Path::functions`].
    pub function: usize,
    /// In octets from where the function begins: the first, and the one behind the last.
    pub begins: u32,
    pub ends: u32,
    pub hart: Hart,
}

/// Whose turn it is, where the work of an image is parted between two harts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Hart {
    /// The one with the radio's level.
    Radio,
    /// The other, which has the network.
    Other,
}

/// Why a path is not written or not read.
#[derive(Debug, Eq, PartialEq, thiserror::Error)]
pub enum Refusal {
    #[error("the path has no head: {0}")]
    Head(String),
    #[error(
        "the path is of the form {found}, and this reads the form {VERSION}: runner and pipeline are of two revisions"
    )]
    Version { found: u32 },
    #[error("the path is of another program: of {found}, and {given} was given to be run")]
    Elf { found: String, given: String },
    #[error("the path's cache is none: {0:?}")]
    Cache(Geometry),
    #[error("the path has {found} octets of stretches, and its head tells of {told}")]
    Length { found: usize, told: usize },
    #[error(
        "the case {case}: a stretch of the function {function} from {begins} to {ends} is none of its code"
    )]
    Run {
        case: String,
        function: usize,
        begins: u32,
        ends: u32,
    },
    #[error("the path has no case")]
    NoCase,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Head {
    path: u32,
    elf: String,
    cache: Geometry,
    functions: Vec<(String, u32)>,
    cases: Vec<HeadCase>,
    left_out: Vec<LeftOut>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct HeadCase {
    name: String,
    frames: u32,
    /// The stretches of each go.
    goes: Vec<usize>,
}

/// What is read of a head before its form is known.
#[derive(Deserialize)]
struct Version {
    path: u32,
}

/// The bit of a stretch's first word that says [`Hart::Other`].
const OTHER: u32 = 1 << 31;
/// The octets of a stretch: two words.
const RUN: usize = 8;

/// The digest by which a program is known, of its octets.
pub fn digest(elf: &[u8]) -> String {
    oer_host_os_files::sha256_bytes(elf)
}

impl Geometry {
    /// Whether there is such a cache.
    const fn is_one(&self) -> bool {
        self.line.is_power_of_two()
            && self.sets.is_power_of_two()
            && self.ways != 0
            && self.ahead_from <= self.line
    }
}

impl Path {
    /// What is wrong with `run` of `case`, if anything.
    fn refuses(&self, case: &str, run: &Run) -> Result<(), Refusal> {
        let octets = self.functions.get(run.function).map(|of| of.octets);
        let even = |at: u32| at.is_multiple_of(2);
        let inside = octets.is_some_and(|octets| run.begins < run.ends && run.ends <= octets);
        // A word holds where it ends, by halfwords, in its upper half.
        let fits = u16::try_from(run.ends / 2).is_ok() && run.function < OTHER as usize;
        if inside && fits && even(run.begins) && even(run.ends) {
            return Ok(());
        }
        Err(Refusal::Run {
            case: case.to_owned(),
            function: run.function,
            begins: run.begins,
            ends: run.ends,
        })
    }

    fn check(&self) -> Result<(), Refusal> {
        if !self.cache.is_one() {
            return Err(Refusal::Cache(self.cache));
        }
        if self.cases.is_empty() {
            return Err(Refusal::NoCase);
        }
        for case in &self.cases {
            for run in case.goes.iter().flatten() {
                self.refuses(&case.name, run)?;
            }
        }
        Ok(())
    }

    /// It as its octets.
    ///
    /// # Errors
    ///
    /// It has no case, its cache is none, or a stretch lies outside its function.
    pub fn write(&self) -> Result<Vec<u8>, Refusal> {
        self.check()?;
        let head = Head {
            path: VERSION,
            elf: self.elf.clone(),
            cache: self.cache,
            functions: self
                .functions
                .iter()
                .map(|of| (of.name.clone(), of.octets))
                .collect(),
            cases: self
                .cases
                .iter()
                .map(|case| HeadCase {
                    name: case.name.clone(),
                    frames: case.frames,
                    goes: case.goes.iter().map(Vec::len).collect(),
                })
                .collect(),
            left_out: self.left_out.clone(),
        };
        let mut octets =
            serde_json::to_vec(&head).map_err(|error| Refusal::Head(error.to_string()))?;
        octets.push(b'\n');
        for run in self
            .cases
            .iter()
            .flat_map(|case| case.goes.iter().flatten())
        {
            let hart = match run.hart {
                Hart::Radio => 0,
                Hart::Other => OTHER,
            };
            let function = u32::try_from(run.function).unwrap_or(0) | hart;
            let code = ((run.ends / 2) << 16) | (run.begins / 2);
            octets.extend(function.to_le_bytes());
            octets.extend(code.to_le_bytes());
        }
        Ok(octets)
    }

    /// The path that `octets` say, of the program whose [`digest`] is `given`.
    ///
    /// # Errors
    ///
    /// They are of another form or of another program, are cut or have something behind them, or say what cannot be.
    pub fn read(octets: &[u8], given: &str) -> Result<Self, Refusal> {
        let end = octets
            .iter()
            .position(|octet| *octet == b'\n')
            .ok_or_else(|| Refusal::Head("no line of it is whole".into()))?;
        let (head, rest) = octets.split_at_checked(end).unwrap_or((octets, &[]));
        let runs = rest.get(1..).unwrap_or(&[]);
        let of = |error: serde_json::Error| Refusal::Head(error.to_string());
        let version: Version = serde_json::from_slice(head).map_err(of)?;
        if version.path != VERSION {
            return Err(Refusal::Version {
                found: version.path,
            });
        }
        let head: Head = serde_json::from_slice(head).map_err(of)?;
        if head.elf != given {
            return Err(Refusal::Elf {
                found: head.elf,
                given: given.to_owned(),
            });
        }
        let told = head
            .cases
            .iter()
            .flat_map(|case| &case.goes)
            .fold(0_usize, |sum, runs| sum.saturating_add(*runs))
            .saturating_mul(RUN);
        if told != runs.len() {
            return Err(Refusal::Length {
                found: runs.len(),
                told,
            });
        }
        let (runs, _) = runs.as_chunks::<RUN>();
        let mut runs = runs.iter().map(|run| {
            let [a, b, c, d, e, f, g, h] = *run;
            let function = u32::from_le_bytes([a, b, c, d]);
            Run {
                function: usize::try_from(function & !OTHER).unwrap_or(usize::MAX),
                begins: u32::from(u16::from_le_bytes([e, f])).saturating_mul(2),
                ends: u32::from(u16::from_le_bytes([g, h])).saturating_mul(2),
                hart: if function & OTHER == 0 {
                    Hart::Radio
                } else {
                    Hart::Other
                },
            }
        });
        let path = Self {
            elf: head.elf,
            cache: head.cache,
            functions: head
                .functions
                .into_iter()
                .map(|(name, octets)| Function { name, octets })
                .collect(),
            cases: head
                .cases
                .into_iter()
                .map(|case| Case {
                    name: case.name,
                    frames: case.frames,
                    goes: case
                        .goes
                        .into_iter()
                        .map(|length| runs.by_ref().take(length).collect())
                        .collect(),
                })
                .collect(),
            left_out: head.left_out,
        };
        path.check()?;
        Ok(path)
    }
}

#[cfg(test)]
mod tests;
