//! A case run on the evaluator, and each instruction between its marks laid to what it is of.
//!
//! An instruction is of the innermost function around it that is no library's: of those inlined
//! at it, by the program's debug information, and of its callers', which a shadow of the stack
//! knows. If what is counted wrote that function, it is charged; if what stands around it in the case
//! did, it is not. A step has every instruction that it or anything under
//! it runs.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use oer_analysis_riscv_decode::Width;
use oer_analysis_riscv_execute::{
    A, Attempt, Bus, C, Called, End, Loaded, M, Machine, Memory, Reg, Registers, Repeat, Runs,
    Stop, Stored, Watch, Zba, Zbb, Zbs, Zcb, Zcmp, Zicsr, Zifencei,
};

use oer_build_chip_facts::MisalignedAccess;
use oer_portable_values_address_space::Offset;

use crate::Result;
use crate::chip::Chip;
use crate::copies::{self, Around, Copies, Copy};
use crate::image::{self, At, Image};
use oer_analysis_profile::names::{path, short};

use crate::names::{Writer, writer};
use crate::programs;
use crate::words::{Whose, Words};

const RUNS: Runs = Runs::base()
    .with(M)
    .with(A)
    .with(C)
    .with(Zba)
    .with(Zbb)
    .with(Zbs)
    .with(Zcb)
    .with(Zcmp)
    .with(Zicsr)
    .with(Zifencei);

/// Where a case returns to: no segment holds it.
const SENTINEL: u32 = 0xffff_fff0;
/// Far above what any case runs, 250 million of an access point that sends to fifteen clients: the program stays in a loop.
const MOST: u64 = 400_000_000;
/// The octets of a line of the code's cache.
use oer_ip_espressif_cache_block::LINE_BYTES as LINE;

/// The steps an instruction lies in, a bit each by its place in [`Words::steps`].
type InSteps = u64;

/// What one function had.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Of {
    pub(crate) instructions: u64,
    /// The lines of code it ran through between two marks, summed over the goes.
    pub(crate) lines: u64,
    /// Its size in the image; zero of a function that is told as it was written.
    pub(crate) octets: u64,
}

/// A counted case.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Case {
    pub(crate) name: String,
    /// What it is told by.
    pub(crate) words: Arc<Words>,
    /// What lies behind its bus.
    pub(crate) bus: Option<programs::Bus>,
    /// The goes counted, each from a mark to a mark, and the frames of them all.
    pub(crate) goes: u64,
    pub(crate) frames: u64,
    /// All that is counted.
    pub(crate) whole: Of,
    /// The instructions of what stands around it in the case.
    pub(crate) around: u64,
    /// Those of [`Self::whole`] by whose they are, in the order of [`Words::owners`].
    pub(crate) owners: Vec<u64>,
    /// What the marks told of, in the order of [`Words::events`].
    pub(crate) events: Vec<u64>,
    /// The loads and stores of registers.
    pub(crate) accesses: [u64; 2],
    /// In the order of [`Words::steps`].
    pub(crate) steps: Vec<u64>,
    /// The functions as the image has them, with what is inlined in each.
    pub(crate) placed: BTreeMap<String, Of>,
    /// The functions as they were written, wherever they are inlined.
    pub(crate) written: BTreeMap<String, Of>,
    /// The copies that what is counted made.
    pub(crate) copies: Copies,
}

/// What an address of the program is.
#[derive(Clone, Copy)]
struct Place {
    /// The function of the image that holds it, among [`Counting::placed`].
    placed: usize,
    octets: u32,
    /// The innermost function around it that is no library's, if one is inlined there, among [`Counting::written`].
    written: Option<(usize, Writer)>,
    owner: Option<usize>,
    steps: InSteps,
    /// Whether the function that holds it copies memory.
    copies: bool,
}

/// A caller that waits for its callee.
struct Caller {
    /// Where its callee returns to.
    back: u32,
    steps: InSteps,
    written: Option<(usize, Writer)>,
    owner: Option<usize>,
}

