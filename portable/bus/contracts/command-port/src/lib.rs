//! A transaction of a memory controller's command port, whatever device is
//! behind it: a command, an address, dummy cycles and data, and the lines
//! and clock edges that carry them.
//!
//! A device builds the transactions of its commands; a port runs one to
//! its end. These are values: they perform no access, and they name no
//! chip and no device. Each length is held less one, as a port's length
//! fields take it, in a bounded index whose bound every port admits: a
//! port checks at compile time that its fields hold every length.

#![no_std]
#![forbid(unsafe_code)]

use oer_portable_values_bounded::Index;
use oer_portable_values_counter::Ticks;

#[cfg(test)]
mod tests;

/// The most data words one transaction reads: sixteen.
pub const INPUT_WORDS: usize = 16;

/// The data words of a transaction that sends a whole block: sixteen.
pub const OUTPUT_WORDS: usize = 16;

/// The clock of a port's bus, which a port's driver knows the rate of: what a
/// transaction's cycles are counted in.
pub enum BusClock {}

/// How the phases are carried, named as JESD251 names a protocol mode
/// (command-address-data: the lines of each phase, `S` where one clock
/// edge carries bits, `D` where both do). A mode is a transaction's type:
/// a port takes the transactions of the modes its devices send, and has no
/// arm for another.
///
/// 8D-8D-8D: eight lines on both edges in every phase.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OctalDdr;

impl OctalDdr {
    /// The clock cycles of the longest transaction in this mode (see
    /// [`longest`]).
    pub const fn longest_cycles(self) -> Ticks<BusClock> {
        longest([16, 16, 16])
    }
}

/// The modes of one clock edge, the command on one line.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SpiMode {
    /// 1S-1S-1S: one line in every phase.
    Single,
    /// 1S-1S-2S: the data on two lines.
    DualOutput,
    /// 1S-2S-2S: the address and the data on two lines.
    DualIo,
    /// 1S-1S-4S: the data on four lines.
    QuadOutput,
    /// 1S-4S-4S: the address and the data on four lines.
    QuadIo,
}

impl SpiMode {
    /// The clock cycles of the longest transaction in this mode (see
    /// [`longest`]).
    pub const fn longest_cycles(self) -> Ticks<BusClock> {
        longest(match self {
            Self::Single => [1, 1, 1],
            Self::DualOutput => [1, 1, 2],
            Self::DualIo => [1, 2, 2],
            Self::QuadOutput => [1, 1, 4],
            Self::QuadIo => [1, 4, 4],
        })
    }
}

/// The command phase: its length, up to sixteen bits, and its value,
/// which fits the length.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Opcode {
    last_bit: Index<16>,
    value: u16,
}

impl Opcode {
    /// The command of `BITS` bits whose value is `VALUE`: a length outside
    /// 1 to 16, or a value that does not fit it, refuses to build.
    ///
    /// ```compile_fail,E0080
    /// let _ = oer_portable_bus_contracts_command_port::Opcode::constant::<8, 0x100>();
    /// ```
    pub const fn constant<const BITS: usize, const VALUE: u16>() -> Self {
        const {
            if BITS == 0 || BITS > 16 {
                panic!("a command is 1 to 16 bits long");
            }
            if BITS < 16 && VALUE >> BITS != 0 {
                panic!("the command's value fits its length");
            }
            match Index::new(BITS.saturating_sub(1)) {
                Ok(last_bit) => Self {
                    last_bit,
                    value: VALUE,
                },
                Err(_) => panic!("a command is 1 to 16 bits long"),
            }
        }
    }

    /// The length less one.
    pub const fn last_bit(self) -> Index<16> {
        self.last_bit
    }

    /// The value.
    pub const fn value(self) -> u16 {
        self.value
    }
}

/// The address phase: none, or its length up to 32 bits and its value, of
/// which the port sends the low `last_bit + 1` bits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AddressPhase {
    None,
    Bits { last_bit: Index<32>, value: u32 },
}

