//! Zcmp: the 16-bit stack forms and moves of quadrant 2's funct3 101, the
//! space C's map gives C.FSDSP.
//!
//! SOURCE: <https://docs.riscv.org/reference/isa/unpriv/zc.html>, "Zcmp".
use crate::Extension;
use crate::effects::{Direction, Memory, Registers, StackAccess};
use crate::extensions::Classified;
use crate::flow::Flow;
use crate::value::{Computation, Value};
use crate::{Instruction, IntegerOp, Reg, register_name};
use core::fmt;
use oer_portable_values_bounded::bits::U8;

/// A Zcmp form: the stack forms have no 32-bit counterpart.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Stack {
    /// `cm.push`: store the listed registers below `sp`, then lower `sp`.
    Push { list: RegisterList, adjustment: u32 },
    /// `cm.pop`, `cm.popret` and `cm.popretz`: raise `sp` after loading the
    /// listed registers; the returning forms zero `a0` when asked and return
    /// through `ra`.
    Pop {
        list: RegisterList,
        adjustment: u32,
        ret: Option<bool>,
    },
    /// `cm.mvsa01`: two saved registers take `a0` and `a1`.
    MoveToSaved { first: Reg, second: Reg },
    /// `cm.mva01s`: `a0` and `a1` take two saved registers.
    MoveFromSaved { first: Reg, second: Reg },
}

impl Stack {
    /// Where control goes after the form: `cm.popret` and `cm.popretz`
    /// return through `ra`.
    pub const fn flow(self) -> Flow {
        match self {
            Self::Pop { ret: Some(_), .. } => Flow::Return { through: Reg::RA },
            Self::Push { .. }
            | Self::Pop { ret: None, .. }
            | Self::MoveToSaved { .. }
            | Self::MoveFromSaved { .. } => Flow::Next,
        }
    }
}

impl Stack {
    /// The registers the form writes.
    ///
    /// SOURCE: the unprivileged ISA, Zcmp: `cm.push` lowers `sp`; `cm.pop`
    /// loads its list and raises `sp`, `cm.popretz` also zeroes `a0`, and
    /// the returning forms write no register by their jump; `cm.mvsa01`
    /// writes its two saved registers, `cm.mva01s` `a0` and `a1`.
    pub fn writes(self) -> Registers {
        let sp = Registers::integer(Reg::SP);
        match self {
            Self::Push { .. } => sp,
            Self::Pop { list, ret, .. } => {
                let zeroed = match ret {
                    Some(true) => Registers::integer(Reg::A0),
                    Some(false) | None => Registers::NONE,
                };
                list_registers(list)
                    .map(Registers::integer)
                    .fold(sp.union(zeroed), Registers::union)
            }
            Self::MoveToSaved { first, second } => {
                Registers::integer(first).union(Registers::integer(second))
            }
            Self::MoveFromSaved { .. } => {
                Registers::integer(Reg::A0).union(Registers::integer(Reg::A1))
            }
        }
    }

    /// The registers the form reads.
    ///
    /// SOURCE: the unprivileged ISA, Zcmp: `cm.push` stores its list below
    /// `sp`; `cm.pop` and the returning pops load from `sp`; `cm.mvsa01`
    /// moves `a0` and `a1` into its two saved registers, `cm.mva01s` its
    /// two saved registers into `a0` and `a1`.
    pub fn reads(self) -> Registers {
        let sp = Registers::integer(Reg::SP);
        match self {
            Self::Push { list, .. } => list_registers(list)
                .map(Registers::integer)
                .fold(sp, Registers::union),
            Self::Pop { .. } => sp,
            Self::MoveToSaved { .. } => {
                Registers::integer(Reg::A0).union(Registers::integer(Reg::A1))
            }
            Self::MoveFromSaved { first, second } => {
                Registers::integer(first).union(Registers::integer(second))
            }
        }
    }

    /// The form's memory accesses: the stack forms' list, the moves none.
    pub const fn memory(self) -> Memory {
        match self {
            Self::Push { list, adjustment } => Memory::Stack(StackAccess {
                list,
                adjustment,
                direction: Direction::Push,
            }),
            Self::Pop {
                list, adjustment, ..
            } => Memory::Stack(StackAccess {
                list,
                adjustment,
                direction: Direction::Pop,
            }),
            Self::MoveToSaved { .. } | Self::MoveFromSaved { .. } => Memory::None,
        }
    }
}

