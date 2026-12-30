#![no_std]
#![forbid(unsafe_code)]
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
/// `mstatus.MIE` (privileged ISA, `mstatus`).
pub const MSTATUS_MIE: u32 = 1 << 3;

oer_protocols_host_link_wire::messages! {
    endpoint RunCase = "hart-extensions/run-case" => Ran;
    endpoint ReadRegister = "hart-extensions/read-register" => Ran;
    endpoint Reach = "hart-extensions/reach" => Ran;
    endpoint AskBuffers = "hart-extensions/buffers/get" => Buffers;
    topic Buffers = "hart-extensions/buffers";
    endpoint AskWindow = "hart-extensions/window/get" => Window;
    topic Window = "hart-extensions/window";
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
    /// Zifencei `fence.i`: the value is 1 past it.
    FenceI,
    /// The control of [`Self::PushMasked`]: a software line raised, `MIE`
    /// set for two instructions. The interrupt taken ends the case.
    Control,
    /// `cm.push {ra, s0}, -16` at `MIE` = 0 with the line raised: the
    /// value is `mstatus` read after the push, word 0 whether the line was
    /// still raised after the case.
    PushMasked,
    /// `mtvt`'s low bits: ones written to bits 0 to 11 over the table's
    /// address, read back, the address written again. The value is the
    /// read; words 0, 1 and 2 are the address before, the word written and
    /// `mtvt` after its restore.
    MtvtLowBits,
}

/// A hart.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Which {
    Hart0,
    Hart1,
}

/// Read register `at` of [`REGISTERS`] on `hart`, once. The answer's value is what was read; a
/// register that the hart has not ends in an illegal instruction.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct ReadRegister {
    pub hart: Which,
    pub at: u8,
}

/// One access to memory.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Access {
    LoadHalf,
    LoadWord,
    /// Of an `f32`, whose bits are the value.
    LoadFloat,
    StoreHalf,
    StoreWord,
    StoreFloat,
    /// A half and a word as our compiler takes and lays them where it holds a misaligned access
    /// for none: by octets, shifted together or apart.
    LoadHalfByOctets,
    LoadWordByOctets,
    StoreHalfByOctets,
    StoreWordByOctets,
}

impl Access {
    /// Its octets.
    pub const fn octets(self) -> usize {
        match self {
            Self::LoadHalf | Self::StoreHalf | Self::LoadHalfByOctets | Self::StoreHalfByOctets => {
                2
            }
            Self::LoadWord
            | Self::LoadFloat
            | Self::StoreWord
            | Self::StoreFloat
            | Self::LoadWordByOctets
            | Self::StoreWordByOctets => 4,
        }
    }

    pub const fn stores(self) -> bool {
        match self {
            Self::StoreHalf
            | Self::StoreWord
            | Self::StoreFloat
            | Self::StoreHalfByOctets
            | Self::StoreWordByOctets => true,
            Self::LoadHalf
            | Self::LoadWord
            | Self::LoadFloat
            | Self::LoadHalfByOctets
            | Self::LoadWordByOctets => false,
        }
    }
}

/// What the probe does besides the access.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Look {
    /// It reads the octets around the place one by one, and times the access.
    Around,
    /// Nothing: beside the place there may be no memory.
    Alone,
}

/// Make `access` at the address `at` on `hart`. A store writes [`STORED`], and only into the
/// probe's buffers ([`Buffers`]), whose octets around the place are [`pattern`] before it.
///
/// The record's value is what a load gave. Looked [around](Look::Around), its first three words
/// are the twelve octets from four below `at`, read behind the access, and the fourth the
/// cycles of [`TIMED`] such accesses in a row, each load waiting for the one before it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Reach {
    pub hart: Which,
    pub access: Access,
    pub at: u32,
    pub look: Look,
}

/// What a store writes; a half its lower one.
pub const STORED: u32 = 0xa1b2_c3d4;
/// How many accesses are timed together.
pub const TIMED: u32 = 32;
/// The octets of a buffer on each side of its middle.
pub const SIDE: u32 = 128;

/// What a buffer holds at `address` before an access: no two of 256 octets in a row are alike.
pub const fn pattern(address: u32) -> u8 {
    let [low, ..] = address.wrapping_mul(0x9d).wrapping_add(0x3b).to_le_bytes();
    low
}

/// The octets of a cache's line.
pub const LINE: u32 = 64;
/// The octets of a page of the mapping. SOURCE: `mmu-page-bytes` of
/// `soc/espressif/family/facts/layers/family.toml`.
pub const PAGE: u32 = 0x1_0000;

/// The first multiple of `boundary`, a power of two, that has [`SIDE`] octets before it from
/// `start` on.
pub const fn middle(start: u32, boundary: u32) -> u32 {
    let below = boundary.wrapping_sub(1);
    start.wrapping_add(SIDE).wrapping_add(below) & !below
}

/// Whether the twelve octets around `at` lie in the buffer around `middle`.
pub const fn is_around(middle: u32, at: u32) -> bool {
    let first = middle.wrapping_sub(SIDE);
    let from = at.wrapping_sub(4).wrapping_sub(first);
    from <= 2 * SIDE - 12
}