/// What the evaluator's bus saw at the last instruction.
#[derive(Default)]
pub(crate) struct Seen {
    /// A transfer: its target, and the return address then.
    called: Cell<Option<(u32, u32)>>,
    marked: Cell<Option<u32>>,
    /// The third argument then: the octets of a copy.
    octets: Cell<u32>,
}

impl Seen {
    /// A transfer to `target`.
    pub(crate) fn calls(&self, target: At, registers: &Registers, mark: u32) {
        let back = registers.get(Reg::RA).unwrap_or(0);
        self.called.set(Some((target.get(), back)));
        self.octets.set(registers.get(Reg::A2).unwrap_or(0));
        if target.get() == mark {
            self.marked.set(registers.get(Reg::A0));
        }
    }
}

struct Port<'a> {
    mark: u32,
    seen: &'a Seen,
}

impl Bus for Port<'_> {
    fn load(&mut self, _: At, _: Width, _: At, _: Repeat) -> Loaded {
        Loaded::NotMine
    }

    fn store(&mut self, _: At, _: Width, _: u32, _: At) -> Stored {
        Stored::NotMine
    }

    fn call(&mut self, target: At, registers: &mut Registers) -> Called {
        self.seen.calls(target, registers, self.mark);
        Called::NotTaken
    }
}

/// What a program finds behind its bus.
enum Behind<'a> {
    Model(Port<'a>),
    Chip(Box<Chip<'a>>),
}

impl Bus for Behind<'_> {
    fn load(&mut self, at: At, width: Width, pc: At, repeat: Repeat) -> Loaded {
        match self {
            Self::Model(port) => port.load(at, width, pc, repeat),
            Self::Chip(chip) => chip.load(at, width, pc, repeat),
        }
    }

    fn store(&mut self, at: At, width: Width, value: u32, pc: At) -> Stored {
        match self {
            Self::Model(port) => port.store(at, width, value, pc),
            Self::Chip(chip) => chip.store(at, width, value, pc),
        }
    }

    fn is_memory(&self, at: At) -> bool {
        match self {
            Self::Model(port) => port.is_memory(at),
            Self::Chip(chip) => chip.is_memory(at),
        }
    }

    fn call(&mut self, target: At, registers: &mut Registers) -> Called {
        match self {
            Self::Model(port) => port.call(target, registers),
            Self::Chip(chip) => chip.call(target, registers),
        }
    }

    fn read_csr(&mut self, csr: u16, pc: At) -> Option<u32> {
        match self {
            Self::Model(_) => None,
            Self::Chip(chip) => chip.read_csr(csr, pc),
        }
    }
}

/// Functions by their names, and what each had. Every instruction is laid to two, so they are known by their places.
#[derive(Default)]
struct Functions {
    places: HashMap<String, usize>,
    had: Vec<(String, Of)>,
    /// The lines that each ran through in this go.
    lines: Vec<BTreeSet<u32>>,
    /// The function and the line that were told last in this go.
    last: Option<(usize, u32)>,
}

impl Functions {
    /// The place of the function `name`.
    fn of(&mut self, name: String) -> usize {
        if let Some(at) = self.places.get(&name) {
            return *at;
        }
        let at = self.had.len();
        self.places.insert(name.clone(), at);
        self.had.push((name, Of::default()));
        self.lines.push(BTreeSet::new());
        at
    }

    /// An instruction of the function at `at`, of so many octets, ran in `line`.
    fn ran(&mut self, at: usize, octets: u64, line: u32) {
        if let Some((_, of)) = self.had.get_mut(at) {
            of.instructions = of.instructions.saturating_add(1);
            of.octets = octets;
        }
        if self.last.replace((at, line)) != Some((at, line))
            && let Some(lines) = self.lines.get_mut(at)
        {
            lines.insert(line);
        }
    }

    /// The go is over: its lines are added to what each had.
    fn over(&mut self) {
        self.last = None;
        for ((_, of), lines) in self.had.iter_mut().zip(&mut self.lines) {
            of.lines = of.lines.saturating_add(lines.len() as u64);
            lines.clear();
        }
    }

    /// Those that had an instruction counted.
    fn counted(self) -> BTreeMap<String, Of> {
        let had = self.had.into_iter();
        had.filter(|(_, of)| of.instructions != 0).collect()
    }
}

