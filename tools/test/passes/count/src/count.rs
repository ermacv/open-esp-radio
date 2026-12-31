//! A case run on the evaluator, and each instruction between its marks laid to what it is of.
//!
//! An instruction is of the innermost function around it that is no library's: of those inlined
//! at it, by the program's debug information, and of its callers', which a shadow of the stack
//! knows. If the engine wrote that function, the engine is charged; if the model of the port or
//! the network of the case did, it is not. A step has every instruction that it or anything under
//! it runs.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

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
use oer_build_repository_owners::{Group, group};

use crate::names::{Writer, writer};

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
/// Far above what any case runs: the program stays in a loop.
const MOST: u64 = 100_000_000;
/// The octets of a line of the code's cache.
use oer_ip_espressif_cache_block::LINE_BYTES as LINE;

/// The engine's steps that the report tells, by the names of their functions: those that the
/// counters of a stand run stood around ([the page](../README.md)). They lie in each other:
/// `intake` holds those from `answers` to `publish`, `grants` asks too, `publish` has the attempts.
pub(crate) const STEPS: [&str; 26] = [
    "Came::poll",
    "Engine::deadline",
    "runtime::radio::serve",
    "runtime::radio::pass",
    "Engine::follows",
    "give_ends",
    "data::turn",
    "data::wait",
    "level::pass",
    "Port::poll_facts",
    "NetworkWake::poll_ready",
    "Engine::intake",
    "Engine::settled",
    "Engine::publish",
    "runtime::mover::walk",
    "installation::drive",
    "take_commands",
    "Engine::grants",
    "record::publish_chosen",
    "least_air",
    "TxQueues::level",
    "QueueSet::by_category",
    "Engine::asking",
    "Engine::raises",
    "Engine::answers",
    "copy::memcpy",
];

/// The steps an instruction lies in, a bit each by its place in [`STEPS`].
type InSteps = u32;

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
    /// The goes counted, each from a mark to a mark, and the frames of them all.
    pub(crate) goes: u64,
    pub(crate) frames: u64,
    pub(crate) engine: Of,
    /// The instructions of the model's port and of the case's network.
    pub(crate) around: u64,
    /// Over the chip's port: how many of [`Self::engine`] are the driver's, and the loads and stores of registers.
    pub(crate) driver: u64,
    /// Those of the bridge in the radio's rounds, and all that the network's own turn runs of ours.
    pub(crate) bridge: u64,
    pub(crate) network: u64,
    /// Those of the network's service, where a case has it over the bridge.
    pub(crate) service: u64,
    /// The wakes over the bridge: of the data's level, and of the network.
    pub(crate) wakes: [u64; 2],
    pub(crate) accesses: [u64; 2],
    /// The rounds of the level.
    pub(crate) rounds: u64,
    /// MEASURE: by the round of the go and what came for it, the instructions by whose and by function.
    pub(crate) each: BTreeMap<(u32, u32), BTreeMap<(String, String), u64>>,
    pub(crate) steps: [u64; STEPS.len()],
    /// The engine's functions as the image has them, with what is inlined in each.
    pub(crate) placed: BTreeMap<String, Of>,
    /// The engine's functions as they were written, wherever they are inlined.
    pub(crate) written: BTreeMap<String, Of>,
    /// The copies that the engine made.
    pub(crate) copies: Copies,
}

/// What an address of the program is.
#[derive(Clone)]
struct Place {
    /// The function of the image that holds it.
    placed: Rc<str>,
    octets: u32,
    /// The innermost function around it that is no library's, if one is inlined there.
    written: Option<(Rc<str>, Writer)>,
    group: Option<Group>,
    steps: InSteps,
    /// Whether the function that holds it copies memory.
    copies: bool,
}

/// A caller that waits for its callee.
struct Caller {
    /// Where its callee returns to.
    back: u32,
    steps: InSteps,
    written: Option<(Rc<str>, Writer)>,
    group: Option<Group>,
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

/// The lines each function ran through in this go.
#[derive(Default)]
struct Lines(BTreeMap<Rc<str>, BTreeSet<u32>>);

impl Lines {
    fn ran(&mut self, function: &Rc<str>, line: u32) {
        match self.0.get_mut(function) {
            Some(lines) => {
                lines.insert(line);
            }
            None => {
                self.0.insert(function.clone(), BTreeSet::from([line]));
            }
        }
    }