/// The saved registers `s0`..`s11`, in their order.
const SAVED: [Reg; 12] = [
    Reg::constant::<8>(),
    Reg::constant::<9>(),
    Reg::constant::<18>(),
    Reg::constant::<19>(),
    Reg::constant::<20>(),
    Reg::constant::<21>(),
    Reg::constant::<22>(),
    Reg::constant::<23>(),
    Reg::constant::<24>(),
    Reg::constant::<25>(),
    Reg::constant::<26>(),
    Reg::constant::<27>(),
];

/// Zcmp's three-bit saved-register field at bit `AT`: `s0`..`s7`.
fn saved_prime<const AT: u32>(word: u32) -> Reg {
    match U8::<3>::field_u32::<AT>(word).get() {
        0 => Reg::constant::<8>(),
        1 => Reg::constant::<9>(),
        2 => Reg::constant::<18>(),
        3 => Reg::constant::<19>(),
        4 => Reg::constant::<20>(),
        5 => Reg::constant::<21>(),
        6 => Reg::constant::<22>(),
        _ => Reg::constant::<23>(),
    }
}

/// The registers a Zcmp stack form stores or loads: `ra` alone, or `ra` and
/// the saved registers from `s0` to the one the variant names. No list ends
/// at `s10`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum RegisterList {
    Ra,
    S0,
    S1,
    S2,
    S3,
    S4,
    S5,
    S6,
    S7,
    S8,
    S9,
    S11,
}

impl RegisterList {
    /// The list the four-bit `rlist` field of `word` names; the values
    /// below 4 name none.
    const fn of(word: u32) -> Option<Self> {
        Some(match U8::<4>::field_u32::<4>(word).get() {
            4 => Self::Ra,
            5 => Self::S0,
            6 => Self::S1,
            7 => Self::S2,
            8 => Self::S3,
            9 => Self::S4,
            10 => Self::S5,
            11 => Self::S6,
            12 => Self::S7,
            13 => Self::S8,
            14 => Self::S9,
            15 => Self::S11,
            _ => return None,
        })
    }

    /// The saved registers the list names besides `ra`.
    const fn saved(self) -> usize {
        match self {
            Self::Ra => 0,
            Self::S0 => 1,
            Self::S1 => 2,
            Self::S2 => 3,
            Self::S3 => 4,
            Self::S4 => 5,
            Self::S5 => 6,
            Self::S6 => 7,
            Self::S7 => 8,
            Self::S8 => 9,
            Self::S9 => 10,
            Self::S11 => 12,
        }
    }

    /// The stack adjustment of the list with the two-bit `spimm` field of
    /// `word`: the frame the registers need, rounded to the 16-byte stack
    /// alignment, and up to three further 16-byte blocks.
    const fn adjustment(self, word: u32) -> u32 {
        let [none, one, two, three] = match self {
            Self::Ra | Self::S0 | Self::S1 | Self::S2 => [16, 32, 48, 64],
            Self::S3 | Self::S4 | Self::S5 | Self::S6 => [32, 48, 64, 80],
            Self::S7 | Self::S8 | Self::S9 => [48, 64, 80, 96],
            Self::S11 => [64, 80, 96, 112],
        };
        match U8::<2>::field_u32::<2>(word).get() {
            0 => none,
            1 => one,
            2 => two,
            _ => three,
        }
    }

    /// The assembler's register-list syntax.
    const fn name(self) -> &'static str {
        match self {
            Self::Ra => "{ra}",
            Self::S0 => "{ra, s0}",
            Self::S1 => "{ra, s0-s1}",
            Self::S2 => "{ra, s0-s2}",
            Self::S3 => "{ra, s0-s3}",
            Self::S4 => "{ra, s0-s4}",
            Self::S5 => "{ra, s0-s5}",
            Self::S6 => "{ra, s0-s6}",
            Self::S7 => "{ra, s0-s7}",
            Self::S8 => "{ra, s0-s8}",
            Self::S9 => "{ra, s0-s9}",
            Self::S11 => "{ra, s0-s11}",
        }
    }
}

/// Registers of a Zcmp list in the order the specification stores them from
/// the top of the frame down: the last saved register first, `ra` last.
pub fn list_registers(list: RegisterList) -> impl Iterator<Item = Reg> {
    SAVED
        .into_iter()
        .take(list.saved())
        .rev()
        .chain(core::iter::once(Reg::RA))
}

