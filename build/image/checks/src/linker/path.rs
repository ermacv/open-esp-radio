//! The path of an image's role in its second link: which of the image's functions run for a
//! frame, by what the role's runner told of its program (`oer_build_image_path::form`), and the
//! two lists of them that the link takes.
//!
//! The first link says what the functions are called and what is inlined in them. A function of
//! the path that the image does not show is every day's work of the compiler, and is told. Where
//! so much is not shown that the lists are another program's, the link is refused.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use oer_analysis_elf::dwarf::{self, DebugSections};
use oer_analysis_elf::{Executable, SymbolKind};
use oer_analysis_profile::names::path as named;
use oer_build_image_path::choice::{self, Harts};
use oer_build_image_path::form;
use oer_build_image_path::names::{self, Candidate, Found};
use oer_build_image_path::record::{self, OfCase, Placed, Record};
use oer_host_os_files::inputs::Inputs;
use serde::{Deserialize, Serialize};

use super::strict::{InputSection, Placement};
use crate::Result;

/// The path that an image asks for.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Asked {
    /// What the role's runner wrote.
    pub file: PathBuf,
    /// The digest of the program that it was given.
    pub elf: String,
    /// The octets of the SRAM that the path may have.
    pub sram: u32,
}

/// The least of what runs in a case, in tenths of a percent, that has a place in an image where it has the case's part of the
/// role. An image may leave out a part, TCP for one, and shows the others whole. Where no case reaches it the program that was run and
/// the image have grown apart, and the image would silently be as if it had asked for nothing.
///
/// The images of today show 98.8 % and more of a case that they have, and 84.5 % of one without its TCP.
pub const LEAST: u64 = 900;

/// What the link takes of the path.
pub(super) struct Lists {
    pub(super) sram: Vec<String>,
    pub(super) order: Vec<String>,
    pub(super) record: Record,
}

/// The octets of the functions in the SRAM as the last link `elf` has them, in `record`, whose were those of the first. A call
/// out of the SRAM is longer than one within the code: what was chosen by the first link may take a little more than was asked.
pub(super) fn final_sizes(record: &mut Record, symbols: &[String], elf: &[u8]) -> Result<()> {
    let elf = Executable::read(elf)?;
    for (placed, symbol) in record.sram.iter_mut().zip(symbols) {
        let there = elf.symbol(symbol).ok_or_else(|| {
            format!("the last link has no {symbol}, which the path has in the SRAM")
        })?;
        placed.octets = there.size;
    }
    Ok(())
}

/// A function of the image as the first link has it.
struct There {
    symbol: String,
    begins: u32,
    octets: u32,
    /// It lies in the SRAM in the second link as it is, for it must run without the cache.
    strict: bool,
}

impl There {
    fn ends(&self) -> u64 {
        u64::from(self.begins).saturating_add(self.octets.into())
    }
}

/// The image's functions that nobody gave a place: each lies in the input section that the compiler makes of its symbol.
fn there(elf: &Executable<'_>, placement: &Placement, code: &[InputSection]) -> Result<Vec<There>> {
    let strict: BTreeSet<&str> = placement
        .functions
        .iter()
        .map(|function| function.section.as_str())
        .collect();
    let own: BTreeMap<String, bool> = code
        .iter()
        .filter_map(|section| {
            let symbol = section.name.strip_prefix(".text.")?;
            let is_strict = strict.contains(section.name.as_str());
            section
                .defines(symbol)
                .then(|| (symbol.to_owned(), is_strict))
        })
        .collect();
    let mut there = Vec::new();
    for symbol in elf.symbols() {
        if symbol.kind != SymbolKind::Text || symbol.size == 0 {
            continue;
        }
        if let Some(strict) = own.get(symbol.name) {
            there.push(There {
                symbol: symbol.name.to_owned(),
                begins: u32::try_from(symbol.address)?,
                octets: u32::try_from(symbol.size)?,
                strict: *strict,
            });
        }
    }
    there.sort_by_key(|function| function.begins);
    Ok(there)
}

