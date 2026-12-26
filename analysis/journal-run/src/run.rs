//! A function run by the evaluator over an image, its device accesses on a
//! journal over the caller's models.
//!
//! - A load or store at an address a journal memory holds is that
//!   memory's access, a word or a byte; a half-word is refused (the
//!   journal has none), and the run stops there.
//! - A load the machine names a repeat that changed nothing is a sample of
//!   a wait: it moves the run's time one
//!   microsecond before it reads, the models answer it, and the journal
//!   does not record it. The samples are counted, and their count is
//!   marked once, [`Mark::Samples`], before the next entry or at the run's
//!   end.
//! - A call to the hold the caller names, `a0` = n, is taken: it is marked
//!   [`Asked::Hold`](oer_portable_machine_model::Asked::Hold) and moves the run's time n microseconds. Its own code
//!   may read what no instruction of the set reads, such as the CPU's
//!   counter.
//! - A call to an answered address the caller names is taken: `a0` is
//!   given its answer, nothing is marked and no time moves. It stands for
//!   a function neither file defines, whose answer is a fact of the chip.
//! - Every other call runs as the image's code.

use std::collections::BTreeSet;

use oer_analysis_riscv_decode::Width;
use oer_analysis_riscv_execute::{
    Bus, C, Called, End, F, FRM, FReg, Loaded, M, Machine, Memory, Reg, Register, Registers,
    Repeat, Runs, Stop, Stored,
};
use oer_portable_machine_model::{Answers, EntryIndex, JournalLog, RunDuration};

use oer_analysis_riscv_model::CallAbi;

use crate::{image::Image, planes::Mark};
use oer_portable_values_address_space::{Address, Image as Space};

#[cfg(test)]
mod tests;

/// The set a function is run with: of F the few operations that the machine models.
const RUNS: Runs = Runs::base().with(M).with(C).with(F);

/// The journal's width of a machine's access: a half is refused before.
const fn journal_width(width: Width) -> oer_portable_machine_model::Width {
    match width {
        Width::Byte => oer_portable_machine_model::Width::Byte,
        Width::Half | Width::Word => oer_portable_machine_model::Width::Word,
    }
}

/// The address a return to ends the run at: one no segment holds.
const SENTINEL: Address<Space> = Address::new(0xffff_fff0);

/// The most instructions one run makes.
pub const BUDGET: u64 = 10_000_000;

/// The callee-saved registers the entry gives named values, checked after
/// the return: the psABI's (`CallAbi::callee_saved`, `sp` first). The
/// unallocatable ones (`gp`, `tp`) are the image's, not the entry's.
fn saved() -> impl Iterator<Item = Reg> {
    let saved = CallAbi::RiscvInteger.callee_saved();
    Reg::every()
        .into_iter()
        .filter(move |register| saved.contains(register))
}

/// The value the entry gives callee-saved register `x<n>`, but `sp`.
const fn saved_value(register: Reg) -> u32 {
    0x5eed_0000 | (register.number() as u32)
}

/// The float registers a callee saves, `fs0` to `fs11` (the psABI of `ilp32f`): given the same
/// values, which are no function's own.
fn saved_floats() -> impl Iterator<Item = FReg> {
    FReg::every()
        .into_iter()
        .filter(|register| matches!(register.number(), 8 | 9 | 18..=27))
}

/// The value the entry gives callee-saved float register `f<n>`.
const fn saved_float(register: FReg) -> u32 {
    0x5eed_f000 | (register.number() as u32)
}

/// A callee-saved register the function did not restore.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Clobbered {
    pub register: Register,
    pub given: u32,
    pub returned: Option<u32>,
}

/// How a run ended.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Ended {
    /// It returned, every callee-saved register as given.
    Returned { steps: u64 },
    /// It returned with these callee-saved registers changed: the ABI is
    /// broken, a finding.
    Clobbered {
        steps: u64,
        registers: Vec<Clobbered>,
    },
    /// It stopped before its return.
    Stopped {
        pc: Address<Space>,
        stop: Stop,
        steps: u64,
    },
    /// The machine could not be made: the sentinel lies in a segment.
    Unmade,
}

