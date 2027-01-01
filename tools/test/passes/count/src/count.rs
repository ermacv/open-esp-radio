//! A case run on the evaluator, and each instruction between its marks laid to what it is of.
//!
//! An instruction is of the innermost function around it that is no library's: of those inlined
//! at it, by the program's debug information, and of its callers', which a shadow of the stack
//! knows. If what is counted wrote that function, it is charged; if what stands around it in the case
//! did, it is not. A step has every instruction that it or anything under
//! it runs.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::sync::Arc;

use oer_analysis_riscv_decode::Width;
use oer_analysis_riscv_execute::{
    A, Attempt, Bus, C, Called, End, Loaded, M, Machine, Memory, Reg, Registers, Repeat, Runs,
    Stop, Stored, Watch, Zba, Zbb, Zbs, Zcb, Zcmp, Zicsr, Zifencei,
};

use oer_build_chip_facts::MisalignedAccess;
use oer_portable_values_address_space::Offset;

use crate::Result;
use crate::calls::{Node, Nodes, Site, Tree};
use crate::chip::Chip;
use crate::copies::{self, Copied, Copies, Copy};
use crate::growth::Point;
use crate::image::{self, At, Image};
use oer_analysis_profile::names::path;

use crate::names::{Writer, writer};
use crate::places::{In, Places};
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
    /// The program that it is of.
    pub(crate) program: String,
    /// Where it stands among those of a way that grows.
    pub(crate) point: Option<Point>,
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
    /// Who called whom; of a case that stands alone.
    pub(crate) tree: Tree,
}

/// A caller that waits for its callee.
struct Caller {
    /// Where its callee returns to.
    back: u32,
    /// Where it called from.
    site: Site,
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

/// A case asks for more than its image has room for, and is not counted: this is what.
#[derive(Debug)]
pub(crate) struct LeftOut(pub(crate) String);

impl core::fmt::Display for LeftOut {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(&self.0)
    }
}

impl core::error::Error for LeftOut {}

struct Port<'a> {
    mark: u32,
    pauses: Vec<u32>,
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
        if self.pauses.contains(&target.get()) {
            return Called::Paused;
        }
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

/// What the functions of one list had, by their numbers.
#[derive(Default)]
struct Had {
    of: Vec<Of>,
    /// By the number of a line in a function the go that ran through it last.
    lines: Vec<u32>,
}

impl Had {
    /// An instruction ran so many times `at` a line of a function of so many octets, in the go of this number, which is never
    /// nought.
    fn ran(&mut self, at: In, octets: u64, go: u32, times: u64) {
        if at.function >= self.of.len() {
            self.of.resize(at.function.saturating_add(1), Of::default());
        }
        if at.line >= self.lines.len() {
            self.lines.resize(at.line.saturating_add(1), 0);
        }
        let (Some(of), Some(line)) = (self.of.get_mut(at.function), self.lines.get_mut(at.line))
        else {
            return;
        };
        of.instructions = of.instructions.saturating_add(times);
        // Of several copies the largest: each has its own types.
        of.octets = of.octets.max(octets);
        if *line != go {
            *line = go;
            of.lines = of.lines.saturating_add(1);
        }
    }

    /// Those that had an instruction, by their numbers.
    fn counted(self) -> impl Iterator<Item = (usize, Of)> {
        let had = self.of.into_iter().enumerate();
        had.filter(|(_, of)| of.instructions != 0)
    }
}

struct Counting<'a> {
    image: &'a Image,
    places: &'a Places<'a>,
    seen: &'a Seen,
    callers: Vec<Caller>,
    nodes: Nodes,
    /// The node that runs, and the addresses of its function.
    node: usize,
    begins: u32,
    ends: u32,
    /// The instruction that ran last.
    last: u32,
    /// By the halfword of the code whether it ran, in the count or beside it.
    ran: Vec<bool>,
    /// Between a mark that begins and one that ends.
    counts: bool,
    turn: Whose,
    case: Case,
    /// The number of the go, from one on.
    go: u32,
    /// The first line of the code, and by each from there the go that ran through it last.
    first: u32,
    lines: Vec<u32>,
    placed: Had,
    written: Had,
    /// The numbers of the lines in functions that the callers named.
    named: BTreeMap<(usize, u32), usize>,
    /// The copies so far, and by each its place among them.
    copied: Vec<(Copy, Copied)>,
    known: BTreeMap<Copy, usize>,
    /// The copy whose instructions run.
    copying: Option<usize>,
}

