//! The program's ELF as the evaluator takes it: its memory, its functions, and its cases.

use oer_analysis_elf::dwarf::{self, DebugSections, Frame, Symbolizer};
use oer_analysis_elf::{Executable, ProgramHeaderKind, SymbolKind};
use oer_analysis_riscv_execute::{Contents, Segment};
use oer_portable_values_address_space::{Address, Image as Space};

use std::sync::{Arc, Mutex, PoisonError};

use crate::Result;
use crate::chip::Dma;
use crate::growth::{self, Point};
use crate::programs::Bus;
use crate::radio::Play;
use crate::words::Words;

pub(crate) type At = Address<Space>;

const DMA_AT: u32 = 0x2f00_1000;
/// Where the stack of a case lies: behind every address of the program's.
const STACK: u32 = 0x8000_0000;
/// It holds the case's own places too.
const STACK_BYTES: u32 = 0x40_0000;

pub(crate) struct Function {
    pub(crate) name: String,
    pub(crate) begins: u32,
    pub(crate) octets: u32,
}

/// One case: its function, and how many frames lie between two of its marks.
pub(crate) struct Case {
    /// Its place among the cases of the program, by which a program with one entry is asked for it.
    pub(crate) at: u32,
    pub(crate) name: String,
    /// What a case that is a function of numbers is called with.
    pub(crate) numbers: [u32; 2],
    /// Where it stands, if its way is counted at every point of some axes.
    pub(crate) point: Option<Point>,
    pub(crate) entry: At,
    pub(crate) together: u32,
    /// What its application is told, of one that is a scenario.
    pub(crate) play: Option<Arc<Play>>,
}

/// What a segment may be used for.
#[derive(Clone, Copy)]
enum Use {
    Runs,
    Reads,
    Writes,
}

/// How the program over the chip's port is run.
#[derive(Clone, Copy)]
pub(crate) struct Enters {
    /// Its entry.
    pub(crate) at: At,
    /// The function whose answer is the case to run.
    pub(crate) chosen: Option<u32>,
    /// The function that a case ends in.
    pub(crate) over: u32,
    /// The function that is called with a frame that lands.
    pub(crate) lands: Option<u32>,
    /// The function that is called as the air takes what is published and ends it.
    pub(crate) aired: Option<u32>,
    /// Those by which the application of a scenario asks what it does next, and says what it is.
    pub(crate) told: Option<u32>,
    pub(crate) fact: Option<u32>,
    /// The function that is called as a device interrupts, and the entry that its words give it.
    pub(crate) interrupts: Option<(u32, At)>,
}

pub(crate) struct Image {
    pub(crate) functions: Vec<Function>,
    pub(crate) cases: Vec<Case>,
    /// The function whose argument says where the count begins and ends.
    pub(crate) mark: u32,
    /// Of the program over the chip's port.
    pub(crate) enters: Option<Enters>,
    /// Where the program goes when a case fails, and stays.
    pub(crate) fails: Option<u32>,
    /// It reads the program's units as they are asked for, so one asks at a time.
    symbolizer: Mutex<Symbolizer>,
    segments: Vec<(At, Use, Vec<u8>)>,
    /// The sections of functions marked to run without the cache: where each begins and ends.
    uncached: Vec<(u32, u32)>,
    /// Where the code begins and ends that nobody gave a place.
    ordinary: (u32, u32),
}

fn address(of: u64) -> Result<u32> {
    Ok(u32::try_from(of)?)
}

/// The program `bytes` has every step of `words`.
///
/// # Errors
///
/// One is no function of it.
pub(crate) fn steps_are_there(bytes: &[u8], words: &Words) -> Result<()> {
    let elf = Executable::read(bytes)?;
    let sections = DebugSections::load(elf.contents())?;
    let named = dwarf::functions(&sections.dwarf()?)?;
    words.has_its_steps(named.iter().map(String::as_str))
}

/// The words of one axis in the table of what grows: the function of its name, and eight numbers.
const AXIS: usize = 9;
/// Those of one way: the function of its name, and two axes.
const WAY: usize = 1 + 2 * AXIS;

/// What the function `name` of a case is called in the report: an ` n ` is the number of its frames.
fn said(name: &str, together: u32) -> String {
    let words = name
        .trim_end_matches('_')
        .split('_')
        .map(|word| match word {
            "n" => together.to_string(),
            word => word.to_owned(),
        });
    words.collect::<Vec<_>>().join(" ")
}

impl Image {
    /// The functions before which a run stops, so that its owner does there what the program says.
    pub(crate) fn pauses(&self) -> Vec<u32> {
        let mut pauses = vec![self.mark];
        pauses.extend(self.fails);
        if let Some(enters) = &self.enters {
            pauses.push(enters.over);
            pauses.extend(enters.lands);
            pauses.extend(enters.interrupts.map(|(says, _)| says));
        }
        pauses
    }

