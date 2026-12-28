//! The chain of calls that an exception ended, told from the addresses of code that the chip kept
//! of an interrupt's stack.
//!
//! An image has no frame pointer and no unwinding tables. What a function takes of the stack, and
//! where it lays its return address, stand in its first instructions, which the run's ELF has: from
//! `mepc` and `sp` up each frame says where the next return address lies. A kept address at that
//! very place is of the chain, every other one is what an older call left. The chain ends at the
//! entry of the interrupt that began the stack, or where it is cut, which it says.

use std::collections::BTreeMap;

use oer_analysis_elf::{Executable, classify::SectionFlags};
use oer_analysis_riscv_decode::{
    AccessKind, Extensions, FileSet, Flow, Input, Instruction, IntegerOp, LoadWidth, Memory,
    Operand, Reg, Register, Stack as PushPop, StackAccess, Width, decode, list_registers,
};
use oer_analysis_riscv_program::facts::declared_set;
use oer_portable_values_address_space::{Address, Image, Offset};
use oer_protocols_host_link_line::Code;
use oer_protocols_host_link_wire::CRASH_ADDRESSES;

use crate::functions::{Function, Functions, holder};

/// The runtime's entries of its interrupts, and the one way out of them, by whose code the frame
/// of an entry is known (`soc/espressif/family/platform/runtime/src/vectors.s`).
const ENTRY: &str = "_runtime_isr_h";
const EXIT: &str = "_runtime_isr_exit";
/// The handlers of the image's lines, each called by the entry of its line and by nothing else.
const HANDLER: &str = "__oer_interrupt_h";
/// The ends of a hart's interrupt stack are this, the hart's number and one of the two.
const STACK: &str = "__runtime_isr_stack_hart";
const BOTTOM: &str = "_bottom";
const TOP: &str = "_top";

/// `mepc`'s number. SOURCE: the RISC-V Privileged ISA, "Machine-Level CSRs".
const MEPC: u16 = 0x341;

/// The instructions of an image, and where its interrupt stacks lie.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Instructions {
    set: Extensions,
    stretches: Vec<(Address<Image>, Vec<u8>)>,
    /// From the first octet of each interrupt stack to its end.
    stacks: Vec<[Address<Image>; 2]>,
}

/// The registers that an exception found.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Trapped {
    pub mepc: Address<Image>,
    pub ra: Address<Image>,
    pub sp: Address<Image>,
}

/// An address of code that lay `above` the `sp` of an exception.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Kept {
    pub above: Offset,
    pub address: Address<Image>,
}

/// A step of the chain, from the function that trapped outwards.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Step {
    /// The call that returns to here.
    Called(Address<Image>),
    /// The code that an interrupt found running.
    Interrupted(Address<Image>),
}

/// How a chain ends.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum End {
    /// At the interrupt that began the stack: its last step is the code that it found running.
    Whole,
    /// In no function of the image.
    NoFunction,
    /// The first instructions of its last function do not say its frame.
    NoFrame,
    /// Its last function kept its return address nowhere, since what it called never returns.
    NoReturn,
    /// No address was kept where the next one lies: the stack was written over, or the function
    /// was entering or leaving.
    Missing,
    /// The chip kept as many as it can, and the next one lies above them.
    NotKept,
}

/// The chain of calls of an exception.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Chain {
    pub steps: Vec<Step>,
    pub end: End,
    /// The kept addresses that are of no step.
    pub older: usize,
}

/// What a function has of the stack at one of its instructions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Frame {
    size: Offset,
    /// Where its return address lies, below the `sp` that it was entered with; none while that
    /// is in `ra` still.
    saved: Option<Offset>,
}

/// What an interrupt's entry lays on the stack.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Entered {
    size: Offset,
    /// Where it keeps `mepc`, above its `sp`.
    mepc: Offset,
    /// Where it keeps `ra`, which a function that calls nobody returns by.
    ra: Offset,
}