impl Counting<'_> {
    /// The case at its end.
    fn over(self) -> Case {
        self.places.ran(&self.ran);
        let tree = match &self.case.point {
            None => self.nodes.tree(self.places),
            Some(_) => Tree::default(),
        };
        Case {
            tree,
            placed: self.places.by_placed(self.placed.counted()),
            written: self.places.by_written(self.written.counted()),
            copies: self.copied.into_iter().collect(),
            ..self.case
        }
    }

    /// Where the program stands: the calls that wait, the last first, so many of them.
    fn stands(&self, most: usize) -> String {
        let places = self
            .callers
            .iter()
            .rev()
            .filter_map(|caller| written_at(self.image, self.places.around(), caller.back));
        places.take(most).collect::<Vec<String>>().join(", from ")
    }

    /// The copy that the instruction at `from` calls or jumps to.
    fn copy(&self, from: u32) -> Copy {
        // The call that waits last is the copy's own, unless it was jumped to.
        let own = |caller: &&Caller| caller.back.wrapping_sub(from) <= 4;
        let callers = self.callers.iter().rev().skip_while(own);
        let sites = core::iter::once(from).chain(callers.map(|caller| caller.back.wrapping_sub(2)));
        let around = sites.flat_map(|site| {
            let around = self.places.asking(site);
            (0..around.len()).filter_map(move |at| around.get(at).cloned())
        });
        copies::copy(around, self.seen.octets.get(), self.places.around())
    }

    /// The callers of the instruction at `pc`, which runs behind [`Self::last`], and the node that it lies in.
    fn follow(&mut self, pc: u32) {
        if let Some((target, back)) = self.seen.called.take()
            && target == pc
            // A call: the return address lies right behind it. A jump keeps its caller's.
            && back.wrapping_sub(self.last) <= 4
            && back != self.last
        {
            let site = Site {
                node: self.node,
                pc: self.last,
            };
            self.callers.push(Caller { back, site });
            self.enters(pc);
            return;
        }
        while let Some(caller) = self.callers.last()
            && caller.back == pc
        {
            let node = caller.site.node;
            self.callers.pop();
            self.stands_in(node);
        }
        if pc < self.begins || pc >= self.ends {
            self.enters(pc);
            return;
        }
        let turned = |node: &Node| node.turn != self.turn;
        if self.nodes.get(self.node).is_some_and(turned) {
            let node = self.at(pc);
            self.stands_in(node);
        }
    }

    /// The node of the function at `pc` under the caller that waits last.
    fn at(&mut self, pc: u32) -> usize {
        let from = self.callers.last().map(|caller| caller.site);
        self.nodes.of(self.places, from, pc, self.turn)
    }

    /// The run comes to the function at `pc` by a call or a jump.
    fn enters(&mut self, pc: u32) {
        let node = self.at(pc);
        self.stands_in(node);
        if !self.counts {
            return;
        }
        self.nodes.enters(node);
        let Some(node) = self.nodes.get(node) else {
            return;
        };
        // One copy may go on in another function of its kind.
        let ours = matches!(node.above.written, Some((_, Writer::Ours)));
        if node.copies && ours && self.copying.is_none() {
            let copy = self.copy(self.last);
            let next = self.copied.len();
            let at = *self.known.entry(copy.clone()).or_insert(next);
            if at == next {
                self.copied.push((copy, Copied::default()));
            }
            if let Some((_, copied)) = self.copied.get_mut(at) {
                copied.times = copied.times.saturating_add(1);
            }
            self.copying = Some(at);
        }
    }

    /// The run is in the node `at`.
    fn stands_in(&mut self, at: usize) {
        self.node = at;
        if let Some(node) = self.nodes.get(at) {
            (self.begins, self.ends) = (node.begins, node.ends);
            if !node.copies {
                self.copying = None;
            }
        }
    }

    /// The go is over: what ran in it is laid to what it is of.
    fn go_is_over(&mut self) {
        let mut nodes = core::mem::take(&mut self.nodes);
        nodes.over(|node, pc, times| self.lay(node, pc, times));
        self.nodes = nodes;
        self.go = self.go.saturating_add(1);
    }

    /// The instruction at `pc` of `node` ran so many `times` in this go.
    fn lay(&mut self, node: &Node, pc: u32, times: u64) {
        let place = self.places.place(pc);
        let above = node.above;
        let line = pc / LINE;
        let written = match (place.written, above.written) {
            (Some((at, Writer::Ours)), _) => at,
            (None, Some((function, Writer::Ours))) => {
                let named = self.named.entry((function, line));
                let line = *named.or_insert_with(|| self.places.line(function, line));
                In { function, line }
            }
            _ => {
                self.case.around = self.case.around.saturating_add(times);
                return;
            }
        };
        self.placed
            .ran(place.placed, place.octets.into(), self.go, times);
        self.written.ran(written, 0, self.go, times);
        let at = usize::try_from(line.wrapping_sub(self.first)).unwrap_or(0);
        if let Some(line) = self.lines.get_mut(at)
            && *line != self.go
        {
            *line = self.go;
            self.case.whole.lines = self.case.whole.lines.saturating_add(1);
        }
        let whole = &mut self.case.whole;
        whole.instructions = whole.instructions.saturating_add(times);
        let owner = place.owner.or(above.owner);
        let charged = self.case.words.charged(owner, node.turn);
        if let Some(of) = self.case.owners.get_mut(charged) {
            *of = of.saturating_add(times);
        }
        let mut left = place.steps | above.steps;
        while left != 0 {
            let at = usize::try_from(left.trailing_zeros()).unwrap_or(usize::MAX);
            left &= left.wrapping_sub(1);
            if let Some(step) = self.case.steps.get_mut(at) {
                *step = step.saturating_add(times);
            }
        }
    }
}