/// How a call that a run takes is answered.
#[derive(Clone, Copy, Debug)]
pub enum Answered {
    /// `a0` holds this.
    By(u32),
    /// The registers hold what this makes of them: a function of its arguments alone, which the
    /// caller computes. `None` where it lacks one: its own code runs, and stops at the read.
    Computed(fn(&Registers) -> Option<Registers>),
}

/// The calls a run takes instead of running them.
#[derive(Clone, Copy, Debug)]
pub struct Calls<'c> {
    /// The first address of the function whose calls are holds.
    pub hold: Option<Address<Space>>,
    /// Each address whose call returns, with how it is answered.
    pub answered: &'c [(Address<Space>, Answered)],
    /// The extents (each function's first address and the one past its
    /// end) of the functions whose own calls are marked ([`Mark::Called`]):
    /// a call whose return address lies in one of them.
    pub marked: &'c [(Address<Space>, Address<Space>)],
    /// The first address of the function whose calls are spans of the kind
    /// "same result": a call to it is marked [`Mark::SpanBegan`], its return
    /// [`Mark::SpanEnded`].
    pub span: Option<Address<Space>>,
    /// The first address of each function a pair of the caller's holds:
    /// a call to it is marked [`Mark::PairedBegan`], its return
    /// [`Mark::PairedEnded`], so that a parting is placed in it.
    pub paired: &'c [Address<Space>],
    /// The first address of each weak function the product's link
    /// replaces by its own, with its name: a call to it is marked
    /// [`Mark::Overridden`], and its own code runs.
    pub overridden: &'c [(Address<Space>, &'static str)],
    /// The first address of each weak function of the linked archive
    /// ([`Image::weak`]): the run tells which it called ([`Run::weak`]).
    pub weak: &'c [Address<Space>],
}

/// The run's bus onto a journal.
struct JournalBus<'l, A: Answers, F: FnMut(Mark, &A)> {
    log: &'l JournalLog<A, Mark>,
    calls: Calls<'l>,
    /// Called with each span's edge, once its mark is made, and the
    /// models' answers: what the caller takes of the models' state there.
    at_edge: &'l mut F,
    /// The entries the run made.
    entries: EntryIndex,
    /// The samples counted since the last entry: reads that repeated a load
    /// that changed nothing, answered and not recorded.
    samples: u32,
    /// The address of the last read recorded, while no other entry
    /// followed it: the word a sample must read to be that read's.
    waited: Option<Address<Space>>,
    /// The address each run of entries was made from, with the index of
    /// the entry it begins at; the report names its function.
    labels: Vec<(EntryIndex, Address<Space>)>,
    /// The return into each marked function of the call last marked from
    /// it, in the order of `marked`, while
    /// no transfer went back into that function.
    marked_return: Vec<Option<Address<Space>>>,
    /// The return address of the span's call, while it runs.
    span_return: Option<Address<Space>>,
    /// The paired function called and that call's return address, while
    /// it runs.
    paired_return: Option<(Address<Space>, Address<Space>)>,
    /// The archive's weak functions the run called.
    weak: BTreeSet<Address<Space>>,
}

impl<'l, A: Answers, F: FnMut(Mark, &A)> JournalBus<'l, A, F> {
    /// The bus onto `log`, taking `calls`, telling `at_edge` each span's
    /// edge.
    fn new(log: &'l JournalLog<A, Mark>, calls: Calls<'l>, at_edge: &'l mut F) -> Self {
        Self {
            log,
            calls,
            at_edge,
            entries: EntryIndex::new(0),
            samples: 0,
            waited: None,
            labels: Vec::new(),
            marked_return: vec![None; calls.marked.len()],
            span_return: None,
            paired_return: None,
            weak: BTreeSet::new(),
        }
    }

    /// The samples counted since the last entry, marked as one entry
    /// before the next.
    fn flush(&mut self) {
        if self.samples > 0 {
            let samples = core::mem::take(&mut self.samples);
            self.mark(Mark::Samples(samples));
        }
    }