struct Counting<'a> {
    image: &'a Image,
    /// The packages that stand around what is counted.
    around: &'a [String],
    seen: &'a Seen,
    places: HashMap<u32, Place>,
    callers: Vec<Caller>,
    /// The instruction that ran last.
    last: u32,
    /// Between a mark that begins and one that ends.
    counts: bool,
    turn: Whose,
    case: Case,
    lines: BTreeSet<u32>,
    placed: Functions,
    written: Functions,
    /// The copy whose instructions run.
    copying: Option<Copy>,
}

impl Counting<'_> {
    /// The case at its end.
    fn over(self) -> Case {
        Case {
            placed: self.placed.counted(),
            written: self.written.counted(),
            ..self.case
        }
    }

    /// Where the program stands: the calls that wait, the last first, so many of them.
    fn stands(&self, most: usize) -> String {
        let places = self
            .callers
            .iter()
            .rev()
            .filter_map(|caller| written_at(self.image, self.around, caller.back));
        places.take(most).collect::<Vec<String>>().join(", from ")
    }

    fn place(&mut self, pc: u32) -> Place {
        if let Some(place) = self.places.get(&pc) {
            return *place;
        }
        let function = self
            .image
            .function(pc)
            .and_then(|at| self.image.functions.get(at));
        let name = function.map_or("?", |function| function.name.as_str());
        let mut around: Vec<String> = self
            .image
            .symbolizer
            .frames(At::new(pc))
            .unwrap_or_default()
            .into_iter()
            .filter_map(|frame| frame.function)
            .map(|name| path(&name))
            .collect();
        if around.is_empty() {
            around.push(path(name));
        }
        let mut place = Place {
            placed: self.placed.of(short(&path(name))),
            octets: function.map_or(0, |function| function.octets),
            written: None,
            owner: None,
            steps: 0,
            copies: copies::copies(&path(name)),
        };
        for path in &around {
            let by = writer(path, self.around);
            if by == Writer::Language {
                continue;
            }
            if place.owner.is_none() {
                place.owner = self.case.words.owner(path);
            }
            if by == Writer::Ours {
                place.steps |= self.case.words.steps(path);
            }
            if place.written.is_none() {
                place.written = Some((self.written.of(short(path)), by));
            }
        }
        self.places.insert(pc, place);
        place
    }

    /// The copy that the instruction at `from` calls or jumps to.
    fn copy(&self, from: u32) -> Copy {
        // The call that waits last is the copy's own, unless it was jumped to.
        let own = |caller: &&Caller| caller.back.wrapping_sub(from) <= 4;
        let callers = self.callers.iter().rev().skip_while(own);
        let sites = core::iter::once(from).chain(callers.map(|caller| caller.back.wrapping_sub(2)));
        let around = sites.flat_map(|site| {
            let frames = self.image.symbolizer.frames(At::new(site));
            frames.unwrap_or_default().into_iter().filter_map(|frame| {
                let file = frame.file.unwrap_or_default();
                let file = file.rsplit('/').next().unwrap_or("");
                Some(Around {
                    name: frame.function?,
                    at: format!("{file}:{}", frame.line.unwrap_or(0)),
                })
            })
        });
        copies::copy(around, self.seen.octets.get(), self.around)
    }

    /// The callers of the instruction at `pc`, which runs behind [`Self::last`].
    fn follow(&mut self, pc: u32) {
        if let Some((target, back)) = self.seen.called.take()
            && target == pc
            // A call: the return address lies right behind it. A jump keeps its caller's.
            && back.wrapping_sub(self.last) <= 4
            && back != self.last
        {
            let from = self.place(self.last);
            let above = self.callers.last();
            let caller = Caller {
                back,
                steps: from.steps | above.map_or(0, |caller| caller.steps),
                owner: from.owner.or_else(|| above.and_then(|caller| caller.owner)),
                written: from
                    .written
                    .or_else(|| above.and_then(|caller| caller.written)),
            };
            self.callers.push(caller);
        }
        while self.callers.last().is_some_and(|caller| caller.back == pc) {
            self.callers.pop();
        }
    }
}