impl AddressPhase {
    /// An address of 32 bits.
    pub const fn word(value: u32) -> Self {
        Self::Bits {
            last_bit: Index::constant::<31>(),
            value,
        }
    }
}

/// The dummy phase: none, or up to 64 cycles, held less one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Dummy {
    None,
    Cycles(Index<64>),
}

impl Dummy {
    /// `CYCLES` dummy cycles: zero is [`Self::None`], more than 64 refuses
    /// to build.
    ///
    /// ```compile_fail,E0080
    /// let _ = oer_portable_bus_contracts_command_port::Dummy::constant::<65>();
    /// ```
    pub const fn constant<const CYCLES: usize>() -> Self {
        const {
            if CYCLES > 64 {
                panic!("a dummy phase is at most 64 cycles");
            }
            match CYCLES.checked_sub(1) {
                None => Self::None,
                Some(last) => match Index::new(last) {
                    Ok(last) => Self::Cycles(last),
                    Err(_) => panic!("a dummy phase is at most 64 cycles"),
                },
            }
        }
    }
}

/// The data phase: none; out, up to one word, its low `last_bit + 1` bits
/// sent; a block of [`OUTPUT_WORDS`] words out; or in, up to [`INPUT_WORDS`] words.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Data {
    None,
    Out {
        last_bit: Index<32>,
        word: u32,
    },
    OutBlock([u32; OUTPUT_WORDS]),
    In {
        last_bit: Index<{ INPUT_WORDS * 32 }>,
    },
}

/// One transaction in a mode of type `M`: what the port sends, how and
/// what it reads.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Transaction<M> {
    pub mode: M,
    pub opcode: Opcode,
    pub address: AddressPhase,
    pub dummy: Dummy,
    pub data: Data,
}

/// A command port as an operation takes it: one transaction of its mode
/// run to its end under one wait, its input read after.
pub trait CommandPort {
    /// The mode of the transactions the port runs.
    type Mode;
    /// The wait one transaction runs under: one bounded poll.
    type Wait: Copy;
    /// How the wait ran out.
    type Exhausted;
    /// The port after its transaction ended, which reads its input.
    type Ended<'a>: Input
    where
        Self: 'a;

    /// Run `transaction` to its end under `wait`: the port idle, the
    /// transaction set and started, its end.
    ///
    /// # Errors
    ///
    /// The wait ran out before the transaction ended.
    fn transact(
        &mut self,
        transaction: &Transaction<Self::Mode>,
        wait: Self::Wait,
    ) -> Result<Self::Ended<'_>, Self::Exhausted>;
}

/// The input of an ended transaction.
pub trait Input {
    /// The input data word at `index`.
    fn word(&self, index: Index<INPUT_WORDS>) -> u32;
}

/// The chip-select line a device is wired to on its port: one of a
/// memory controller's command port's two.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChipSelectLine {
    Zero,
    One,
}

/// One direction of a mapped access: the command a cache-side port sends
/// before each access and the dummy cycles after its address.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MappedCommand {
    pub opcode: Opcode,
    pub dummy: Dummy,
}

/// The write of a mapped access: none, for a memory the cache only reads
/// (a flash), or the command sent before each write.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MappedWrite {
    None,
    Command(MappedCommand),
}

/// How a cache-side port reaches a memory it maps: the phases' mode, the
/// address's length less one (the cache gives the address), the read's
/// command and the write's, if the memory takes writes. The data is the
/// cache's. A device states it; a port writes it once and names no
/// device.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MappedAccess<M> {
    pub mode: M,
    pub address_last_bit: Index<32>,
    pub read: MappedCommand,
    pub write: MappedWrite,
}

/// A chip select's times around a transaction, in the port's bus clock
/// cycles, each held less one: its setup before the first edge, its hold
/// after the last, and the delay before it is asserted again.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChipSelectTiming {
    setup: Index<32>,
    hold: Index<32>,
    hold_delay: Index<32>,
}