impl Instructions {
    /// Of `executable`; none where it declares no instruction set that is read.
    pub(crate) fn of(executable: &Executable<'_>) -> Option<Self> {
        let Ok(FileSet::Declared(declared)) = declared_set(executable.contents()) else {
            return None;
        };
        let stretches = executable
            .sections()
            .filter(|section| SectionFlags(section.flags).executable())
            .filter_map(|section| {
                let start = Address::of_field("section address", section.address).ok()?;
                Some((start, section.data.to_vec()))
            })
            .collect();
        let end = |hart: u32, end| {
            let address = executable.address(&format!("{STACK}{hart}{end}"))?;
            Address::of_field("symbol address", address).ok()
        };
        let stacks = (0..)
            .map_while(|hart| Some([end(hart, BOTTOM)?, end(hart, TOP)?]))
            .collect();
        Some(Self {
            set: declared.set,
            stretches,
            stacks,
        })
    }

    /// The instructions from `start` on, each between its address and the next one's, up to one
    /// that does not decode.
    fn from(
        &self,
        start: Address<Image>,
    ) -> impl Iterator<Item = ([Address<Image>; 2], Instruction)> {
        let octets = self.stretches.iter().find_map(|(from, octets)| {
            let at = usize::try_from(start.checked_sub(*from)?.get()).ok()?;
            octets.get(at..).filter(|rest| !rest.is_empty())
        });
        let mut rest = octets.unwrap_or(&[]);
        let mut at = start;
        std::iter::from_fn(move || {
            let decoded = decode(rest, self.set).ok()?;
            let here = at;
            rest = rest.get(decoded.length().bytes()..)?;
            at = here.checked_add(decoded.length().into())?;
            Some(([here, at], decoded.instruction()))
        })
    }

    /// What the function that begins at `start` has of the stack before the instruction at `pc`:
    /// what its first instructions take, up to the first that leaves them.
    fn frame(&self, start: Address<Image>, pc: Address<Image>) -> Option<Frame> {
        let mut size = Offset::new(0);
        let mut saved = None;
        let mut constants = BTreeMap::new();
        let mut reached = start;
        for ([at, next], instruction) in self.from(start) {
            if at >= pc {
                break;
            }
            reached = next;
            match instruction.memory() {
                Memory::Stack(StackAccess {
                    list, adjustment, ..
                }) => {
                    if !matches!(instruction, Instruction::Zcmp(PushPop::Push { .. })) {
                        break;
                    }
                    // The list lies from the old `sp` down, `ra` the last.
                    let count = u32::try_from(list_registers(list).count()).ok()?;
                    saved = Some(size.checked_add(Offset::new(4).checked_mul(count)?)?);
                    size = size.checked_add(Offset::new(adjustment))?;
                    continue;
                }
                Memory::Access(access)
                    if access.base == Reg::SP
                        && saved.is_none()
                        && access.kind
                            == (AccessKind::Store {
                                from: Register::Integer(Reg::RA),
                                width: Width::Word,
                            }) =>
                {
                    let above = u32::try_from(access.displacement).ok()?;
                    saved = Some(size.checked_sub(Offset::new(above))?);
                }
                Memory::Access(_) | Memory::None => {}
            }
            if let Some(computed) = instruction.value().single() {
                let known = |input| match input {
                    Input::Immediate(value) => Some(value),
                    Input::Register(register) => constants.get(&register).copied(),
                    Input::Pc => Some(at.get()),
                };
                let right = known(computed.right);
                if computed.dest == Reg::SP && computed.left == Input::Register(Reg::SP) {
                    let taken = match computed.op {
                        IntegerOp::Add => right?.wrapping_neg(),
                        IntegerOp::Sub => right?,
                        _ => return None,
                    };
                    // One that gives it back leaves the function.
                    if taken.cast_signed() < 0 {
                        break;
                    }
                    size = size.checked_add(Offset::new(taken))?;
                } else {
                    match known(computed.left).zip(right) {
                        Some((left, right)) => {
                            constants.insert(computed.dest, computed.op.evaluate(left, right))
                        }
                        None => constants.remove(&computed.dest),
                    };
                }
            }
            // A way out before the frame is taken goes round it; behind it the frame stands.
            if size.get() > 0 && instruction.flow() != Flow::Next {
                return Some(Frame { size, saved });
            }
        }
        // What does not decode before `pc` may take more of the stack.
        (reached >= pc || size.get() > 0).then_some(Frame { size, saved })
    }