    pub(crate) fn read(bytes: &[u8], bus: Bus, words: &Words) -> Result<Self> {
        let elf = Executable::read(bytes)?;
        let sections = DebugSections::load(elf.contents())?;
        let named = dwarf::functions(&sections.dwarf()?)?;
        words.has_its_steps(named.iter().map(String::as_str))?;
        let mut functions = Vec::new();
        for symbol in elf.symbols() {
            if symbol.kind == SymbolKind::Text && symbol.size != 0 {
                functions.push(Function {
                    name: symbol.demangled(),
                    begins: address(symbol.address)?,
                    octets: address(symbol.size)?,
                });
            }
        }
        functions.sort_by_key(|function| function.begins);
        functions.dedup_by_key(|function| function.begins);
        let begins = |name: &str| {
            functions
                .iter()
                .find(|function| function.name.ends_with(name))
                .map(|function| function.begins)
                .ok_or_else(|| format!("the program has no function {name}"))
        };
        // What a program says to the evaluator lies with its cases, or in a module of its own.
        let says = |name: &str| {
            ["says", "ways", "cases"]
                .iter()
                .find_map(|module| begins(&format!("::{module}::{name}")).ok())
                .ok_or_else(|| format!("the program has no function {name}"))
        };
        let mark = says("mark")?;
        // A program that cannot panic has none.
        let fails = begins("::rust_begin_unwind").ok();
        let enters = match bus {
            Bus::Nothing => None,
            Bus::Devices => Some(Enters {
                at: At::new(begins("runtime_main")?),
                chosen: says("chosen").ok(),
                over: says("over")?,
                lands: says("lands").ok(),
                aired: says("aired").ok(),
                told: says("told").ok(),
                fact: says("fact").ok(),
                interrupts: match (says("interrupts"), &words.interrupt) {
                    (Ok(says), Some(entry)) => Some((says, At::new(begins(entry)?))),
                    (Ok(_), None) => {
                        return Err("the program says that a device interrupts, and its words name no entry".into());
                    }
                    (Err(_), _) => None,
                },
            }),
        };

        let mut segments = Vec::new();
        for header in elf.program_headers() {
            if header.kind != ProgramHeaderKind::Load || header.memory_size == 0 {
                continue;
            }
            let mut octets = elf
                .segments()
                .find(|segment| segment.address == header.address)
                .map(|segment| segment.data.to_vec())
                .unwrap_or_default();
            octets.truncate(usize::try_from(header.file_size)?);
            octets.resize(usize::try_from(header.memory_size)?, 0);
            let used = if header.executable() {
                Use::Runs
            } else if header.writable() {
                Use::Writes
            } else {
                Use::Reads
            };
            segments.push((At::new(address(header.address)?), used, octets));
        }

        // A table of words of the program's, by its name.
        let table = |name: &str| -> Result<Vec<u32>> {
            let missing = || format!("the program has no table {name}");
            let symbol = elf
                .symbols()
                .find(|symbol| symbol.demangled().ends_with(name))
                .ok_or_else(missing)?;
            let length = usize::try_from(symbol.size)?;
            let octets = elf
                .segments()
                .find_map(|segment| segment.bytes(symbol.address, length))
                .ok_or_else(missing)?;
            let (words, _) = octets.as_chunks::<4>();
            Ok(words.iter().map(|word| u32::from_le_bytes(*word)).collect())
        };
        let called = |entry: u32| {
            let function = functions
                .iter()
                .find(|function| function.begins == entry)
                .ok_or("a case is no function of the program")?;
            Ok::<_, &str>(function.name.rsplit("::").next().unwrap_or(""))
        };
        let mut cases: Vec<Case> = Vec::new();
        // One that an application is told of has its cases in texts.
        let is_told = enters.is_some_and(|enters: Enters| enters.told.is_some());
        let written = |name: &str| match table(name) {
            Err(_) if is_told => Ok(Vec::new()),
            table => table,
        };
        let entries = written("::CASES")?;
        for (at, (entry, together)) in (0..).zip(entries.iter().copied().zip(written("::FRAMES")?))
        {
            let name = said(called(entry)?, together);
            // Two whose numbers follow from the image may be one in a small one.
            if cases.iter().any(|case| case.name == name) {
                continue;
            }
            cases.push(Case {
                at,
                name,
                numbers: [0; 2],
                point: None,
                entry: At::new(entry),
                together,
                play: None,
            });
        }
        // A program has none where nothing of it grows.
        let grows = table("::GROWS").unwrap_or_default();
        let mut at = u32::try_from(entries.len())?;
        let (ways, _) = grows.as_chunks::<WAY>();
        for [entry, axes @ ..] in ways {
            let way = said(called(*entry)?, 0);
            let (axes, _) = axes.as_chunks::<AXIS>();
            let axes = axes.iter().map(|[name, numbers @ ..]| {
                let numbers = numbers.iter().copied().take_while(|number| *number != 0);
                Ok((called(*name)?, numbers.collect::<Vec<u32>>()))
            });
            let axes = axes.collect::<std::result::Result<Vec<_>, &str>>()?;
            let [many, together] = axes.as_slice() else {
                return Err(format!("{way} has two axes").into());
            };
            let along = |(_, numbers): &(&str, Vec<u32>)| match numbers.as_slice() {
                [] => vec![0],
                numbers => numbers.to_vec(),
            };
            for first in along(many) {
                for second in along(together) {
                    let on = [(many, first), (together, second)].into_iter();
                    let on = on.filter(|((_, numbers), _)| !numbers.is_empty());
                    let point = Point {
                        way: way.clone(),
                        at: on
                            .map(|((axis, _), number)| ((*axis).to_owned(), number.into()))
                            .collect(),
                    };
                    cases.push(Case {
                        at,
                        name: growth::name(&point),
                        numbers: [first, second],
                        point: Some(point),
                        entry: At::new(*entry),
                        together: second.max(1),
                        play: None,
                    });
                    at = at.checked_add(1).ok_or("the cases have numbers")?;
                }
            }
        }
        let mut uncached = Vec::new();
        let mut ordinary = (0, 0);
        for section in elf.sections() {
            let is_ordinary = section.name == ".text";
            if !is_ordinary && !section.name.starts_with(".uncached.text.") {
                continue;
            }
            let begins = address(section.address)?;
            if is_ordinary {
                ordinary = (begins, begins.saturating_add(address(section.size)?));
                continue;
            }
            uncached.push((begins, begins.saturating_add(address(section.size)?)));
        }
        Ok(Self {
            functions,
            cases,
            mark,
            enters,
            fails,
            symbolizer: Mutex::new(Symbolizer::new(bytes)?),
            segments,
            uncached,
            ordinary,
        })
    }