impl Watch for Counting<'_> {
    fn runs(&mut self, pc: At, _: u32) {
        let pc = pc.get();
        self.follow(pc);
        let before = core::mem::replace(&mut self.last, pc);
        if !self.counts {
            return;
        }
        let place = self.place(pc);
        let above = self.callers.last();
        let steps = place.steps | above.map_or(0, |caller| caller.steps);
        let owner = place
            .owner
            .or_else(|| above.and_then(|caller| caller.owner));
        let written = place
            .written
            .or_else(|| above.and_then(|caller| caller.written));
        let Some((written, Writer::Ours)) = written else {
            self.case.around = self.case.around.saturating_add(1);
            return;
        };
        if place.copies {
            let copy = match self.copying.take() {
                Some(copy) => copy,
                None => {
                    let copy = self.copy(before);
                    let times = &mut self.case.copies.entry(copy.clone()).or_default().times;
                    *times = times.saturating_add(1);
                    copy
                }
            };
            if let Some(copied) = self.case.copies.get_mut(&copy) {
                copied.instructions = copied.instructions.saturating_add(1);
            }
            self.copying = Some(copy);
        } else {
            self.copying = None;
        }
        let line = pc / LINE;
        self.lines.insert(line);
        self.placed.ran(place.placed, place.octets.into(), line);
        self.written.ran(written, 0, line);
        let whole = &mut self.case.whole;
        whole.instructions = whole.instructions.saturating_add(1);
        let charged = self.case.words.charged(owner, self.turn);
        if let Some(of) = self.case.owners.get_mut(charged) {
            *of = of.saturating_add(1);
        }
        for (step, bit) in self.case.steps.iter_mut().zip(0_u32..) {
            if steps >> bit & 1 != 0 {
                *step = step.saturating_add(1);
            }
        }
    }

    fn touches(&mut self, _: Attempt, _: At, _: u32) {}
}

/// The file and the line of the call that returns to `back`, unless a library made it.
fn written_at(image: &Image, around: &[String], back: u32) -> Option<String> {
    let frames = image
        .symbolizer
        .frames(At::new(back.wrapping_sub(2)))
        .ok()?;
    frames.into_iter().find_map(|frame| {
        let by = writer(&path(frame.function.as_deref()?), around);
        let file = frame.file.filter(|_| by != Writer::Language)?;
        Some(format!("{file}:{}", frame.line.unwrap_or(0)))
    })
}

