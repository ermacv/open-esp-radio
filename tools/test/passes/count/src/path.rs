//! `cargo passes path`: what runs for the frames of a program's role, in the image pipeline's form
//! (`oer_build_image_path::form`), for a program that is there already.
//!
//! An image pipeline starts this command for a program that it has built. The counter builds by that pipeline for its own
//! reports, so here it builds nothing and starts nothing: [`run`] is given no right to start a program
//! (`oer_host_os_process::Parent`), and nothing that it calls can have one.

use std::path::{Path, PathBuf};

use oer_analysis_profile::names::path as named;
use oer_analysis_riscv_execute::{Attempt, Watch};
use oer_build_image_path::cache::{self, Geometry, Through};
use oer_build_image_path::form::{self, Case, Function, Hart, Run};
use oer_ip_espressif_cache_block::{L1_ICACHE_BYTES, L1_ICACHE_WAYS, LINE_BYTES};

use crate::checkout::{Asked, Read, Ready, with_words};
use crate::chip::Chip;
use crate::image::{self, At, Image};
use crate::names::{Writer, writer};
use crate::run::{self, LeftOut, Listens, Seen};
use crate::{Result, build, programs, spread};

/// The cache of the code of each hart of the ESP32-S31, by its block's facts. Of a set the line that came first goes, and the
/// next line is there where a stretch ends in the last eight octets of one.
///
/// SOURCE: `HW_S31_CODE_CACHE_FILLS_20261230` (`ip/espressif/cache/facts/sources.toml`).
const CACHE: Geometry = Geometry {
    line: LINE_BYTES,
    sets: const {
        let of_a_way = L1_ICACHE_WAYS * LINE_BYTES;
        if !L1_ICACHE_BYTES.is_multiple_of(of_a_way) {
            panic!("the cache is made of whole sets");
        }
        L1_ICACHE_BYTES / of_a_way
    },
    ways: L1_ICACHE_WAYS,
    ahead_from: 56,
};

/// The goes of a case that are told, the last ones: the first of them fills the cache, and the others are alike.
const GOES: usize = 3;

#[derive(clap::Args)]
pub(crate) struct Cli {
    /// The program, built.
    #[arg(long, value_name = "FILE")]
    elf: PathBuf,
    /// The manifest of its package, whose table `package.metadata.passes` tells of it.
    #[arg(long, value_name = "CARGO_TOML")]
    manifest: PathBuf,
    /// Its name there.
    #[arg(long, value_name = "NAME")]
    program: String,
    /// The file that the path is written to.
    #[arg(long, value_name = "FILE")]
    to: PathBuf,
}

/// Who listens for the path: it keeps the stretches of each go.
struct Traced<'a> {
    image: &'a Image,
    /// By the place of a function among the image's that among the path's; none of one that is not of the path.
    of: &'a [Option<usize>],
    /// The function that ran last: its place among the path's, and its addresses.
    here: Option<usize>,
    begins: u32,
    ends: u32,
    counts: bool,
    hart: Hart,
    goes: Vec<Vec<Run>>,
    go: Vec<Run>,
}

impl Watch for Traced<'_> {
    fn runs(&mut self, pc: At, length: u32) {
        let pc = pc.get();
        if !self.counts {
            return;
        }
        if pc < self.begins || pc >= self.ends {
            let function = self.image.function(pc);
            let found = function.and_then(|at| self.image.functions.get(at));
            (self.begins, self.ends) = found.map_or((0, 0), |of| {
                (of.begins, of.begins.saturating_add(of.octets))
            });
            self.here = function.and_then(|at| self.of.get(at).copied().flatten());
        }
        let Some(function) = self.here else {
            return;
        };
        let begins = pc.saturating_sub(self.begins);
        let ends = begins.saturating_add(length);
        match self.go.last_mut() {
            Some(last)
                if last.function == function && last.ends == begins && last.hart == self.hart =>
            {
                last.ends = ends;
            }
            _ => self.go.push(Run {
                function,
                begins,
                ends,
                hart: self.hart,
            }),
        }
    }

    fn touches(&mut self, _: Attempt, _: At, _: u32) {}
}