    /// The frame of an interrupt's entry, by the way out that begins at `exit`: the words that it
    /// loads for `mepc` and `ra`, and what it gives back to the stack.
    fn entered(&self, exit: Address<Image>) -> Option<Entered> {
        let mut loaded = BTreeMap::new();
        let mut mepc = None;
        for (_, instruction) in self.from(exit) {
            if let Memory::Access(access) = instruction.memory()
                && access.base == Reg::SP
                && let AccessKind::Load {
                    into: Register::Integer(into),
                    width: LoadWidth::Word,
                } = access.kind
            {
                loaded.insert(into, u32::try_from(access.displacement).ok()?);
            }
            if let Some(csr) = instruction.csr()
                && csr.csr == MEPC
                && let Operand::Register(from) = csr.source
            {
                mepc = loaded.get(&from).copied().map(Offset::new);
            }
            if let Some(computed) = instruction.value().single()
                && computed.dest == Reg::SP
                && computed.left == Input::Register(Reg::SP)
                && let Input::Immediate(size) = computed.right
            {
                return Some(Entered {
                    size: Offset::new(size),
                    mepc: mepc?,
                    ra: loaded.get(&Reg::RA).copied().map(Offset::new)?,
                });
            }
        }
        None
    }
}

/// Where the walk stands.
#[derive(Clone, Copy)]
struct Stands {
    pc: Address<Image>,
    /// The octet by which its function is found.
    within: Address<Image>,
    sp: Address<Image>,
    /// Its return address, where that may be in `ra` still.
    ra: Option<From>,
}

/// The chain of calls that `trapped` ended, by the addresses `kept` and by the first of `images`
/// whose interrupt stack that was, and the lines that tell it. None where that was of none.
pub fn calls(
    images: &[Functions],
    trapped: Trapped,
    kept: &[Kept],
) -> Option<(Chain, Vec<String>)> {
    images.iter().find_map(|image| {
        let chain = image.chain(trapped, kept, CRASH_ADDRESSES)?;
        let lines = image.told(&chain);
        Some((chain, lines))
    })
}

impl Functions {
    /// The chain of calls that `trapped` ended, by the addresses `kept`; `most` is how many the
    /// chip keeps. None where the image's instructions are not read, or `sp` lies on none of its
    /// interrupt stacks.
    pub fn chain(&self, trapped: Trapped, kept: &[Kept], most: usize) -> Option<Chain> {
        let instructions = self.instructions.as_ref()?;
        let [_, top] = *instructions
            .stacks
            .iter()
            .find(|[bottom, top]| (*bottom..*top).contains(&trapped.sp))?;
        let places: BTreeMap<_, _> = kept
            .iter()
            .filter_map(|one| Some((trapped.sp.checked_add(one.above)?, one.address)))
            .collect();
        let highest = places.last_key_value().map(|(place, _)| *place);
        let lost = |place| {
            if kept.len() >= most && highest.is_none_or(|highest| place > highest) {
                End::NotKept
            } else {
                End::Missing
            }
        };
        let entered = self
            .functions
            .iter()
            .find(|function| function.name == EXIT)
            .and_then(|exit| instructions.entered(exit.start));
        let mut steps = Vec::new();
        let mut of_the_chain = 0;
        let mut stands = Stands {
            pc: trapped.mepc,
            within: trapped.mepc,
            sp: trapped.sp,
            ra: Some(From::Ra(trapped.ra)),
        };
        let end = loop {
            let Some(function) = self.at(stands.within) else {
                break End::NoFunction;
            };
            let next = if function.name.starts_with(ENTRY) {
                interrupted(entered, stands.sp).ok_or(End::NoFrame)
            } else {
                called(instructions, entered, function, stands)
            };
            let next = match next {
                Ok(next) => next,
                Err(end) => break end,
            };
            let address = match next.from {
                From::Ra(ra) => ra,
                From::Stack(place) => match places.get(&place) {
                    Some(address) => {
                        of_the_chain += 1;
                        *address
                    }
                    None => break lost(place),
                },
            };
            steps.push(match next.by {
                By::Call => Step::Called(address),
                By::Interrupt { .. } => Step::Interrupted(address),
            });
            if next.sp >= top {
                break match next.by {
                    By::Interrupt { .. } => End::Whole,
                    By::Call => End::Missing,
                };
            }
            stands = Stands {
                pc: address,
                within: match next.by {
                    // A call that never returns is the last of its function.
                    By::Call => Address::new(address.get().wrapping_sub(1)),
                    By::Interrupt { .. } => address,
                },
                sp: next.sp,
                ra: match next.by {
                    By::Call => None,
                    By::Interrupt { ra } => Some(From::Stack(ra)),
                },
            };
        };
        Some(Chain {
            steps,
            end,
            older: kept.len().saturating_sub(of_the_chain),
        })
    }