/// MEASURE: one window of the data bus's counters.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct AskWindow {
    pub kind: u8,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Window {
    pub numbers: [u32; 10],
}

/// Ask where the probe's buffers lie.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct AskBuffers {}

/// The middles of the probe's buffers: of the one in SRAM the end of a cache line's length, of
/// the one in the PSRAM the end of a page of the mapping.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Buffers {
    pub sram: u32,
    pub psram: u32,
}

/// The registers that are read, each a name and its number, given to macro `$with`: two that
/// the hart has and one number that neither the privileged ISA nor the ESP32-P4's manual gives
/// a register, then those of the P4's manual (TRM v1.0, 2.5.1) and of the privileged ISA that
/// nothing of ours uses. The probe makes an instruction of each, the host its report.
#[macro_export]
macro_rules! registers {
    ($with:ident) => {
        $with! {
            "misa" 0x301;
            "mhartid" 0xf14;
            "absent" 0x8ff;
            "ldpc0" 0xbe0;
            "ldpc1" 0xbe1;
            "ldtval0" 0xbe8;
            "ldtval1" 0xbe9;
            "stpc0" 0xbf0;
            "stpc1" 0xbf1;
            "stpc2" 0xbf2;
            "sttval0" 0xbf8;
            "sttval1" 0xbf9;
            "sttval2" 0xbfa;
            "mexstatus" 0x7e1;
            "pmpcfg0" 0x3a0;
            "pmpcfg1" 0x3a1;
            "pmpcfg2" 0x3a2;
            "pmpcfg3" 0x3a3;
            "pmpcfg4" 0x3a4;
            "pmpcfg5" 0x3a5;
            "pmpcfg6" 0x3a6;
            "pmpcfg7" 0x3a7;
            "pmpaddr0" 0x3b0;
            "pmpaddr1" 0x3b1;
            "pmpaddr2" 0x3b2;
            "pmpaddr3" 0x3b3;
            "pmpaddr4" 0x3b4;
            "pmpaddr5" 0x3b5;
            "pmpaddr6" 0x3b6;
            "pmpaddr7" 0x3b7;
            "pmpaddr8" 0x3b8;
            "pmpaddr9" 0x3b9;
            "pmpaddr10" 0x3ba;
            "pmpaddr11" 0x3bb;
            "pmpaddr12" 0x3bc;
            "pmpaddr13" 0x3bd;
            "pmpaddr14" 0x3be;
            "pmpaddr15" 0x3bf;
            "pmpaddr16" 0x3c0;
            "pmpaddr17" 0x3c1;
            "pmpaddr18" 0x3c2;
            "pmpaddr19" 0x3c3;
            "pmpaddr20" 0x3c4;
            "pmpaddr21" 0x3c5;
            "pmpaddr22" 0x3c6;
            "pmpaddr23" 0x3c7;
            "pmpaddr24" 0x3c8;
            "pmpaddr25" 0x3c9;
            "pmpaddr26" 0x3ca;
            "pmpaddr27" 0x3cb;
            "pmpaddr28" 0x3cc;
            "pmpaddr29" 0x3cd;
            "pmpaddr30" 0x3ce;
            "pmpaddr31" 0x3cf;
            "mcountinhibit" 0x320;
            "mhpmevent8" 0x328;
            "mhpmevent9" 0x329;
            "mhpmevent13" 0x32d;
            "mhpmcounter8" 0xb08;
            "mhpmcounter9" 0xb09;
            "mhpmcounter13" 0xb0d;
            "mhpmcounter8h" 0xb88;
            "mhpmcounter9h" 0xb89;
            "mhpmcounter13h" 0xb8d;
            "mnxti" 0x345;
            "mscratchcsw" 0x348;
            "mscratchcswl" 0x349;
            "jvt" 0x017;
            "mie" 0x304;
            "mip" 0x344;
            "medeleg" 0x302;
            "mideleg" 0x303;
            "mcounteren" 0x306;
            "ustatus" 0x000;
            "utvec" 0x005;
            "uscratch" 0x040;
            "sstatus" 0x100;
            "stvec" 0x105;
            "sscratch" 0x140;
            "satp" 0x180;
        }
    };
}

macro_rules! table {
    ($($name:literal $csr:literal;)*) => {
        /// The registers, in their order.
        pub const REGISTERS: &[(&str, u16)] = &[$(($name, $csr)),*];
    };
}
registers!(table);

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
    /// [`REGISTERS`] has no such place.
    NoRegister,
    /// A store outside the probe's buffers.
    NotOurs,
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

oer_protocols_host_link_device::service! {
    /// The hart extensions' requests: each is a command hart 1 runs.
    pub enum Request (observer = Observer, commands = Command, commander = Commander) {
        RunCase(RunCase) => command run_case,
        ReadRegister(ReadRegister) => command read_register,
        Reach(Reach) => command reach,
        AskBuffers(AskBuffers) => observe buffers,
        AskWindow(AskWindow) => observe window,
    }
}

#[cfg(test)]
mod tests;