/// By the name of each function that is inlined the function of `there` that has the most of it, of those in `wanted`.
fn holders(
    elf: &[u8],
    there: &[There],
    wanted: &BTreeSet<&str>,
) -> Result<BTreeMap<String, usize>> {
    let mut held: BTreeMap<String, BTreeMap<usize, u64>> = BTreeMap::new();
    if !wanted.is_empty() {
        let sections = DebugSections::load(Executable::read(elf)?.contents())?;
        let mut names: BTreeMap<String, String> = BTreeMap::new();
        for code in dwarf::code(&sections.dwarf()?)? {
            let name = names
                .entry(code.function)
                .or_insert_with_key(|name| named(name));
            if !wanted.contains(name.as_str()) {
                continue;
            }
            // Those of `there` that the stretch lies in: one, but for a stretch that the linker's padding parts.
            let first = there.partition_point(|of| of.ends() <= code.begins);
            for (at, of) in there.iter().enumerate().skip(first) {
                let begins = code.begins.max(of.begins.into());
                let ends = code.ends.min(of.ends());
                if ends <= begins {
                    break;
                }
                let octets = held.entry(name.clone()).or_default().entry(at).or_default();
                *octets = octets.saturating_add(ends.saturating_sub(begins));
            }
        }
    }
    let most = |by: BTreeMap<usize, u64>| {
        // Of two that hold as much the first.
        let most = by
            .into_iter()
            .max_by_key(|(at, octets)| (*octets, core::cmp::Reverse(*at)));
        most.map(|(at, _)| at)
    };
    Ok(held
        .into_iter()
        .filter_map(|(name, by)| Some((name, most(by)?)))
        .collect())
}

/// The lists of the path that `asked` names, for an image on so many `harts` whose first link is `elf`.
///
/// # Errors
///
/// The path is not read, is of another program, or of no case of it [`LEAST`] has a place in the image.
pub(super) fn lists(
    fs: &dyn oer_host_os_files::FileSystem,
    asked: &Asked,
    harts: usize,
    elf: &Path,
    placement: &Placement,
    code: &[InputSection],
    inputs: &mut Inputs,
) -> Result<Lists> {
    let told = inputs.read(fs, &asked.file)?;
    let path = form::Path::read(&told, &asked.elf)
        .map_err(|error| format!("{}: {error}", asked.file.display()))?;
    let bytes = fs.read(elf)?;
    let there = there(&Executable::read(&bytes)?, placement, code)?;
    let candidates: Vec<Candidate> = there
        .iter()
        .map(|function| Candidate {
            name: named(&oer_analysis_elf::demangle(&function.symbol)),
            octets: function.octets,
        })
        .collect();
    let run = choice::first_run(&path);
    let shown: BTreeSet<&str> = candidates.iter().map(|of| of.name.as_str()).collect();
    let wanted: BTreeSet<&str> = run
        .iter()
        .filter_map(|function| path.functions.get(*function))
        .map(|function| function.name.as_str())
        .filter(|name| !shown.contains(name))
        .collect();
    let holders = holders(&bytes, &there, &wanted)?;
    let found = names::find(&path.functions, &candidates, |name| {
        holders.get(name).copied()
    });
    chosen(asked, &path, harts, &there, &candidates, &found, &run)
}

