#![no_std]
#![forbid(unsafe_code)]
//! The HIL ECC facts service: one calculation of the S31's ECC
//! accelerator at a time, with the operands the host sends, and beside it
//! the software curve, one AES block and one block of a hash, so that their
//! times come from one session.
//!
//! The image (`esp32s31-ecc-facts`) starts a calculation with the hart's
//! interrupts masked and polls the raw status; a time is the hart's cycles from
//! the start's store to the read that saw the end. An operation goes through
//! the product's driver instead, with its interrupt. The image decides nothing:
//! the host program holds the operands, the expected results and the
//! verdict.
//!
//! The messages are shared by the image, which answers them, and the host
//! program, which sends them.

use oer_portable_time_values::Duration;
use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

/// A number of P-256, the least significant word first.
pub type Number = [u32; 8];

/// How long a calculation is polled for.
pub const LONGEST: Duration = Duration::from_millis(100);

/// The gates and the resets of [`Clocks`], in their order.
pub const CLOCKED: [&str; 6] = ["system", "security", "aes", "ds", "ecc", "ecdsa"];

oer_protocols_host_link_wire::messages! {
    endpoint Find = "ecc-facts/find" => Found;
    topic Found = "ecc-facts/found";
    endpoint Calculate = "ecc-facts/calculate" => Calculated;
    topic Calculated = "ecc-facts/calculated";
    endpoint Look = "ecc-facts/look" => Looked;
    topic Looked = "ecc-facts/looked";
    endpoint Operate = "ecc-facts/operate" => Operated;
    topic Operated = "ecc-facts/operated";
    endpoint Chain = "ecc-facts/chain" => Chained;
    topic Chained = "ecc-facts/chained";
    endpoint Compute = "ecc-facts/compute" => Computed;
    topic Computed = "ecc-facts/computed";
    endpoint Encrypt = "ecc-facts/encrypt" => Encrypted;
    topic Encrypted = "ecc-facts/encrypted";
    endpoint Hash = "ecc-facts/hash" => Hashed;
    topic Hashed = "ecc-facts/hashed";
    endpoint Compress = "ecc-facts/compress" => Compressed;
    topic Compressed = "ecc-facts/compressed";
    endpoint Step = "ecc-facts/step" => Stepped;
    topic Stepped = "ecc-facts/stepped";
    endpoint Derive = "ecc-facts/derive" => Derived;
    topic Derived = "ecc-facts/derived";
}

/// The words around the accelerator as they lay before the image's first
/// write to any of them, read once at boot.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Find;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Found {
    pub before: Clocks,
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
    /// Nothing within [`LONGEST`]; the accelerator was reset by the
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

/// When a multiplication modulo p of `px` and `py` ends: `runs` of them, at
/// each of which the raw status is read once. The first is read `from` of the
/// hart's cycles after the start, each next one a cycle later. So the time is
/// not the poll's, whose reads are many cycles apart.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Look {
    pub source: Source,
    pub px: Number,
    pub py: Number,
    pub from: u32,
    pub runs: u16,
}

/// The cycles from before the start to before the read.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Looked {
    Ended {
        /// The latest read that saw it run; none did.
        latest_running: Option<u32>,
        /// The earliest read that saw its end; none did.
        earliest_ended: Option<u32>,
    },
    Late,
}

/// One operation of the curve's engine, the product's driver, set up for it
/// from `source` and taken down after it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Operate {
    pub source: Source,
    pub operation: Operation,
    /// Let the operation go after so many microseconds, unless it ended.
    pub let_go: Option<u16>,
}