impl Listens for Traced<'_> {
    fn marked(&mut self, mark: u32, _: Option<&Chip<'_>>) -> Result<()> {
        match mark {
            run::BEGINS => self.counts = true,
            run::OTHERS => self.hart = Hart::Other,
            run::FIRSTS => self.hart = Hart::Radio,
            // An event of the words.
            3..=5 | 8.. => {}
            _ => {
                self.counts = false;
                self.goes.push(core::mem::take(&mut self.go));
            }
        }
        Ok(())
    }

    fn stands(&self) -> String {
        let of = self.here.and(self.image.function_at(self.begins));
        of.map_or_else(|| "outside the path".into(), |of| of.name.clone())
    }
}

/// The functions of `image` that an image has in its ordinary code: of what stands `around` the cases in the program none,
/// and none that lies in a section of its own, which its author gave a place.
fn of_the_path(image: &Image, around: &[String]) -> (Vec<Function>, Vec<Option<usize>>) {
    let mut functions = Vec::new();
    let of = image.functions.iter().map(|function| {
        let name = named(&function.name);
        if !image.is_ordinary(function.begins) || writer(&name, around) == Writer::Around {
            return None;
        }
        functions.push(Function {
            name,
            octets: function.octets,
        });
        functions.len().checked_sub(1)
    });
    let of = of.collect();
    (functions, of)
}

/// The cases of the way of `case` that differ by fewer frames alone, the most first: of an image that has no room for the
/// case the largest that it has room for stands in its place.
fn smaller_of<'i>(cases: &'i [image::Case], case: &image::Case) -> Vec<&'i image::Case> {
    let of = |case: &image::Case| {
        let point = case.point.as_ref()?;
        let (frames, others) = point.at.split_last()?;
        Some((point.way.clone(), others.to_vec(), frames.1))
    };
    let Some((way, others, frames)) = of(case) else {
        return Vec::new();
    };
    let mut smaller: Vec<_> = cases
        .iter()
        .filter_map(|case| {
            let (its_way, its_others, its_frames) = of(case)?;
            let alike = its_way == way && its_others == others;
            (alike && its_frames < frames).then_some((its_frames, case))
        })
        .collect();
    smaller.sort_by_key(|(frames, _)| core::cmp::Reverse(*frames));
    smaller.into_iter().map(|(_, case)| case).collect()
}

/// The path of `program`, whose octets are `elf`, by the cases that `names` has.
fn told(program: &Ready, elf: &[u8], names: &[String]) -> Result<form::Path> {
    let image = &program.image;
    let cases = names.iter().map(|name| {
        let case = image.cases.iter().find(|case| case.name == *name);
        case.ok_or_else(|| {
            let there: Vec<_> = image.cases.iter().map(|case| case.name.as_str()).collect();
            format!(
                "the program has no case \"{name}\"; it has {}",
                there.join("; ")
            )
        })
    });
    let cases = cases.collect::<core::result::Result<Vec<_>, _>>()?;
    let (functions, of) = of_the_path(image, &program.around);
    let ran = spread::spread(&cases, spread::cores(), |case| {
        let mut why = None;
        for case in core::iter::once(*case).chain(smaller_of(&image.cases, case)) {
            let mut traced = Traced {
                image,
                of: &of,
                here: None,
                begins: 0,
                ends: 0,
                counts: false,
                hart: Hart::Radio,
                goes: Vec::new(),
                go: Vec::new(),
            };
            let seen = Seen::default();
            match run::run(image, case, program.misaligned, &seen, &mut traced) {
                Ok(()) => {
                    let first = traced.goes.len().saturating_sub(GOES);
                    let ran = Case {
                        name: case.name.clone(),
                        frames: case.together,
                        goes: traced.goes.split_off(first),
                    };
                    return Ok((Some(ran), why));
                }
                Err(error) if error.is::<LeftOut>() => {
                    // Why the case itself has no room, and not each smaller one.
                    if why.is_none() {
                        why = Some(error.to_string());
                    }
                }
                Err(error) => return Err(format!("{}: {error}", case.name)),
            }
        }
        Ok((None, why))
    })?;
    let mut path = form::Path {
        elf: form::digest(elf),
        cache: CACHE,
        functions,
        cases: Vec::new(),
        left_out: Vec::new(),
    };
    for (asked, ran) in cases.iter().zip(ran) {
        let (case, why) = ran?;
        path.left_out.extend(why.map(|why| form::LeftOut {
            case: asked.name.clone(),
            why,
            instead: case.as_ref().map(|case| case.name.clone()),
        }));
        path.cases.extend(case);
    }
    Ok(path)
}