    /// The next entry is made from `pc`.
    fn label(&mut self, pc: Address<Space>) {
        if self.labels.last().is_none_or(|&(_, last)| last != pc) {
            self.labels.push((self.entries, pc));
        }
    }

    fn mark(&mut self, mark: Mark) {
        self.log.mark(mark);
        self.entries = self.entries.next();
    }

    /// A span's edge marked, then told to the caller with the models.
    fn edge(&mut self, mark: Mark) {
        self.flush();
        self.waited = None;
        self.mark(mark);
        (self.at_edge)(mark, self.log.answers());
    }
}

impl<A: Answers, F: FnMut(Mark, &A)> Bus for JournalBus<'_, A, F> {
    /// The rounding mode alone: to nearest, ties to even, as a program begins and as nothing in
    /// a vendor's library changes it.
    fn read_csr(&mut self, csr: u16, _: Address<Space>) -> Option<u32> {
        (csr == FRM).then_some(0)
    }

    fn load(
        &mut self,
        address: Address<Space>,
        width: Width,
        pc: Address<Space>,
        repeat: Repeat,
    ) -> Loaded {
        // The journal's blocks lie at the host's addresses the caller placed
        // them at: the image's word is the host's address.
        let Some((memory, offset)) = self.log.block_at(address) else {
            return Loaded::NotMine;
        };
        if width == Width::Half {
            return Loaded::Refused;
        }
        if repeat == Repeat::Unchanged && self.waited == Some(address) {
            // A sample of a wait: its time moves, the models answer it, and
            // it is counted, not recorded.
            self.log.time().advance(1);
            self.samples = self.samples.saturating_add(1);
            return Loaded::Value(self.log.sample_at(memory, offset, journal_width(width)));
        }
        self.flush();
        self.label(pc);
        self.waited = Some(address);
        let value = self.log.read_at(memory, offset, journal_width(width));
        self.entries = self.entries.next();
        Loaded::Value(value)
    }

    fn store(
        &mut self,
        address: Address<Space>,
        width: Width,
        value: u32,
        pc: Address<Space>,
    ) -> Stored {
        let Some((memory, offset)) = self.log.block_at(address) else {
            return Stored::NotMine;
        };
        if width == Width::Half {
            return Stored::Refused;
        }
        self.flush();
        self.waited = None;
        self.label(pc);
        self.log
            .write_at(memory, offset, journal_width(width), value);
        self.entries = self.entries.next();
        Stored::Done
    }

    fn call(&mut self, target: Address<Space>, registers: &mut Registers) -> Called {
        if self.calls.weak.contains(&target) {
            self.weak.insert(target);
        }
        // A span is a call of its function to that call's return: the bus
        // sees every transfer, the call's link written, and the return is
        // the transfer back to that link.
        match (self.calls.span, self.span_return) {
            (Some(entry), None) if target == entry => {
                if let Some(back) = registers.get(Reg::RA) {
                    self.span_return = Some(Address::new(back));
                    self.edge(Mark::SpanBegan);
                }
            }
            (Some(_), Some(back)) if target == back => {
                self.span_return = None;
                self.edge(Mark::SpanEnded);
            }
            _ => {}
        }
        // A paired function's call, as a span's: to that call's return.
        match self.paired_return {
            None if self.calls.paired.contains(&target) => {
                if let Some(back) = registers.get(Reg::RA) {
                    self.paired_return = Some((target, Address::new(back)));
                    self.flush();
                    self.mark(Mark::PairedBegan(target));
                }
            }
            Some((entry, back)) if target == back => {
                self.paired_return = None;
                self.flush();
                self.mark(Mark::PairedEnded(entry));
            }
            _ => {}
        }
        for (index, &(start, end)) in self.calls.marked.iter().enumerate() {
            // The bus sees every transfer, its link written: a call of a
            // marked function links a return into it and leaves it; the
            // callee's own jumps keep that return, and its calls link
            // another. A transfer back into the function ends the callee.
            let last = self.marked_return.get(index).copied().flatten();
            match registers.get(Reg::RA).map(Address::new) {
                _ if (start..end).contains(&target) => {
                    if let Some(slot) = self.marked_return.get_mut(index) {
                        *slot = None;
                    }
                }
                Some(back) if (start..end).contains(&back) && last != Some(back) => {
                    if let Some(slot) = self.marked_return.get_mut(index) {
                        *slot = Some(back);
                    }
                    self.flush();
                    self.waited = None;
                    self.mark(Mark::Called(target));
                }
                _ => {}
            }
        }
        if let Some(&(_, name)) = self.calls.overridden.iter().find(|&&(at, _)| at == target) {
            self.flush();
            self.waited = None;
            self.mark(Mark::Overridden(name));
        }
        if let Some(&(_, answer)) = self.calls.answered.iter().find(|&&(at, _)| at == target) {
            match answer {
                Answered::By(value) => registers.set(Reg::A0, value),
                Answered::Computed(compute) => {
                    let Some(computed) = compute(registers) else {
                        return Called::NotTaken;
                    };
                    *registers = computed;
                }
            }
            return Called::Taken;
        }
        if Some(target) != self.calls.hold {
            return Called::NotTaken;
        }
        let Some(micros) = registers.get(Reg::A0) else {
            // Its argument unset: its own code runs, and stops at the read.
            return Called::NotTaken;
        };
        self.flush();
        self.waited = None;
        if let Some(caller) = registers.get(Reg::RA) {
            // The call's own address: the link less the two bytes of a
            // compressed call, the machine's word.
            self.label(Address::new(caller.wrapping_sub(2)));
        }
        // The argument register's word: the hold's microseconds.
        self.log.held(RunDuration::from_micros(u64::from(micros)));
        self.entries = self.entries.next();
        Called::Taken
    }
}