impl ChipSelectTiming {
    /// `SETUP`, `HOLD` and `HOLD_DELAY` cycles: each 1 to 32, else it
    /// refuses to build.
    ///
    /// ```compile_fail,E0080
    /// let _ = oer_portable_bus_contracts_command_port::ChipSelectTiming::constant::<0, 4, 3>();
    /// ```
    ///
    /// ```compile_fail,E0080
    /// let _ = oer_portable_bus_contracts_command_port::ChipSelectTiming::constant::<4, 4, 33>();
    /// ```
    pub const fn constant<const SETUP: usize, const HOLD: usize, const HOLD_DELAY: usize>() -> Self
    {
        const {
            match (
                Index::new(SETUP.wrapping_sub(1)),
                Index::new(HOLD.wrapping_sub(1)),
                Index::new(HOLD_DELAY.wrapping_sub(1)),
            ) {
                (Ok(setup), Ok(hold), Ok(hold_delay)) => Self {
                    setup,
                    hold,
                    hold_delay,
                },
                _ => panic!("a chip select's time is 1 to 32 cycles"),
            }
        }
    }

    /// The setup, less one.
    pub const fn setup(self) -> Index<32> {
        self.setup
    }

    /// The hold, less one.
    pub const fn hold(self) -> Index<32> {
        self.hold
    }

    /// The hold delay, less one.
    pub const fn hold_delay(self) -> Index<32> {
        self.hold_delay
    }
}

/// The cycles that carry `bits` bits at `per_cycle` bits a cycle,
/// rounded up.
const fn cycles(bits: u32, per_cycle: u32) -> u32 {
    match bits.checked_add(per_cycle.saturating_sub(1)) {
        Some(sum) => match sum.checked_div(per_cycle) {
            Some(cycles) => cycles,
            None => u32::MAX,
        },
        None => u32::MAX,
    }
}

/// The clock cycles of the longest transaction at `bits_per_cycle` (the
/// bits one cycle carries in the command, the address and the data
/// phase): a sixteen-bit command, a 32-bit address, 64 dummy cycles and
/// [`INPUT_WORDS`] words in. A port's transaction lasts this many of its
/// bus clock's cycles at most, besides its chip select's setup and hold.
const fn longest(bits_per_cycle: [u32; 3]) -> Ticks<BusClock> {
    let [command, address, data] = bits_per_cycle;
    let input = Index::<{ INPUT_WORDS * 32 }>::constant::<{ INPUT_WORDS * 32 - 1 }>()
        .to_u32()
        .saturating_add(1);
    Ticks::new(
        cycles(16, command)
            .saturating_add(cycles(32, address))
            .saturating_add(64)
            .saturating_add(cycles(input, data)),
    )
}

impl<M: Copy> MappedAccess<M> {
    /// The mapped read as a command port sends it: [`INPUT_WORDS`] words
    /// from `address`.
    pub const fn read_block(&self, address: u32) -> Transaction<M> {
        Transaction {
            mode: self.mode,
            opcode: self.read.opcode,
            address: AddressPhase::Bits {
                last_bit: self.address_last_bit,
                value: address,
            },
            dummy: self.read.dummy,
            data: Data::In {
                last_bit: Index::constant::<{ INPUT_WORDS * 32 - 1 }>(),
            },
        }
    }

    /// `block` as a command port writes it at `address` by the mapped write's
    /// `command`, which a memory that takes writes has.
    pub const fn write_block(
        &self,
        command: MappedCommand,
        address: u32,
        block: [u32; OUTPUT_WORDS],
    ) -> Transaction<M> {
        Transaction {
            mode: self.mode,
            opcode: command.opcode,
            address: AddressPhase::Bits {
                last_bit: self.address_last_bit,
                value: address,
            },
            dummy: command.dummy,
            data: Data::OutBlock(block),
        }
    }
}
