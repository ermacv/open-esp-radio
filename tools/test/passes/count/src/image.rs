//! The program's ELF as the evaluator takes it: its memory, its functions, and its cases.

use oer_analysis_elf::dwarf::{self, DebugSections, Frame, Symbolizer};
use oer_analysis_elf::{Executable, ProgramHeaderKind, SymbolKind};
use oer_analysis_riscv_execute::{Contents, Segment};
use oer_portable_values_address_space::{Address, Image as Space};

use std::sync::{Mutex, PoisonError};

use crate::Result;
use crate::chip::Dma;
use crate::programs::Bus;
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
    pub(crate) name: String,
    pub(crate) entry: At,
    pub(crate) together: u32,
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
    pub(crate) chosen: u32,
    /// The function that a case ends in.
    pub(crate) over: u32,
    /// The function that is called with a frame that lands.
    pub(crate) lands: Option<u32>,
    /// The function that is called as the air takes what is published and ends it.
    pub(crate) aired: Option<u32>,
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
            begins(&format!("::says::{name}")).or_else(|_| begins(&format!("::cases::{name}")))
        };
        let mark = says("mark")?;
        // A program that cannot panic has none.
        let fails = begins("::rust_begin_unwind").ok();
        let enters = match bus {
            Bus::Nothing => None,
            Bus::Devices => Some(Enters {
                at: At::new(begins("runtime_main")?),
                chosen: says("chosen")?,
                over: says("over")?,
                lands: says("lands").ok(),
                aired: says("aired").ok(),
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
        let mut cases = Vec::new();
        for (entry, together) in table("::CASES")?.into_iter().zip(table("::FRAMES")?) {
            let function = functions
                .iter()
                .find(|function| function.begins == entry)
                .ok_or("a case is no function of the program")?;
            let name = function.name.rsplit("::").next().unwrap_or("");
            cases.push(Case {
                name: name.replace('_', " "),
                entry: At::new(entry),
                together,
            });
        }
        Ok(Self {
            functions,
            cases,
            mark,
            enters,
            fails,
            symbolizer: Mutex::new(Symbolizer::new(bytes)?),
            segments,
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

    /// The function that `pc` lies in.
    pub(crate) fn function_at(&self, pc: u32) -> Option<&Function> {
        self.functions.get(self.function(pc)?)
    }

    /// Its place among them.
    fn function(&self, pc: u32) -> Option<usize> {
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