/// What a run left: how it ended and the address each run of its entries
/// was made from, with the index of the entry it begins at.
pub struct Run {
    pub ended: Ended,
    /// What `a0` held at the return; none where the run did not return or
    /// left the register undefined.
    pub answer: Option<u32>,
    pub labels: Vec<(EntryIndex, Address<Space>)>,
    /// The first address of each weak function of the linked archive the run
    /// called: another link may run another definition there.
    pub weak: BTreeSet<Address<Space>>,
}

/// Run the function at `entry` of `image` with `arguments` in its
/// argument registers on `log`, whose memories the caller placed, taking
/// `calls`: each call to the hold is a hold of `a0` microseconds, each
/// answered call returns its answer, and each span's edge is told to
/// `at_edge` with the models' answers once its mark is made.
pub fn run<A: Answers>(
    image: &Image,
    entry: Address<Space>,
    arguments: &[(Reg, u32)],
    calls: Calls<'_>,
    log: &JournalLog<A, Mark>,
    at_edge: &mut impl FnMut(Mark, &A),
) -> Run {
    run_on(
        image,
        image.memory.clone(),
        (entry, arguments),
        calls,
        log,
        at_edge,
    )
    .0
}

/// A call a run makes: the function's first address and its arguments.
pub type Call<'a> = (Address<Space>, &'a [(Reg, u32)]);

/// The second of two entries run in one machine.
pub struct Second {
    /// Its run; its weak functions are every entry's so far.
    pub run: Run,
    /// The journal's entries the first made: the second's begin after them.
    pub begins: usize,
    /// The memory it left.
    pub left: Memory,
}