    /// The go is over: its lines are added to `to`.
    fn over(&mut self, to: &mut BTreeMap<String, Of>) {
        for (function, lines) in core::mem::take(&mut self.0) {
            let of = to.entry(function.to_string()).or_default();
            of.lines = of.lines.saturating_add(lines.len() as u64);
        }
    }
}

/// Whose turn runs.
#[derive(Clone, Copy)]
enum Whose {
    Radio,
    /// The network's, behind the bridge.
    Network,
}

struct Counting<'a> {
    image: &'a Image,
    seen: &'a Seen,
    places: BTreeMap<u32, Place>,
    callers: Vec<Caller>,
    /// The instruction that ran last.
    last: u32,
    /// Between a mark that begins and one that ends.
    counts: bool,
    turn: Whose,
    case: Case,
    lines: BTreeSet<u32>,
    placed: Lines,
    written: Lines,
    /// The copy whose instructions run.
    copying: Option<Copy>,
    round: (u32, u32),
}

impl Counting<'_> {
    /// Where the program stands: the calls that wait, the last first, so many of them.
    fn stands(&self, most: usize) -> String {
        let places = self
            .callers
            .iter()
            .rev()
            .filter_map(|caller| written_at(self.image, caller.back));
        places.take(most).collect::<Vec<String>>().join(", from ")
    }

    fn place(&mut self, pc: u32) -> Place {
        if let Some(place) = self.places.get(&pc) {
            return place.clone();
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
            placed: short(&path(name)).into(),
            octets: function.map_or(0, |function| function.octets),
            written: None,
            group: None,
            steps: 0,
            copies: copies::copies(&path(name)),
        };
        for path in &around {
            let by = writer(path);
            if by == Writer::Language {
                continue;
            }
            if place.group.is_none() {
                place.group = group(path);
            }
            let name = short(path);
            if by == Writer::Engine {
                place.steps |= steps_named(&name);
            }
            place.written.get_or_insert_with(|| (name.into(), by));
        }
        self.places.insert(pc, place.clone());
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
        copies::copy(around, self.seen.octets.get())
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
                group: from.group.or_else(|| above.and_then(|caller| caller.group)),
                written: from
                    .written
                    .or_else(|| above.and_then(|caller| caller.written.clone())),
            };
            self.callers.push(caller);
        }
        while self.callers.last().is_some_and(|caller| caller.back == pc) {
            self.callers.pop();
        }
    }
}

/// The steps that the function `name` is.
fn steps_named(name: &str) -> InSteps {
    STEPS
        .iter()
        .zip(0_u32..)
        .filter(|(step, _)| name.ends_with(**step))
        .fold(0, |steps, (_, bit)| steps | 1 << bit)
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
        let group = place
            .group
            .or_else(|| above.and_then(|caller| caller.group));
        let written = place
            .written
            .or_else(|| above.and_then(|caller| caller.written.clone()));
        let Some((written, Writer::Engine)) = written else {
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
        self.placed.ran(&place.placed, line);
        self.written.ran(&written, line);
        let one = |of: &mut Of| of.instructions = of.instructions.saturating_add(1);
        one(&mut self.case.engine);
        let of = match (self.turn, group) {
            (_, Some(Group::Network)) => Some(&mut self.case.service),
            (Whose::Network, _) => Some(&mut self.case.network),
            (Whose::Radio, Some(Group::Driver | Group::Platform)) => Some(&mut self.case.driver),
            (Whose::Radio, Some(Group::Bridge)) => Some(&mut self.case.bridge),
            (Whose::Radio, Some(Group::Engine | Group::Program) | None) => None,
        };
        if let Some(of) = of {
            *of = of.saturating_add(1);
        }
        let whose = match (self.turn, group) {
            (_, Some(Group::Network)) => "network",
            (Whose::Network, _) => "net-bridge",
            (_, Some(Group::Driver | Group::Platform)) => "driver",
            (_, Some(Group::Bridge)) => "bridge",
            _ => "engine",
        };
        let round = if whose.starts_with("net") {
            (0, 0)
        } else {
            self.round
        };
        *self
            .case
            .each
            .entry(round)
            .or_default()
            .entry((whose.to_owned(), written.to_string()))
            .or_default() += 1;
        let placed = self
            .case
            .placed
            .entry(place.placed.to_string())
            .or_default();
        one(placed);
        placed.octets = place.octets.into();
        one(self.case.written.entry(written.to_string()).or_default());
        for (step, bit) in self.case.steps.iter_mut().zip(0_u32..) {
            if steps >> bit & 1 != 0 {
                *step = step.saturating_add(1);
                if !matches!(self.turn, Whose::Network) {
                    *self
                        .case
                        .each
                        .entry(self.round)
                        .or_default()
                        .entry(("STEP".to_owned(), STEPS[bit as usize].to_owned()))
                        .or_default() += 1;
                }
            }
        }
    }

    fn touches(&mut self, _: Attempt, _: At, _: u32) {}
}