/// `case` of `image`, run and counted on a hart whose misaligned accesses are `misaligned`.
pub(crate) fn count(
    image: &Image,
    (at, case): (u32, &image::Case),
    misaligned: MisalignedAccess,
    (bus, words, around): (programs::Bus, &Arc<Words>, &[String]),
) -> Result<Case> {
    let runs = match misaligned {
        MisalignedAccess::Fast => RUNS.with_misaligned(),
        MisalignedAccess::Avoided => RUNS,
    };
    let entry = image.enters.map_or(case.entry, |enters| enters.at);
    let memory = Memory::new(image.memory()).map_err(|error| format!("{error:?}"))?;
    let mut machine = Machine::new(memory, entry, At::new(SENTINEL), runs)
        .map_err(|error| format!("{error:?}"))?;
    for register in Reg::every() {
        if register != Reg::RA {
            machine.registers_mut().set(register, 0);
        }
    }
    machine.registers_mut().set(Reg::SP, image.stack());
    let seen = Seen::default();
    let mut port = match image.enters {
        None => Behind::Model(Port {
            mark: image.mark,
            seen: &seen,
        }),
        Some(enters) => Behind::Chip(Box::new(Chip::new(
            image,
            (enters.chosen, at),
            enters.aired,
            &seen,
        ))),
    };
    let mut counting = Counting {
        image,
        around,
        seen: &seen,
        places: HashMap::new(),
        callers: Vec::new(),
        last: 0,
        counts: false,
        turn: Whose::Firsts,
        case: Case {
            name: case.name.clone(),
            words: words.clone(),
            bus: Some(bus),
            owners: vec![0; words.owners.len()],
            events: vec![0; words.events.len()],
            steps: vec![0; words.steps.len()],
            ..Case::default()
        },
        lines: BTreeSet::new(),
        placed: Functions::default(),
        written: Functions::default(),
        copying: None,
    };
    for _ in 0..MOST {
        match machine.run_watched(&mut port, &mut counting, 1) {
            End::Stopped {
                stop: Stop::Budget, ..
            } => {}
            End::Returned { .. } => return Ok(counting.over()),
            End::Stopped { pc, stop, .. } => {
                return Err(format!("{}: {stop:?} at {pc:?}", case.name).into());
            }
        }
        if image
            .enters
            .is_some_and(|enters| enters.over == machine.pc().get())
        {
            return Ok(counting.over());
        }
        if let (Some(enters), Behind::Chip(chip)) = (image.enters, &port)
            && Some(machine.pc().get()) == enters.lands
        {
            let registers = machine.registers_mut();
            let argument = |register| registers.get(register).unwrap_or(0);
            let (at, octets) = (argument(Reg::A0), argument(Reg::A1));
            let frame = machine
                .memory()
                .read(At::new(at), Offset::new(octets))
                .ok_or("a frame that lands lies in the program's memory")?;
            chip.lands(&frame)?;
        }
        // The handler returns to who said that the device interrupts.
        if let (Some(enters), Behind::Chip(chip)) = (image.enters, &port)
            && let Some((says, entry)) = enters.interrupts
            && machine.pc().get() == says
            && chip.interrupts()
        {
            machine.go_on_at(entry);
        }
        if Some(machine.pc().get()) == image.fails {
            return Err(format!("{} fails: {}", case.name, counting.stands(12)).into());
        }
        match seen.marked.take() {
            Some(1) => {
                counting.counts = true;
                if let Behind::Chip(chip) = &port {
                    for count in &chip.accesses {
                        count.set(0);
                    }
                }
            }
            Some(6) => counting.turn = Whose::Others,
            Some(7) => counting.turn = Whose::Firsts,
            Some(of @ (3..=5 | 8..)) => {
                let at = of.saturating_sub(if of < 6 { 3 } else { 5 });
                let events = &mut counting.case.events;
                // Without words nothing of it is told.
                if !events.is_empty() {
                    let event = events.get_mut(usize::try_from(at)?).ok_or_else(|| {
                        format!("{}: the words have no event for the mark {of}", case.name)
                    })?;
                    *event = event.saturating_add(counting.counts.into());
                }
            }
            Some(_) => {
                counting.counts = false;
                let of = &mut counting.case;
                if let Behind::Chip(chip) = &port {
                    for (sum, count) in of.accesses.iter_mut().zip(&chip.accesses) {
                        *sum = sum.saturating_add(count.get());
                    }
                }
                of.goes = of.goes.saturating_add(1);
                of.frames = of.frames.saturating_add(case.together.into());
                let lines = core::mem::take(&mut counting.lines).len() as u64;
                of.whole.lines = of.whole.lines.saturating_add(lines);
                counting.placed.over();
                counting.written.over();
            }
            None => {}
        }
    }
    Err(format!(
        "{} does not end: {:?}, {}",
        case.name,
        machine.pc(),
        counting.stands(12)
    )
    .into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A function has each of its instructions, each line once a go however often the run comes back to it, and no row if
    /// none was counted.
    #[test]
    fn a_function_has_its_lines_by_the_go() {
        let mut functions = Functions::default();
        let [a, b] = ["a", "b"].map(|name| functions.of(name.to_owned()));
        functions.of("nobody ran it".to_owned());
        assert_eq!(functions.of("a".to_owned()), a);
        for (of, line) in [(a, 1), (a, 1), (b, 1), (a, 1), (a, 2)] {
            functions.ran(of, 64, line);
        }
        functions.over();
        // The next go begins in the line that the last one ended in.
        functions.ran(a, 64, 2);
        functions.over();
        let of = |instructions, lines| Of {
            instructions,
            lines,
            octets: 64,
        };
        let expected = [("a".to_owned(), of(5, 3)), ("b".to_owned(), of(1, 1))];
        assert_eq!(functions.counted(), BTreeMap::from(expected));
    }
}