/// The operations of `oer_portable_crypto_contracts_engine::curve`. A point is given by its
/// coordinates, and the image has the engine check them first.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Operation {
    Multiply {
        k: Number,
        point: Point,
    },
    Check(Point),
    Add {
        first: Point,
        second: Point,
    },
    /// A value of 48 octets, the least significant word first.
    Map([u32; 12]),
    Decompress {
        x: Number,
        parity: Parity,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Point {
    pub x: Number,
    pub y: Number,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Parity {
    Even,
    Odd,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Operated {
    Ended {
        /// From before the start to after the end, on the task that awaits
        /// it.
        cycles: u32,
        /// None: off the curve, infinity, or no point of the x.
        point: Option<Point>,
    },
    /// It was let go before its end.
    LetGo,
    /// The engine stopped: its driver's record.
    Stopped(Option<Stop>),
    /// The operands are none of the contract's.
    Refused,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Stop {
    /// The end was not told within the limit, and the raw status is clear.
    Overdue,
    /// The same, and the raw status stands.
    Untold,
    /// A multiplication modulo p passed its settle.
    Unsettled,
    /// The memories held no number of the field.
    NoNumber,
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

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum HashKind {
    Sha1,
    Sha256,
}

/// One message of `blocks` equal blocks by the SHA accelerator, its first from
/// the initial state that the accelerator has and each next from the state read
/// out behind the last. Between two of them it hashes a block of `between`, a
/// message of its own, by the other hash.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Hash {
    pub source: Source,
    /// `REG_SEC_DPA_LEVEL` meanwhile, 0 to 3; it is 0 again behind the command.
    pub level: u8,
    pub kind: HashKind,
    pub blocks: u16,
    /// The words as they lie in the accelerator: the first octet the least
    /// significant of the first.
    pub block: [u32; 16],
    pub between: [u32; 16],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Hashed {
    Ended(HashEnd),
    Late,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct HashEnd {
    /// From the start's store to the read that saw the end, of the first block.
    pub first: u32,
    /// The same of each block that went on from a state.
    pub next: Least,
    /// Of the same blocks, with the state and the block written before and the
    /// state read behind.
    pub whole: Least,
    /// The first read behind each start that saw it at work.
    pub seen_busy: u16,
    /// The state behind the last block, and behind the last of `between`.
    pub state: [u32; 8],
    pub between: [u32; 8],
    /// Whether the state and the block were zero behind the accelerator's reset.
    pub erased: [bool; 2],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Least {
    pub least: u32,
    pub most: u32,
}

/// The same message by the crates' compression on the hart.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Compress {
    pub kind: HashKind,
    pub blocks: u16,
    pub block: [u32; 16],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Compressed {
    /// Of one block.
    pub cycles: Least,
    /// The words as [`HashEnd::state`]'s.
    pub state: [u32; 8],
}

/// The rounds of a password's key by the SHA accelerator: each hashes the words of the round before
/// behind `inner`, and what comes behind `outer`. Of a block the first five words alone are
/// written; its `tail` is written once, before the first round. Of a state five words are, and
/// its others hold ones before the first round.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Step {
    pub source: Source,
    pub rounds: u16,
    pub inner: [u32; 5],
    pub outer: [u32; 5],
    pub first: [u32; 5],
    pub tail: [u32; 11],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Stepped {
    Ended {
        /// Of one round.
        cycles: Least,
        /// The words of the last round.
        last: [u32; 5],
        /// Whether the block lay as it was written behind the last calculation.
        message_stays: bool,
    },
    Late,
}

/// The whole key of a password by the product's SHA driver, as WPA2 maps it: two blocks of PBKDF2
/// with HMAC-SHA-1, 4096 rounds each, `turn` rounds in one loan of the engine. The task yields between
/// two turns.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Derive {
    pub source: Source,
    pub password: [u8; 16],
    pub ssid: [u8; 32],
    pub turn: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Derived {
    Ended {
        /// From before the first loan to behind the last, the yields included.
        cycles: u32,
        /// Of the longest loan, a turn or a block's first round.
        longest: u32,
        /// The key's words, the first octet of each the least significant.
        key: [u32; 8],
        /// The code of the SSID under the password by HMAC-SHA-256 of the same driver, in the
        /// same order.
        code: [u32; 8],
    },
    /// The engine stopped.
    Stopped,
}

oer_protocols_host_link_device::service! {
    /// The ECC facts' requests: each is a command the image's owner of the
    /// accelerators runs.
    pub enum Request (observer = Observer, commands = Command, commander = Commander) {
        Find(Find) => command find,
        Calculate(Calculate) => command calculate,
        Look(Look) => command look,
        Operate(Operate) => command operate,
        Chain(Chain) => command chain,
        Compute(Compute) => command compute,
        Encrypt(Encrypt) => command encrypt,
        Hash(Hash) => command hash,
        Compress(Compress) => command compress,
        Step(Step) => command step,
        Derive(Derive) => command derive,
    }
}

#[cfg(test)]
mod tests;
