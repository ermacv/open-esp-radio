#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]
//! The HIL hart extensions service: one case of an ISA extension the chip
//! facts name, run on the S31's hart 1 under the probe's own trap handler,
//! and what the case left.
//!
//! The image (`esp32s31-hart-extensions`) runs a case as the host asks and
//! answers with its [`Record`]; the host program holds each case's name,
//! its expectation and the verdict. The marks below are the values the
//! cases' assembly loads (as `const` operands) and the host expects back.

use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

/// The value a case loads into `s0` before its instruction.
pub const S0_MARK: u32 = 0x5a00_0008;
/// The value a case loads into `s1`.
pub const S1_MARK: u32 = 0x5a00_0009;
/// The value a case loads into `s2`.
pub const S2_MARK: u32 = 0x5a00_0012;
/// The value a case loads into `ra` before a push.
pub const RA_MARK: u32 = 0x5a00_0001;
/// What the returning pops' callee leaves in `a0` before its pop.
pub const CALLEE_A0: u32 = 0x1234;
/// The word whose byte 1 `c.lbu` reads.
pub const LBU_WORD: u32 = 0x1122_3344;
/// What the `cm.jt` target writes.
pub const JT_MARK: u32 = 0x6a;
/// What the `cm.jalt` target writes.
pub const JALT_MARK: u32 = 0x6b;
/// `mstatus.MIE` (privileged ISA, `mstatus`).
pub const MSTATUS_MIE: u32 = 1 << 3;

oer_protocols_hil_protocol::messages! {
    endpoint RunCase = "hart-extensions/run-case" => Ran;
    topic Ran = "hart-extensions/ran";
}

/// Run one case on hart 1.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct RunCase {
    pub case: Case,
}

/// One case: one extension's instruction, or the order or masking a
/// sibling chip's flag names. Each runs with `mstatus.MIE` clear but where
/// it says otherwise.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Case {
    /// `csrr misa`: the value is `misa`.
    Misa,
    /// Zba `sh1add` of 3 and 5: the value is the sum.
    Zba,
    /// Zbb `clz` of `0x10000`: the value is the count.
    Zbb,
    /// Zbs `bset` of bit 31 in zero: the value is the word.
    Zbs,
    /// Zcb `c.mul` of 7 and 6: the value is the product.
    ZcbMul,
    /// Zcb `c.lbu` of byte 1 of [`LBU_WORD`]: the value is the byte.
    ZcbLbu,
    /// `cm.push {ra, s0-s2}, -16`, its four words read at `sp + 0, 4, 8,
    /// 12` into the record's words, then `cm.pop` back: the value is 1 when
    /// the pop restored the three registers and `sp`.
    Push,
    /// A callee's `cm.popret {ra, s0}, 16`: the value is its `a0`, word 0
    /// the caller's `s0` after the return.
    PopRet,
    /// A callee's `cm.popretz {ra, s0}, 16` over `a0` = [`CALLEE_A0`]: as
    /// [`Self::PopRet`].
    PopRetZ,
    /// `cm.mva01s s0, s1`: words 0 and 1 are `a0` and `a1`.
    MoveToArguments,
    /// `cm.mvsa01 s0, s1`: words 0 and 1 are `s0` and `s1`.
    MoveToSaved,
    /// Zcmt: `jvt` read, set to the probe's table, `cm.jt 0` and `cm.jalt
    /// 32`, `jvt` restored: words 0 and 1 are the targets' marks, word 2
    /// `jvt` read back after its restore, word 3 `jvt` before the case.
    TableJump,
    /// Zifencei `fence.i`: the value is 1 past it.
    FenceI,
    /// The control of [`Self::PushMasked`]: a software line raised, `MIE`
    /// set for two instructions. The interrupt taken ends the case.
    Control,
    /// `cm.push {ra, s0}, -16` at `MIE` = 0 with the line raised: the
    /// value is `mstatus` read after the push, word 0 whether the line was
    /// still raised after the case.
    PushMasked,
}

/// A case's answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Ran {
    Done(Record),
    Refused(Refusal),
}

/// Why the image answered without the case's record.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Refusal {
    /// Hart 1 did not answer this case within its bound, or has not
    /// answered an earlier one: it is held in a case, and no later case
    /// runs until the image starts again.
    Unanswered,
}

/// What one case left.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Record {
    /// The case's `a0` at its end; 0 when a trap ended it.
    pub value: u32,
    /// The words the case wrote (see each [`Case`]).
    pub words: [u32; 4],
    pub end: End,
    /// Interrupts the probe's handler took during the case: at most one,
    /// since the first ends it.
    pub interrupts: u32,
}

/// How the case ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum End {
    /// It ran to its return.
    Returned,
    /// An exception or an interrupt ended it: `mcause`, `mepc` and `mtval`
    /// as the probe's handler read them.
    Trapped { cause: u32, pc: u32, value: u32 },
}

oer_protocols_hil_agent::service! {
    /// The hart extensions' requests: each is a command hart 1 runs.
    pub enum Request (sessions = false, observer = Observer, commands = Command, commander = Commander) {
        RunCase(RunCase) => command run_case,
    }
}

#[cfg(test)]
mod tests;
