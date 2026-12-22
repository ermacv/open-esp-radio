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
//! The HIL ECC facts service (`tasks/718`): one calculation of the S31's ECC
//! accelerator at a time, with the operands the host sends, and beside it
//! the software curve and one AES block, so that their times come from one
//! session.
//!
//! The image (`esp32s31-ecc-facts`) starts a calculation with the hart's
//! interrupts masked and polls `CONF.START`, which the hardware clears at the
//! end; a time is the hart's cycles from the start's store to the read that
//! saw the end. It decides nothing:
//! the host program holds the operands, the expected results and the
//! verdict.
//!
//! The messages are shared by the image, which answers them, and the host
//! program, which sends them.

use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

/// A number of P-256, the least significant word first.
pub type Number = [u32; 8];

/// How long a calculation is polled for: 100 ms.
pub const MOST_MICROS: u32 = 100_000;

/// The gates and the resets of [`Clocks`], in their order.
pub const CLOCKED: [&str; 6] = ["system", "security", "aes", "ds", "ecc", "ecdsa"];

oer_protocols_hil_protocol::messages! {
    endpoint Find = "ecc-facts/find" => Found;
    topic Found = "ecc-facts/found";
    endpoint Calculate = "ecc-facts/calculate" => Calculated;
    topic Calculated = "ecc-facts/calculated";
    endpoint Cut = "ecc-facts/cut" => WasCut;
    topic WasCut = "ecc-facts/was-cut";
    endpoint Interrupted = "ecc-facts/interrupted" => Delivered;
    topic Delivered = "ecc-facts/delivered";
    endpoint Chain = "ecc-facts/chain" => Chained;
    topic Chained = "ecc-facts/chained";
    endpoint Compute = "ecc-facts/compute" => Computed;
    topic Computed = "ecc-facts/computed";
    endpoint Encrypt = "ecc-facts/encrypt" => Encrypted;
    topic Encrypted = "ecc-facts/encrypted";
}

/// The words around the accelerator as they lay before the image's first
/// write to any of them, read once at boot, and as they lie now.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Find;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Found {
    pub before: Clocks,
    pub now: Clocks,
    /// `EFUSE.ECC_FORCE_CONST_TIME`.
    pub fused_constant_time: bool,
    /// `EFUSE.SEC_DPA_LEVEL`.
    pub fused_level: u8,
    /// The hart's cycles of one microsecond.
    pub cycles_a_micro: u32,
}

/// The crypto clocks' words.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Clocks {
    /// `CRYPTO_CTRL0`'s gates that are open, in the order of [`CLOCKED`].
    pub open: [bool; 6],
    /// `CRYPTO_CTRL0`'s resets that are asserted, in the same order; the
    /// first is the group's.
    pub reset: [bool; 6],
    /// `CRYPTO_CTRL0.REG_CRYPTO_CLK_SRC_SEL`.
    pub source: u8,
    pub level: Level,
    pub reference: Reference,
    /// `ECC_MEM_LP_CTRL.ECC_MEM_LP_MODE`.
    pub memory_mode: u8,
    /// `ECC_MEM_LP_CTRL.ECC_MEM_LP_EN` and `ECC_MEM_LP_FORCE_CTRL`.
    pub memory_off_and_forced: [bool; 2],
}

/// `DPA_CTRL0`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Level {
    /// `REG_SEC_DPA_LEVEL`.
    pub level: u8,
    /// `REG_SEC_DPA_CFG_SEL`.
    pub selected: bool,
}

/// `REF_240M_CTRL0`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Reference {
    /// `REG_REF_240M_CLK_EN`.
    pub open: bool,
    /// `REG_REF_240M_CLK_DIV_NUM`.
    pub divider: u8,
}

/// The source of the crypto blocks' clock.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Source {
    Crystal,
    Reference240,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Work {
    Multiply,
    MultiplyConstantTime,
    Check,
    Add,
    /// Modulo p.
    ModMultiply,
    /// Modulo p.
    ModDivide,
}