    /// The lines that tell `chain`, each address by its function.
    pub fn told(&self, chain: &Chain) -> Vec<String> {
        let named = |code: Code| {
            holder(std::slice::from_ref(self), code).map_or_else(
                || "no function of the image".to_owned(),
                |held| held.to_string(),
            )
        };
        let mut lines: Vec<_> = chain
            .steps
            .iter()
            .map(|step| match step {
                Step::Called(to) => {
                    format!("called from {to:#010x}: {}", named(Code::Return(to.get())))
                }
                Step::Interrupted(at) => {
                    format!("interrupted {at:#010x}: {}", named(Code::At(at.get())))
                }
            })
            .collect();
        let end = match chain.end {
            End::Whole => "the chain is whole",
            End::NoFunction => "the chain is cut: its last address is in no function",
            End::NoFrame => "the chain is cut: its last function does not say its frame",
            End::NoReturn => {
                "the chain is cut: its last function called what never returns, and kept no way back"
            }
            End::Missing => "the chain is cut: no address lies where its next one would",
            End::NotKept => "the chain is cut: the chip kept no address so far up",
        };
        lines.push(format!(
            "{end}; {} addresses are of older calls",
            chain.older
        ));
        lines
    }
}

/// Where the next address of a chain is.
#[derive(Clone, Copy)]
enum From {
    Ra(Address<Image>),
    Stack(Address<Image>),
}

/// What led from the next function to this one.
enum By {
    Call,
    /// Whose entry keeps the `ra` of what it interrupted there.
    Interrupt {
        ra: Address<Image>,
    },
}

struct Next {
    from: From,
    by: By,
    /// The next function's `sp`.
    sp: Address<Image>,
}

/// The code that an interrupt found running, whose entry has its frame at `sp`.
fn interrupted(entered: Option<Entered>, sp: Address<Image>) -> Option<Next> {
    let entered = entered?;
    Some(Next {
        from: From::Stack(sp.checked_add(entered.mepc)?),
        by: By::Interrupt {
            ra: sp.checked_add(entered.ra)?,
        },
        sp: sp.checked_add(entered.size)?,
    })
}

/// The caller of `function`, which stands at `stands`.
fn called(
    instructions: &Instructions,
    entered: Option<Entered>,
    function: &Function,
    stands: Stands,
) -> Result<Next, End> {
    let frame = instructions
        .frame(function.start, stands.pc)
        .ok_or(End::NoFrame)?;
    let sp = stands.sp.checked_add(frame.size).ok_or(End::NoFrame)?;
    let from = match (frame.saved, stands.ra) {
        (Some(below), _) => From::Stack(sp.checked_sub_offset(below).ok_or(End::NoFrame)?),
        (None, Some(ra)) => ra,
        // Its caller is known all the same, and has nothing between them.
        (None, None) if function.name.starts_with(HANDLER) => {
            return interrupted(entered, sp).ok_or(End::NoFrame);
        }
        (None, None) => return Err(End::NoReturn),
    };
    Ok(Next {
        from,
        by: By::Call,
        sp,
    })
}

#[cfg(test)]
pub(crate) mod tests;