/// Run `first` of `image` (its address and its arguments), then, once it
/// returned, each of `between` in order and `second`, from the memory the
/// one before left, on the one `log`, whose models keep what the entries
/// before wrote: the second's address, and its arguments as `arguments`
/// reads them from that memory (an argument it cannot read is left unset).
/// Each entry starts with the stack's top and the callee-saved registers as
/// [`run`] gives them. No second run where the first did not return; an
/// entry of `between` that does not return is the second, which does not
/// run.
pub fn run_after<A: Answers>(
    image: &Image,
    first: Call<'_>,
    between: &[Call<'_>],
    (second, arguments): (Address<Space>, impl FnOnce(&Memory) -> Vec<(Reg, u32)>),
    calls: Calls<'_>,
    log: &JournalLog<A, Mark>,
    at_edge: &mut impl FnMut(Mark, &A),
) -> (Run, Option<Second>) {
    let (ran, mut memory) = run_on(image, image.memory.clone(), first, calls, log, at_edge);
    let Ended::Returned { .. } = ran.ended else {
        return (ran, None);
    };
    let mut weak = ran.weak.clone();
    for &entry in between {
        let begins = log.entries().len();
        let (mut then, left) = run_on(image, memory, entry, calls, log, at_edge);
        weak.append(&mut then.weak);
        then.weak.clone_from(&weak);
        let Ended::Returned { .. } = then.ended else {
            return (
                ran,
                Some(Second {
                    run: then,
                    begins,
                    left,
                }),
            );
        };
        memory = left;
    }
    let begins = log.entries().len();
    let arguments = arguments(&memory);
    let (mut then, left) = run_on(image, memory, (second, &arguments), calls, log, at_edge);
    then.weak.append(&mut weak);
    (
        ran,
        Some(Second {
            run: then,
            begins,
            left,
        }),
    )
}

/// Run `entry` (its address and its arguments) over `memory`, `image`'s
/// stack's top its `sp`, and give the memory the run left.
fn run_on<A: Answers, F: FnMut(Mark, &A)>(
    image: &Image,
    memory: Memory,
    (entry, arguments): Call<'_>,
    calls: Calls<'_>,
    log: &JournalLog<A, Mark>,
    at_edge: &mut F,
) -> (Run, Memory) {
    let mut bus = JournalBus::new(log, calls, at_edge);
    let mut machine = match Machine::new(memory, entry, SENTINEL, RUNS) {
        Ok(machine) => machine,
        Err(_) => {
            return (
                Run {
                    ended: Ended::Unmade,
                    answer: None,
                    labels: bus.labels,
                    weak: bus.weak,
                },
                image.memory.clone(),
            );
        }
    };
    for register in saved() {
        let value = if register == Reg::SP {
            image.stack_top.get()
        } else {
            saved_value(register)
        };
        machine.registers_mut().set(register, value);
    }
    for register in saved_floats() {
        machine
            .registers_mut()
            .set_float(register, saved_float(register));
    }
    for &(register, value) in arguments {
        machine.registers_mut().set(register, value);
    }
    let end = machine.run(&mut bus, BUDGET);
    // The samples of a wait the run ended in.
    bus.flush();
    let answer = match &end {
        End::Returned { registers, .. } => registers.get(Reg::A0),
        End::Stopped { .. } => None,
    };
    let ended = match end {
        End::Returned { registers, steps } => {
            let floats = saved_floats().filter_map(|register| {
                let (given, returned) = (saved_float(register), registers.get_float(register));
                (returned != Some(given)).then_some(Clobbered {
                    register: Register::Float(register),
                    given,
                    returned,
                })
            });
            let clobbered: Vec<Clobbered> = saved()
                .filter_map(|register| {
                    let given = if register == Reg::SP {
                        image.stack_top.get()
                    } else {
                        saved_value(register)
                    };
                    let returned = registers.get(register);
                    (returned != Some(given)).then_some(Clobbered {
                        register: Register::Integer(register),
                        given,
                        returned,
                    })
                })
                .chain(floats)
                .collect();
            if clobbered.is_empty() {
                Ended::Returned { steps }
            } else {
                Ended::Clobbered {
                    steps,
                    registers: clobbered,
                }
            }
        }
        End::Stopped { pc, stop, steps } => Ended::Stopped { pc, stop, steps },
    };
    (
        Run {
            ended,
            answer,
            labels: bus.labels,
            weak: bus.weak,
        },
        machine.memory().clone(),
    )
}