/// One calculation. The memories are erased, then every number is written.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Calculate {
    pub source: Source,
    pub work: Work,
    pub operands: Operands,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Operands {
    pub k: Number,
    pub px: Number,
    pub py: Number,
    pub qx: Number,
    pub qy: Number,
    pub qz: Number,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Calculated {
    Ended(End),
    /// Nothing within [`MOST_MICROS`]; the accelerator was reset by the
    /// clock word's reset.
    Late,
}

/// What the hardware showed at the end of a calculation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct End {
    pub cycles: u32,
    /// `CONF.VERIFICATION_RESULT`.
    pub on_curve: bool,
    pub memories: Operands,
}

/// A calculation started, cut after `micros` by `by`, and followed by
/// `then`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Cut {
    pub calculate: Calculate,
    pub micros: u16,
    pub by: By,
    pub then: Then,
}

/// What the image does right after a cut.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Then {
    /// Poll `CONF.START` until it is clear.
    Wait,
    /// The same work with another scalar and point, set up and started at
    /// once.
    Multiply { k: Number, px: Number, py: Number },
}

/// `CONF.START` as read.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Start {
    Set,
    Clear,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum By {
    /// Nothing: how the block looks when it is left alone.
    Nothing,
    /// `CONF.RESET`.
    OwnReset,
    /// `CRYPTO_CTRL0.REG_CRYPTO_ECC_RST_EN`.
    ClockReset,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct WasCut {
    /// `CONF.START` at the cut: clear, and it cut nothing.
    pub at_the_cut: Start,
    /// The same right after it.
    pub after: Start,
    /// The handler's runs within 100 µs after the cut.
    pub runs: u32,
    /// The memories after the cut.
    pub memories: Operands,
    pub next: Next,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Next {
    /// The cycles from the cut calculation's start to the read that saw
    /// `CONF.START` clear.
    Cleared(u32),
    /// The product that followed.
    Product { cycles: u32, x: Number, y: Number },
    /// `CONF.START` was not clear after [`MOST_MICROS`].
    Late,
}

/// A calculation whose end is the interrupt, waited for with the hart's
/// interrupts open.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Interrupted {
    pub calculate: Calculate,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Delivered {
    /// The handler's runs once the interrupt was enabled and before the
    /// start: the status an earlier, polled calculation left.
    pub stale: u32,
    /// The handler's runs from the start on.
    pub runs: u32,
    /// The cycles to the task's read that saw the first one.
    pub cycles: u32,
    /// `CONF.START` at that read.
    pub start: Start,
}

/// base^((p + 1) / 4) modulo p by the accelerator's modular
/// multiplications, one after another.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Chain {
    pub source: Source,
    pub base: Number,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Chained {
    Ended {
        cycles: u32,
        multiplications: u16,
        root: Number,
    },
    Late,
}

/// The same by the `p256` crate on the hart. A product and a double answer
/// with x and the parity of y.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Compute {
    pub work: SoftwareWork,
    pub k: Number,
    pub px: Number,
    pub py: Number,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum SoftwareWork {
    Multiply,
    /// The point with itself.
    Double,
    /// The root of `px`.
    Root,
    /// The inverse of `px`.
    Inverse,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Computed {
    Ended {
        cycles: u32,
        x: Number,
        y: Number,
    },
    /// The operands are none of the contract's.
    Refused,
}

/// One block under a key by the AES accelerator, `blocks` times over: the
/// output is the next input.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Encrypt {
    pub source: Source,
    pub blocks: u16,
    pub key: [u32; 4],
    pub block: [u32; 4],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Encrypted {
    Ended {
        /// Of one block, from its start to the read that saw its end.
        least: u32,
        most: u32,
        block: [u32; 4],
    },
    Late,
}

oer_protocols_hil_agent::service! {
    /// The ECC facts' requests: each is a command the image's owner of the
    /// accelerators runs.
    pub enum Request (sessions = false, observer = Observer, commands = Command, commander = Commander) {
        Find(Find) => command find,
        Calculate(Calculate) => command calculate,
        Cut(Cut) => command cut,
        Interrupted(Interrupted) => command interrupted,
        Chain(Chain) => command chain,
        Compute(Compute) => command compute,
        Encrypt(Encrypt) => command encrypt,
    }
}

#[cfg(test)]
mod tests;