impl Watch for Counting<'_> {
    fn runs(&mut self, pc: At, _: u32) {
        let pc = pc.get();
        self.follow(pc);
        self.last = pc;
        if let Some(ran) = self.ran.get_mut(self.places.half(pc)) {
            *ran = true;
        }
        if !self.counts {
            return;
        }
        self.nodes.ran(self.node, pc);
        if let Some((_, copied)) = self.copying.and_then(|at| self.copied.get_mut(at)) {
            copied.instructions = copied.instructions.saturating_add(1);
        }
    }

    fn touches(&mut self, _: Attempt, _: At, _: u32) {}
}

/// The file and the line of the call that returns to `back`, unless a library made it.
fn written_at(image: &Image, around: &[String], back: u32) -> Option<String> {
    let frames = image.frames(At::new(back.wrapping_sub(2)));
    frames.into_iter().find_map(|frame| {
        let by = writer(&path(frame.function.as_deref()?), around);
        let file = frame.file.filter(|_| by != Writer::Language)?;
        Some(format!("{file}:{}", frame.line.unwrap_or(0)))
    })
}

/// `case` of `image`, run and counted on a hart whose misaligned accesses are `misaligned`.
pub(crate) fn count(
    image: &Image,
    case: &image::Case,
    misaligned: MisalignedAccess,
    (bus, words, places): (programs::Bus, &Arc<Words>, &Places<'_>),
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
    for (register, number) in [Reg::A0, Reg::A1].into_iter().zip(case.numbers) {
        machine.registers_mut().set(register, number);
    }
    let seen = Seen::default();
    let mut port = match image.enters {
        None => Behind::Model(Port {
            mark: image.mark,
            pauses: image.pauses(),
            seen: &seen,
        }),
        Some(enters) => Behind::Chip(Box::new(Chip::new(
            image,
            (enters.chosen, case.at),
            enters.aired,
            case.play.clone(),
            &seen,
        ))),
    };
    let (first, octets) = image.code();
    let first = first / LINE;
    let mut counting = Counting {
        image,
        places,
        seen: &seen,
        callers: Vec::new(),
        nodes: Nodes::default(),
        node: 0,
        begins: 0,
        ends: 0,
        last: 0,
        ran: vec![false; places.halves()],
        counts: false,
        turn: Whose::Firsts,
        case: Case {
            name: case.name.clone(),
            point: case.point.clone(),
            words: words.clone(),
            bus: Some(bus),
            owners: vec![0; words.owners.len()],
            events: vec![0; words.events.len()],
            steps: vec![0; words.steps.len()],
            ..Case::default()
        },
        go: 1,
        first,
        lines: vec![0; usize::try_from(octets / LINE)?.saturating_add(2)],
        placed: Had::default(),
        written: Had::default(),
        named: BTreeMap::new(),
        copied: Vec::new(),
        known: BTreeMap::new(),
        copying: None,
    };
    let mut left = MOST;
    while left != 0 {
        match machine.run_watched(&mut port, &mut counting, left) {
            End::Stopped {
                stop: Stop::Before | Stop::Budget,
                steps,
                ..
            } => left = left.saturating_sub(steps),
            End::Returned { .. } => return Ok(counting.over()),
            End::Stopped { pc, stop, .. } => {
                return Err(format!("{}: {stop:?} at {pc:?}", case.name).into());
            }
        }
        if image
            .enters
            .is_some_and(|enters| enters.over == machine.pc().get())
        {
            if let Behind::Chip(chip) = &port {
                if let Some(why) = chip.left_out() {
                    return Err(LeftOut(why.to_owned()).into());
                }
                if let Some(why) = chip.failure() {
                    return Err(why.into());
                }
            }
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
                counting.go_is_over();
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
    use crate::places::Names;

    /// A function has each of its instructions, each line once a go however often the run comes back to it, and no row if
    /// none was counted.
    #[test]
    fn a_function_has_its_lines_by_the_go() {
        let mut names = Names::default();
        let [a, b] = ["a", "b"].map(|name| names.of(name.to_owned()));
        names.of("nobody ran it".to_owned());
        assert_eq!(names.of("a".to_owned()), a);
        let mut had = Had::default();
        for (function, line, go, times) in [
            (a, 1, 1, 3),
            (b, 1, 1, 1),
            (a, 1, 1, 1),
            (a, 2, 1, 1),
            // The next go begins in the line that the last one ended in.
            (a, 2, 2, 7),
        ] {
            let line = names.line(function, line);
            had.ran(In { function, line }, 64, go, times);
        }
        let of = |instructions, lines| Of {
            instructions,
            lines,
            octets: 64,
        };
        let counted: Vec<_> = had.counted().map(|(at, of)| (names.name(at), of)).collect();
        assert_eq!(counted, [(Some("a"), of(12, 3)), (Some("b"), of(1, 1))]);
    }
}