/// The file and the line of the call that returns to `back`, unless a library made it.
fn written_at(image: &Image, back: u32) -> Option<String> {
    let frames = image
        .symbolizer
        .frames(At::new(back.wrapping_sub(2)))
        .ok()?;
    frames.into_iter().find_map(|frame| {
        let by = writer(&path(frame.function.as_deref()?));
        let file = frame.file.filter(|_| by != Writer::Language)?;
        Some(format!("{file}:{}", frame.line.unwrap_or(0)))
    })
}

/// `case` of `image`, run and counted on a hart whose misaligned accesses are `misaligned`.
pub(crate) fn count(
    image: &Image,
    (at, case): (u32, &image::Case),
    misaligned: MisalignedAccess,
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
        Some(enters) => Behind::Chip(Box::new(Chip::new(image, (enters.chosen, at), &seen))),
    };
    let mut counting = Counting {
        image,
        seen: &seen,
        places: BTreeMap::new(),
        callers: Vec::new(),
        last: 0,
        counts: false,
        turn: Whose::Radio,
        case: Case {
            name: case.name.clone(),
            ..Case::default()
        },
        lines: BTreeSet::new(),
        placed: Lines::default(),
        written: Lines::default(),
        copying: None,
        round: (0, 0),
    };
    for _ in 0..MOST {
        match machine.run_watched(&mut port, &mut counting, 1) {
            End::Stopped {
                stop: Stop::Budget, ..
            } => {}
            End::Returned { .. } => return Ok(told(counting.case)),
            End::Stopped { pc, stop, .. } => {
                return Err(format!("{}: {stop:?} at {pc:?}", case.name).into());
            }
        }
        if image
            .enters
            .is_some_and(|enters| enters.over == machine.pc().get())
        {
            return Ok(told(counting.case));
        }
        if let (Some(enters), Behind::Chip(chip)) = (image.enters, &port)
            && machine.pc().get() == enters.lands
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
        if let (Some(enters), Behind::Chip(chip)) = (image.enters, &port) {
            let at = machine.pc().get();
            if at == enters.airs {
                chip.airs()?;
            }
            // The handler returns to who said that the MAC interrupts.
            if at == enters.interrupts && chip.interrupts() {
                machine.go_on_at(enters.interrupt);
            }
        }
        if Some(machine.pc().get()) == image.fails {
            return Err(format!("{} fails: {}", case.name, counting.stands(12)).into());
        }
        match seen.marked.take() {
            Some(of) if of >= 16 => counting.round.1 = of - 16,
            Some(1) => {
                counting.round = (0, 0);
                counting.counts = true;
                if let Behind::Chip(chip) = &port {
                    for count in &chip.accesses {
                        count.set(0);
                    }
                }
            }
            Some(3) => {
                counting.round.0 += 1;
                if counting.counts {
                    counting.case.rounds = counting.case.rounds.saturating_add(1);
                }
            }
            Some(of @ (4 | 5)) => {
                let [radio, network] = &mut counting.case.wakes;
                let wakes = if of == 4 { radio } else { network };
                if counting.counts {
                    *wakes = wakes.saturating_add(1);
                }
            }
            Some(6) => counting.turn = Whose::Network,
            Some(7) => counting.turn = Whose::Radio,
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
                of.engine.lines = of.engine.lines.saturating_add(lines);
                counting.placed.over(&mut of.placed);
                counting.written.over(&mut of.written);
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

/// MEASURE.
fn told(case: Case) -> Case {
    for round in case.each.keys() {
        let of = |v: u64| v as f64 / case.goes.max(1) as f64;
        let mut by = BTreeMap::<&str, u64>::new();
        for ((whose, _), n) in &case.each[round] {
            if whose == "STEP" {
                continue;
            }
            *by.entry(whose).or_default() += n;
        }
        let all: u64 = by.values().sum();
        eprintln!(
            "EACH\t{}\t{round:?}\t{:.0}\t{:?}",
            case.name,
            of(all),
            by.iter()
                .map(|(k, v)| (k, of(*v) as u64))
                .collect::<Vec<_>>()
        );
        let mut functions: Vec<_> = case.each[round].iter().collect();
        functions.sort_by_key(|(_, n)| std::cmp::Reverse(**n));
        for ((whose, name), n) in functions.into_iter().take(400) {
            eprintln!(
                "FN\t{}\t{round:?}\t{whose}\t{name}\t{:.0}",
                case.name,
                of(*n)
            );
        }
    }
    case
}
