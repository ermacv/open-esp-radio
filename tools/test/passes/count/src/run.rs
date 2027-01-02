//! A case of a program run on the evaluator, from its entry to its end, with what lies behind its bus. Who listens hears each
//! instruction and what the program marks.

use std::cell::Cell;

use oer_analysis_riscv_decode::Width;
use oer_analysis_riscv_execute::{
    A, Bus, C, Called, End, Loaded, M, Machine, Memory, Reg, Registers, Repeat, Runs, Stop, Stored,
    Watch, Zba, Zbb, Zbs, Zcb, Zcmp, Zicsr, Zifencei,
};
use oer_build_chip_facts::MisalignedAccess;
use oer_portable_values_address_space::Offset;

use crate::Result;
use crate::chip::Chip;
use crate::image::{self, At, Image};

/// The marks of a program: what is counted begins here, in the turn of another hart, and in that of the first.
pub(crate) const BEGINS: u32 = 1;
pub(crate) const OTHERS: u32 = 6;
pub(crate) const FIRSTS: u32 = 7;

/// Who listens to a run.
pub(crate) trait Listens: Watch {
    /// The program says `mark`; `chip` is what lies behind its bus, where that is a chip's devices. What is none of
    /// [`BEGINS`], [`OTHERS`], [`FIRSTS`] and of the events of its words ends a go.
    fn marked(&mut self, mark: u32, chip: Option<&Chip<'_>>) -> Result<()>;
    /// Where the program stands, for who reads why a case did not come to its end.
    fn stands(&self) -> String;
}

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
/// What the evaluator's bus saw at the last instruction.
#[derive(Default)]
pub(crate) struct Seen {
    /// A transfer: its target, and the return address then.
    pub(crate) called: Cell<Option<(u32, u32)>>,
    marked: Cell<Option<u32>>,
    /// The third argument then: the octets of a copy.
    pub(crate) octets: Cell<u32>,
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

/// `case` of `image` run to its end on a hart whose misaligned accesses are `misaligned`, with `seen` between its bus and `listener`.
///
/// # Errors
///
/// It does not come to its end, or it is left out ([`LeftOut`]).
pub(crate) fn run(
    image: &Image,
    case: &image::Case,
    misaligned: MisalignedAccess,
    seen: &Seen,
    listener: &mut impl Listens,
) -> Result<()> {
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
    let mut port = match image.enters {
        None => Behind::Model(Port {
            mark: image.mark,
            pauses: image.pauses(),
            seen,
        }),
        Some(enters) => Behind::Chip(Box::new(Chip::new(
            image,
            (enters.chosen, case.at),
            enters.aired,
            case.play.clone(),
            seen,
        ))),
    };
    let mut left = MOST;
    while left != 0 {
        match machine.run_watched(&mut port, listener, left) {
            End::Stopped {
                stop: Stop::Before | Stop::Budget,
                steps,
                ..
            } => left = left.saturating_sub(steps),
            End::Returned { .. } => return Ok(()),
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
            return Ok(());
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
            return Err(format!("{} fails: {}", case.name, listener.stands()).into());
        }
        if let Some(mark) = seen.marked.take() {
            let chip = match &port {
                Behind::Model(_) => None,
                Behind::Chip(chip) => Some(&**chip),
            };
            listener.marked(mark, chip)?;
        }
    }
    Err(format!(
        "{} does not end: {:?}, {}",
        case.name,
        machine.pc(),
        listener.stands()
    )
    .into())
}