    /// The functions inlined at `at`, the innermost first, and the one that holds it.
    pub(crate) fn frames(&self, at: At) -> Vec<Frame> {
        let symbolizer = self.symbolizer.lock();
        let symbolizer = symbolizer.unwrap_or_else(PoisonError::into_inner);
        symbolizer.frames(at).unwrap_or_default()
    }

    /// The lowest address of its code, and the octets from there to the end of the highest.
    pub(crate) fn code(&self) -> (u32, u32) {
        let ends = |(at, used, octets): &(At, Use, Vec<u8>)| {
            let octets = u32::try_from(octets.len()).unwrap_or(u32::MAX);
            matches!(used, Use::Runs).then(|| (at.get(), at.get().saturating_add(octets)))
        };
        let code = self.segments.iter().filter_map(ends);
        let whole = code.reduce(|(first, last), (from, to)| (first.min(from), last.max(to)));
        whole.map_or((0, 0), |(first, last)| (first, last.saturating_sub(first)))
    }

    /// What the author of the function at `pc` said of its place.
    pub(crate) fn marked(&self, pc: u32) -> Option<&'static str> {
        let uncached = self
            .uncached
            .iter()
            .any(|(from, to)| (*from..*to).contains(&pc));
        uncached.then_some("uncached")
    }

    /// Whether nobody gave the code at `pc` a place: it lies in no section of its own.
    pub(crate) const fn is_ordinary(&self, pc: u32) -> bool {
        let (begins, ends) = self.ordinary;
        begins <= pc && pc < ends
    }

    /// The function that `pc` lies in.
    pub(crate) fn function_at(&self, pc: u32) -> Option<&Function> {
        self.functions.get(self.function(pc)?)
    }

    /// Its place among them.
    pub(crate) fn function(&self, pc: u32) -> Option<usize> {
        let behind = self
            .functions
            .partition_point(|function| function.begins <= pc);
        let at = behind.checked_sub(1)?;
        let function = self.functions.get(at)?;
        (pc.wrapping_sub(function.begins) < function.octets).then_some(at)
    }

    /// The program's memory as it begins, with a stack.
    pub(crate) fn memory(&self) -> Vec<Segment> {
        let mut segments: Vec<Segment> = self
            .segments
            .iter()
            .filter(|(at, ..)| self.enters.is_none() || at.get() != DMA_AT)
            .map(|(at, used, octets)| {
                let octets = octets.clone();
                Segment::new(
                    *at,
                    match used {
                        Use::Runs => Contents::Code(octets),
                        Use::Reads => Contents::ReadOnly(octets),
                        Use::Writes => Contents::Data(octets),
                    },
                )
            })
            .collect();
        let stack = Contents::Data(vec![0; STACK_BYTES as usize]);
        segments.push(Segment::new(At::new(STACK), stack));
        segments
    }

    /// The memory that the chip's MAC reaches.
    pub(crate) fn dma(&self) -> Dma {
        let own = self.segments.iter().find(|(at, ..)| at.get() == DMA_AT);
        Dma::new(
            DMA_AT,
            own.map_or(Vec::new(), |(.., octets)| octets.clone()),
        )
    }

    /// The stack's top.
    pub(crate) const fn stack(&self) -> u32 {
        STACK + STACK_BYTES - 16
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A number that follows from the image stands in the name, and a name may end in a mark that is not said.
    #[test]
    fn a_case_is_called_by_its_function_and_its_number() {
        for (name, says) in [
            ("station_sent_n_more", "station sent 32 more"),
            ("station_received_n_behind_", "station received 32 behind"),
            (
                "network_hears_a_stream_s_2_at_once",
                "network hears a stream s 2 at once",
            ),
        ] {
            assert_eq!(said(name, 32), says);
        }
    }
}