/// The lists and the record of what was `found`.
fn chosen(
    asked: &Asked,
    path: &form::Path,
    harts: usize,
    there: &[There],
    candidates: &[Candidate],
    found: &[Found],
    run: &[usize],
) -> Result<Lists> {
    let of = |function: usize| found.get(function).unwrap_or(&Found::Nothing);
    let is_strict = |at: usize| there.get(at).is_some_and(|function| function.strict);
    let harts = if harts > 1 { Harts::Two } else { Harts::One };
    let choice = choice::choose(path, harts, asked.sram, |function| match of(function) {
        Found::One(at) if !is_strict(*at) => candidates.get(*at).map(|one| one.octets),
        _ => None,
    });
    let ran = record::ran(path, &path.cases);
    let of_case = |case: &form::Case| {
        let ran = record::ran(path, std::slice::from_ref(case));
        let mut of_case = OfCase {
            case: case.name.clone(),
            ran: 0,
            placed: 0,
        };
        for function in run {
            let octets = ran.get(*function).copied().unwrap_or(0);
            of_case.ran = of_case.ran.saturating_add(octets);
            if *of(*function) != Found::Nothing {
                of_case.placed = of_case.placed.saturating_add(octets);
            }
        }
        of_case
    };
    let mut record = Record {
        functions: run.len(),
        by_name: 0,
        of_several: 0,
        held: 0,
        strict: 0,
        ran: 0,
        placed: 0,
        cases: path.cases.iter().map(of_case).collect(),
        sram: Vec::new(),
        in_order: 0,
        in_order_octets: 0,
        missing: Vec::new(),
        left_out: path.left_out.clone(),
    };
    for function in run {
        let octets = ran.get(*function).copied().unwrap_or(0);
        record.ran = record.ran.saturating_add(octets);
        let count = match of(*function) {
            Found::One(at) if is_strict(*at) => &mut record.strict,
            Found::One(_) => &mut record.by_name,
            Found::Several(_) => &mut record.of_several,
            Found::Holder(_) => &mut record.held,
            Found::Nothing => {
                let name = path.functions.get(*function).map(|of| of.name.clone());
                record.missing.push(Placed {
                    function: name.unwrap_or_default(),
                    octets,
                });
                continue;
            }
        };
        *count = count.saturating_add(1);
        record.placed = record.placed.saturating_add(octets);
    }
    record
        .missing
        .sort_by(|a, b| (b.octets, &a.function).cmp(&(a.octets, &b.function)));
    // One function of the image may stand for several of the path.
    let mut listed = BTreeSet::new();
    let mut symbols = |functions: &[usize]| {
        let all = functions.iter().flat_map(|function| match of(*function) {
            Found::One(at) | Found::Holder(at) => vec![*at],
            Found::Several(all) => all.clone(),
            Found::Nothing => Vec::new(),
        });
        all.filter(|at| !is_strict(*at) && listed.insert(*at))
            .collect::<Vec<usize>>()
    };
    let (sram, order) = (symbols(&choice.sram), symbols(&choice.order));
    let placed = |at: &usize| {
        Some(Placed {
            function: candidates.get(*at)?.name.clone(),
            octets: candidates.get(*at)?.octets.into(),
        })
    };
    record.sram = sram.iter().filter_map(placed).collect();
    record.in_order = order.len();
    record.in_order_octets = order
        .iter()
        .filter_map(placed)
        .fold(0, |sum, of| sum.saturating_add(of.octets));
    if record.cases.iter().all(|case| case.share() < LEAST) {
        let most: Vec<String> = record
            .missing
            .iter()
            .take(5)
            .map(|of| format!("{} ({} octets)", of.function, of.octets))
            .collect();
        let best = record.cases.iter().max_by_key(|case| case.share());
        let best = best.map_or_else(
            || "it has room for no case".to_owned(),
            |case| {
                format!(
                    "the most is {}.{} % of \"{}\"",
                    case.share() / 10,
                    case.share() % 10,
                    case.case
                )
            },
        );
        return Err(format!(
            "of no case of the image's role {}.{} % of what runs has a place in the image; {best}: the program that was \
             run and the image have grown apart. The largest that the image does not show: {}",
            LEAST / 10,
            LEAST % 10,
            most.join(", ")
        )
        .into());
    }
    let symbol = |at: &usize| there.get(*at).map(|function| function.symbol.clone());
    Ok(Lists {
        sram: sram.iter().filter_map(symbol).collect(),
        order: order.iter().filter_map(symbol).collect(),
        record,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_build_image_path::cache::Geometry;
    use oer_build_image_path::form::{Case, Function, Hart, Run};

    /// A path whose functions have `octets` and run whole one after the other, three times, through a cache of two lines.
    fn path(octets: &[u32]) -> form::Path {
        let runs = octets.iter().enumerate().map(|(function, octets)| Run {
            function,
            begins: 0,
            ends: *octets,
            hart: Hart::Radio,
        });
        let go: Vec<_> = runs.collect();
        form::Path {
            elf: String::new(),
            cache: Geometry {
                line: 64,
                sets: 1,
                ways: 2,
                ahead_from: 64,
            },
            functions: octets
                .iter()
                .enumerate()
                .map(|(at, octets)| Function {
                    name: format!("f{at}"),
                    octets: *octets,
                })
                .collect(),
            cases: vec![Case {
                name: "a case".into(),
                frames: 1,
                goes: vec![go; 3],
            }],
            left_out: Vec::new(),
        }
    }

    /// An image with the functions `s0`, `s1`, … of 64 octets each, of which those of `strict` are in the SRAM already.
    fn image(count: u32, strict: &[u32]) -> (Vec<There>, Vec<Candidate>) {
        let there = (0..count).map(|at| There {
            symbol: format!("s{at}"),
            begins: at * 64,
            octets: 64,
            strict: strict.contains(&at),
        });
        let candidates = (0..count).map(|at| Candidate {
            name: format!("f{at}"),
            octets: 64,
        });
        (there.collect(), candidates.collect())
    }

    fn lists_of(octets: &[u32], sram: u32, strict: &[u32], found: &[Found]) -> Result<Lists> {
        lists_by(&path(octets), sram, strict, found)
    }

    fn lists_by(path: &form::Path, sram: u32, strict: &[u32], found: &[Found]) -> Result<Lists> {
        let asked = Asked {
            file: PathBuf::new(),
            elf: String::new(),
            sram,
        };
        let (there, candidates) = image(8, strict);
        let run = choice::first_run(path);
        chosen(&asked, path, 1, &there, &candidates, found, &run)
    }

    /// Only what the image has once may go into the SRAM; all that share a name or hold a function are of the order, each
    /// once; and strict code is listed nowhere, for it has its place.
    #[test]
    fn a_list_has_each_function_once_and_none_that_has_a_place() {
        let found = [
            Found::One(0),
            Found::Several(vec![1, 2]),
            Found::Holder(3),
            Found::One(3),
            Found::One(4),
        ];
        let lists = lists_of(&[64; 5], 0, &[4], &found).unwrap();
        assert!(lists.sram.is_empty());
        assert_eq!(lists.order, ["s0", "s1", "s2", "s3"]);
        let record = &lists.record;
        let counts = [
            record.by_name,
            record.of_several,
            record.held,
            record.strict,
        ];
        assert_eq!((counts, record.share()), ([2, 1, 1, 1], 1_000));
        let lists = lists_of(&[64; 5], 1_000, &[4], &found).unwrap();
        assert!(
            lists
                .sram
                .iter()
                .all(|symbol| symbol == "s0" || symbol == "s3")
        );
        assert!(!lists.sram.is_empty());
        assert!(
            lists
                .sram
                .iter()
                .all(|symbol| !lists.order.contains(symbol))
        );
    }

    /// A case that runs only the functions `of` of `path`.
    fn of_these(path: &mut form::Path, of: &[usize]) {
        let mut case = path.cases[0].clone();
        for go in &mut case.goes {
            go.retain(|run| of.contains(&run.function));
        }
        path.cases.push(case);
    }

    /// Refused is an image that shows no case by nine tenths, with the largest that is missing. One that leaves out a part
    /// of its role shows the other whole.
    #[test]
    fn an_image_that_has_grown_apart_from_its_role_is_refused_and_a_part_of_it_is_not() {
        let found = [Found::One(0), Found::Nothing];
        let lists = lists_of(&[900, 100], 0, &[], &found).unwrap();
        assert_eq!((lists.record.share(), lists.record.missing.len()), (900, 1));
        let refusal = |lists: Result<Lists>| lists.err().unwrap().to_string();
        let error = refusal(lists_of(&[890, 110], 0, &[], &found));
        assert!(
            error.contains("89.0 % of \"a case\"") && error.contains("f1 (110 octets)"),
            "{error}"
        );
        // Half of the role is not there at all: of the whole 50 %, and of the case that the image has all.
        let mut parts = path(&[500, 500]);
        of_these(&mut parts, &[0]);
        let lists = lists_by(&parts, 0, &[], &found).unwrap();
        let shares: Vec<_> = lists.record.cases.iter().map(|case| case.share()).collect();
        assert_eq!((lists.record.share(), shares), (500, vec![500, 1_000]));
        // No case had room.
        parts.cases.clear();
        assert!(refusal(lists_by(&parts, 0, &[], &found)).contains("room for no case"));
    }
}