/// What is said of `path` to who reads the command: of each case how much runs, and how many lines of the cache a frame fills
/// with every function where the program has it.
fn says(path: &form::Path, at: impl Fn(usize) -> Option<u32>) -> String {
    let mut says = String::new();
    for case in &path.cases {
        let lines = |through| {
            let filled = cache::of(path.cache, case, through, &at, |_| {});
            let hundredths = filled.of_a_frame().unwrap_or(0);
            format!("{}.{:02}", hundredths / 100, hundredths % 100)
        };
        let mut functions: Vec<_> = case.goes.iter().flatten().map(|run| run.function).collect();
        functions.sort_unstable();
        functions.dedup();
        says.push_str(&format!(
            "{}: {} functions; a frame fills {} lines on one hart, {} and {} on two\n",
            case.name,
            functions.len(),
            lines(Through::One),
            lines(Through::Only(Hart::Radio)),
            lines(Through::Only(Hart::Other)),
        ));
    }
    for of in &path.left_out {
        let instead = of.instead.as_deref().unwrap_or("nothing");
        says.push_str(&format!(
            "{}: {}; in its place ran {instead}\n",
            of.case, of.why
        ));
    }
    says
}

/// The path of the program that `cli` names is written where it says. `root` is the checkout.
///
/// # Errors
///
/// The program is not of its table, a case is not there or does not come to its end, or the image whose numbers the program
/// has has room for none.
pub(crate) fn run(root: &Path, cli: &Cli) -> Result<String> {
    let elf = std::fs::read(&cli.elf).map_err(|error| format!("{}: {error}", cli.elf.display()))?;
    let manifest = std::fs::read_to_string(&cli.manifest)
        .map_err(|error| format!("{}: {error}", cli.manifest.display()))?;
    let of = programs::declared(&manifest, &cli.program)
        .map_err(|error| format!("{}: {error}", cli.manifest.display()))?;
    if of.path.is_empty() {
        return Err(format!("{} names no case as its `path`", of.name).into());
    }
    let built = build::Built {
        misaligned: build::misaligned(root, &of.chip)?,
        elf,
    };
    let asked = Asked {
        program: Some(&of.name),
        image: None,
        elf: None,
        case: "",
        at: None,
        words: Read::Whole,
        checkouts: 1,
    };
    let program = with_words(root, &of, &built, &asked)?;
    let path = told(&program, &built.elf, &of.path)?;
    let octets = path.write()?;
    oer_host_os_files::write(
        &oer_host_os_files::Host,
        &cli.to,
        &octets,
        oer_host_os_files::NEW_FILE_MODE,
    )?;
    let (_, of) = of_the_path(&program.image, &program.around);
    let begins: Vec<_> = program
        .image
        .functions
        .iter()
        .zip(of)
        .filter_map(|(function, of)| of.map(|_| function.begins))
        .collect();
    Ok(says(&path, |function| begins.get(function).copied()))
}

/// The command has no right to start a program: a build that starts this one must not come to another build.
const _: fn(&Path, &Cli) -> Result<String> = run;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::growth::Point;

    fn case(way: &str, at: &[(&str, u64)]) -> image::Case {
        let point = Point {
            way: way.into(),
            at: at
                .iter()
                .map(|(axis, number)| ((*axis).to_owned(), *number))
                .collect(),
        };
        image::Case {
            at: 0,
            name: crate::growth::name(&point),
            numbers: [0; 2],
            point: Some(point),
            entry: At::new(0),
            together: 1,
            play: None,
        }
    }

    /// An image with less memory has the same way with fewer frames, and not with fewer clients.
    #[test]
    fn in_the_place_of_a_case_without_room_stand_the_smaller_ones_of_its_way() {
        let sent =
            |clients, datagrams| case("sent", &[("clients", clients), ("datagrams", datagrams)]);
        let cases = vec![
            sent(1, 1),
            sent(1, 8),
            sent(2, 8),
            sent(2, 1),
            sent(2, 32),
            case("received", &[("clients", 2), ("datagrams", 1)]),
        ];
        let names = |of: &image::Case| -> Vec<String> {
            let smaller = smaller_of(&cases, of);
            smaller.into_iter().map(|case| case.name.clone()).collect()
        };
        assert_eq!(
            names(&sent(2, 32)),
            [
                "sent: 2 clients, 8 datagrams",
                "sent: 2 clients, 1 datagram"
            ]
        );
        assert!(names(&sent(1, 1)).is_empty());
        let alone = image::Case {
            point: None,
            ..sent(1, 32)
        };
        assert!(names(&alone).is_empty());
    }
}