/// How a 16-bit `word` falls into Zcmp's space: none outside it; inside, a
/// form or reserved (Zcmt's table jumps, in the same space, are asked
/// first: [`crate::zcmt`]).
pub(crate) fn half(word: u32) -> Option<Classified> {
    if (
        U8::<2>::field_u32::<0>(word).get(),
        U8::<3>::field_u32::<13>(word).get(),
    ) != (2, 5)
    {
        return None;
    }
    let zcmp = |stack| Classified::Found(Instruction::Zcmp(stack), Extension::Zcmp.set());
    let frame = RegisterList::of(word).map(|list| (list, list.adjustment(word)));
    let stack = |form: Option<Stack>| form.map_or(Classified::Reserved, zcmp);
    let pop = |ret| {
        stack(frame.map(|(list, adjustment)| Stack::Pop {
            list,
            adjustment,
            ret,
        }))
    };
    Some(
        match (
            U8::<5>::field_u32::<8>(word).get(),
            U8::<6>::field_u32::<10>(word).get(),
            U8::<2>::field_u32::<5>(word).get(),
        ) {
            (0b11000, ..) => {
                stack(frame.map(|(list, adjustment)| Stack::Push { list, adjustment }))
            }
            (0b11010, ..) => pop(None),
            (0b11100, ..) => pop(Some(true)),
            (0b11110, ..) => pop(Some(false)),
            (_, 0b101011, 1)
                if U8::<3>::field_u32::<7>(word).get() != U8::<3>::field_u32::<2>(word).get() =>
            {
                zcmp(Stack::MoveToSaved {
                    first: saved_prime::<7>(word),
                    second: saved_prime::<2>(word),
                })
            }
            (_, 0b101011, 3) => zcmp(Stack::MoveFromSaved {
                first: saved_prime::<7>(word),
                second: saved_prime::<2>(word),
            }),
            _ => Classified::Reserved,
        },
    )
}

impl fmt::Display for Stack {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Stack::Push { list, adjustment } => {
                write!(f, "cm.push {}, -{adjustment}", list.name())
            }
            Stack::Pop {
                list,
                adjustment,
                ret,
            } => {
                let kind = match ret {
                    None => "cm.pop",
                    Some(false) => "cm.popret",
                    Some(true) => "cm.popretz",
                };
                write!(f, "{kind} {}, {adjustment}", list.name())
            }
            Stack::MoveToSaved { first, second } => write!(
                f,
                "cm.mvsa01 {}, {}",
                register_name(first),
                register_name(second)
            ),
            Stack::MoveFromSaved { first, second } => write!(
                f,
                "cm.mva01s {}, {}",
                register_name(first),
                register_name(second)
            ),
        }
    }
}

impl Stack {
    /// What the form computes into registers, in its order; the loads and
    /// stores of its list are its memory ([`Stack::memory`]).
    ///
    /// SOURCE: the RISC-V Code Size Reduction (Zc) specification v1.0,
    /// Zcmp, the pseudo-code of each instruction: `cm.push` ends with
    /// `sp -= stack_adj`; `cm.pop` with `sp += stack_adj`, which
    /// `cm.popretz` precedes with `li a0, 0`; `cm.mvsa01 r1s', r2s'` is
    /// `x[r1s'] = x[10]; x[r2s'] = x[11]` and `cm.mva01s r1s', r2s'`
    /// `x[10] = x[r1s']; x[11] = x[r2s']`.
    pub fn value(self) -> Value {
        // `sp` moved by `by`, a two's-complement immediate as `addi` holds
        // it.
        let move_sp = |by| Computation::immediate(IntegerOp::Add, Reg::SP, Reg::SP, by);
        match self {
            Self::Push { adjustment, .. } => Value::One(move_sp(adjustment.wrapping_neg())),
            Self::Pop {
                adjustment,
                ret: Some(true),
                ..
            } => Value::Two(Computation::copy(Reg::A0, Reg::ZERO), move_sp(adjustment)),
            Self::Pop { adjustment, .. } => Value::One(move_sp(adjustment)),
            Self::MoveToSaved { first, second } => Value::Two(
                Computation::copy(first, Reg::A0),
                Computation::copy(second, Reg::A1),
            ),
            Self::MoveFromSaved { first, second } => Value::Two(
                Computation::copy(Reg::A0, first),
                Computation::copy(Reg::A1, second),
            ),
        }
    }
}
