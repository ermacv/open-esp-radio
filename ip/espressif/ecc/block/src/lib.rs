#![no_std]
#![forbid(unsafe_code)]

//! Espressif's ECC accelerator on the curve P-256: one calculation at a time
//! over memories the CPU loads and reads. The unit names no chip: a chip's
//! register model makes the instance a type and binds what
//! [`registers::Outputs`] asks of it.
//!
//! - [`registers`] is rendered from the unit's facts (`../facts/`): each
//!   register's fields and each division's type with its accessors.
//! - [`Ecc`] is the block behind its gate and its memories' power, and [`Clocked`], which the
//!   proof of both makes of it, has the atoms of a calculation: the hold against the ECDSA
//!   block, a memory's number, the two ways to run one, what the hardware
//!   answers and the erasure. Their order, the wait and what to do when a
//!   calculation does not end are a driver's.
//! - [`Done`] is the interrupt handler's.
//! - [`Supply`] is what the block asks of its chip; the driver over both is `../driver`.
//!
//! The memories of the operands stand on two things, the block's clock and their own power
//! ([`OperandsStandOn`]). A value that shows the clock alone makes no [`Clocked`]:
//!
//! ```compile_fail,E0277
//! # use oer_ip_espressif_ecc_block::{Ecc, registers::clocks};
//! # use oer_portable_machine_mmio::{At, Instance, StandsOn};
//! # struct Place;
//! # impl Instance for Place { const BASE: usize = 0x2000_0000; const BYTES: usize = 0x1000; }
//! struct ClockAlone;
//! impl StandsOn<clocks::Block, ClockAlone> for At<Place> {}
//! fn opened(ecc: &mut Ecc<At<Place>>, clock: &ClockAlone) {
//!     drop(ecc.clocked(clock));
//! }
//! ```
//!
//! ```
//! # use oer_ip_espressif_ecc_block::{Ecc, OperandsStandOn, registers::clocks};
//! # use oer_portable_machine_mmio::{At, Instance, StandsOn};
//! # struct Place;
//! # impl Instance for Place { const BASE: usize = 0x2000_0000; const BYTES: usize = 0x1000; }
//! struct Both;
//! impl StandsOn<clocks::Block, Both> for At<Place> {}
//! impl StandsOn<OperandsStandOn, Both> for At<Place> {}
//! fn opened(ecc: &mut Ecc<At<Place>>, both: &Both) {
//!     drop(ecc.clocked(both));
//! }
//! ```
//!
//! # Whose the end of a calculation is
//!
//! The raw status tells the end, and `START` does not: it reads what was
//! written into it (`HW718_S31_ECC_20261222`). A calculation of milliseconds
//! ends in the interrupt, whose handler clears the status ([`Raising`]). One of
//! some microseconds is polled, and who polls it clears the status
//! ([`Polling`]).
//!
//! The first needs the right to the handler ([`Right`]), which the block takes
//! in ([`Ecc::served`]) and gives back ([`Ecc::unserved`]). Without it a block
//! has no operation that waits for its handler:
//!
//! ```compile_fail,E0599
//! # use oer_ip_espressif_ecc_block::{Calculation, Clocked, Polled, registers::resets};
//! # use oer_portable_machine_mmio::ResetLine;
//! # use oer_portable_machine_mmio::Host;
//! fn raise<'c>(ecc: Clocked<'c, Host<'c>, Polled>, calculation: Calculation, reset: &'c impl ResetLine<resets::Block>) {
//!     drop(ecc.raise(calculation, reset));
//! }
//! ```
//!
//! ```
//! # use oer_ip_espressif_ecc_block::{Calculation, Clocked, Right, registers::resets};
//! # use oer_portable_machine_mmio::ResetLine;
//! # use oer_portable_machine_mmio::Host;
//! fn raise<'c, L: Right>(ecc: Clocked<'c, Host<'c>, L>, calculation: Calculation, reset: &'c impl ResetLine<resets::Block>) {
//!     drop(ecc.raise(calculation, reset));
//! }
//! ```
//!
//! The words of the status are reached by the handler and by the driver. That
//! the two never clear one end is held by their types:
//!
//! - the enable is on and the handler's line is open as long as a [`Raising`]
//!   lives and never else, so the handler runs for no other calculation;
//! - both borrow the block, so neither begins while the other lives:
//!
//! ```compile_fail,E0382
//! # use oer_ip_espressif_ecc_block::{Calculation, Clocked, Right, registers::resets};
//! # use oer_portable_machine_mmio::ResetLine;
//! # use oer_portable_machine_mmio::Host;
//! fn both<'c, L: Right>(mut ecc: Clocked<'c, Host<'c>, L>, calculation: Calculation, reset: &'c impl ResetLine<resets::Block>) {
//!     let raising = ecc.raise(calculation, reset);
//!     let _polling = ecc.poll(calculation);
//!     drop(raising);
//! }
//! ```
//!
//! - the driver clears the status only as it begins one of them, and as a
//!   [`Raising`] ends, with the line closed and the enable off.
//!
//! The handler cannot start a calculation or read a memory:
//!
//! ```compile_fail,E0599
//! # use oer_ip_espressif_ecc_block::{Calculation, Done};
//! # use oer_portable_machine_mmio::Host;
//! fn start(mut done: Done<Host<'_>>, calculation: Calculation) {
//!     done.poll(calculation);
//! }
//! ```

#[cfg(test)]
extern crate std;

use oer_portable_machine_mmio::{
    At, InterruptSource, On, Placement, ResetBy, ResetLine, Shut, SourceNumber, StandsOn,
};
use oer_portable_values_bounded::Index;
use oer_portable_values_counter::Hertz;

pub use registers::conf::{ModBase, SecurityMode, VerificationResult, WorkMode};
use registers::{
    Engine, Operands, Outputs, Status, clocks,
    conf::{ClkEn, KeyLength, MemClockGateForceOn, Reset, Start, Whole},
    free::Free,
    int_ena::CalcDoneIntEna,
    powers, resets,
};

/// The registers and the divisions, rendered from the unit's facts.
pub mod registers {
    include!(concat!(env!("OUT_DIR"), "/registers.rs"));
}
#[cfg(test)]
mod tests;

/// Words of a number of P-256.
///
/// SOURCE: `TRM_S31_V02_ECC`, 14.3.5: eight words of a 256-bit number.
pub const WORDS: usize = 8;

/// What the memories stand on: the block's clock and their own power. A value that shows the clock alone does not open
/// them.
pub type OperandsStandOn = (clocks::Block, powers::Memories);

/// A number of P-256 as the memories hold it, the least significant word
/// first.
pub type Number = [u32; WORDS];

/// A memory of the accelerator. What a work mode reads and where it answers
/// is the generated mode's description.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Memory {
    K,
    Px,
    Py,
    Qx,
    Qy,
    Qz,
}

impl Memory {
    /// Every one of them.
    pub const ALL: [Self; 6] = [Self::K, Self::Px, Self::Py, Self::Qx, Self::Qy, Self::Qz];
}

/// What the accelerator is to calculate, on P-256.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Calculation {
    pub work: WorkMode,
    /// The modulus of a modular work mode; the others do not read it.
    pub base: ModBase,
    pub security: SecurityMode,
}

impl Calculation {
    /// The configuration word of this calculation, with `start`. The block's
    /// own reset is never asked: it ends no calculation
    /// (`HW718_S31_ECC_20261222`).
    const fn word(self, start: Start) -> Whole {
        Whole {
            start,
            reset: Reset::None,
            key_length: KeyLength::P256,
            mod_base: self.base,
            work_mode: self.work,
            security_mode: self.security,
            clk_en: ClkEn::Gated,
            mem_clock_gate_force_on: MemClockGateForceOn::Gated,
        }
    }
}

/// The right to the handler that holds this block's [`Done`]: the switch of the
/// line its interrupt raises, closed but for the guards of [`Self::open`]. The
/// image's table gives it once the handler has its part, and a chip's
/// composition says so here.
pub trait Right {
    /// The line, open: its end closes it.
    type Open<'l>
    where
        Self: 'l;

    /// Open the line until the guard ends.
    fn open(&mut self) -> Self::Open<'_>;
}

/// No right to a handler: the end of a calculation is polled.
#[derive(Debug)]
pub struct Polled;

/// What an instance runs on, which its chip gives: the power of its memories, its gate, its reset
/// and its clock lie in words of other blocks. The driver takes it and switches the accelerator on
/// by it; the clock does not change as long as it is held.
pub trait Supply {
    /// Where the instance lies.
    type Place: Placement
        + ResetBy<resets::Block, Self::Reset>
        + StandsOn<clocks::Block, Self::Clocked>
        + StandsOn<OperandsStandOn, Self::Clocked>;
    /// The line that holds it in its reset.
    type Reset: ResetLine<resets::Block>;
    /// What shows that its gate is open, and that its memories have their power. The guard alone lends it.
    type Clocked;
    /// The instance on. The guard's end closes its gate, then takes its memories' power off.
    type On: Supplied<Reset = Self::Reset, Clocked = Self::Clocked>;
    /// The slowest clock the chip runs it on.
    const SLOWEST: Hertz;

    /// Its memories' power, then its gate opened, then its reset set and released.
    fn on(self) -> Self::On;
}

/// The guard of a [`Supply`] that is on.
pub trait Supplied {
    type Reset;
    type Clocked;

    /// Its clock's rate.
    fn rate(&self) -> Hertz;

    /// The line that holds the instance in its reset.
    fn reset_line(&self) -> &Self::Reset;

    /// The proof that opens the instance's registers ([`Ecc::clocked`]).
    fn clocked(&self) -> &Self::Clocked;
}

/// The accelerator, with the right `G` to its interrupt's handler, or without
/// one ([`Polled`]). Its gate may be shut, so it has no operation: each is
/// [`Clocked`]'s.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct Ecc<P: Placement, G = Polled> {
    engine: Shut<Engine<P>, clocks::Block>,
    operands: Shut<Operands<P>, OperandsStandOn>,
    status: Shut<Status<P>, clocks::Block>,
    right: G,
}

impl<P: Placement, G> Ecc<P, G> {
    /// The accelerator, as long as `clock`, the proof of its clock and of its memories' power, stands. Nothing is written.
    pub fn clocked<'c, C>(&'c mut self, clock: &'c C) -> Clocked<'c, P, G>
    where
        P: StandsOn<clocks::Block, C> + StandsOn<OperandsStandOn, C>,
    {
        Clocked {
            words: Words {
                engine: self.engine.opened(clock),
                operands: self.operands.opened(clock),
                status: self.status.opened(clock),
            },
            right: &mut self.right,
        }
    }
}

/// The accelerator with its gate open and its memories' power on.
pub struct Clocked<'c, P: Placement, G = Polled> {
    words: Words<On<'c, P>>,
    right: &'c mut G,
}

/// The interrupt handler's part: it clears the status of a [`Raising`]. It asks no proof of the clock: its line is
/// open as long as a [`Raising`] lives, and that borrows the proof.
#[must_use = "bind it, or no end of a calculation is told"]
pub struct Done<P: Placement> {
    status: Status<P>,
}

impl<I: Outputs> InterruptSource for Done<At<I>> {
    const SOURCE: SourceNumber = <Status<At<I>> as InterruptSource>::SOURCE;
}

impl<P: Placement> Done<P> {
    /// Clear the end of the calculation that raised the interrupt.
    pub fn acknowledge(&mut self) {
        self.status.trigger_int_clr_calc_done_int_clr();
    }
}

/// The accelerator, polled, and its handler's part, over its words. It writes
/// nothing: the block may have no clock yet, and its reset leaves the interrupt
/// off.
pub const fn split<P: Placement>(
    engine: Shut<Engine<P>, clocks::Block>,
    operands: Shut<Operands<P>, OperandsStandOn>,
    status: Status<P>,
) -> (Ecc<P>, Done<P>) {
    (
        Ecc {
            engine,
            operands,
            status: Shut::new(status),
            right: Polled,
        },
        Done { status },
    )
}

impl<P: Placement> Ecc<P> {
    /// Take in the right to the handler that holds this block's [`Done`].
    pub fn served<L: Right>(self, line: L) -> Ecc<P, L> {
        Ecc {
            engine: self.engine,
            operands: self.operands,
            status: self.status,
            right: line,
        }
    }
}

impl<P: Placement, L: Right> Ecc<P, L> {
    /// Give the right back.
    pub fn unserved(self) -> (Ecc<P>, L) {
        (
            Ecc {
                engine: self.engine,
                operands: self.operands,
                status: self.status,
                right: Polled,
            },
            self.right,
        )
    }
}

impl<'c, P: Placement, L: Right> Clocked<'c, P, L> {
    /// Run `calculation`, on P-256, over what the memories hold; its end
    /// raises the interrupt, whose line opens last. `reset` is the line that holds this
    /// instance in its reset, the end of a calculation that still runs when the guard
    /// goes: it alone ends one.
    ///
    /// SOURCE: `HW718_S31_ECC_20261222`.
    pub fn raise<R: ResetLine<resets::Block>>(
        self,
        calculation: Calculation,
        reset: &'c R,
    ) -> Raising<'c, P, L, R>
    where
        P: ResetBy<resets::Block, R>,
    {
        let Self { mut words, right } = self;
        words.clear();
        words.set_enable(CalcDoneIntEna::Enabled);
        words.start(calculation);
        Raising {
            _open: right.open(),
            enabled: Enabled { words, reset },
        }
    }
}

/// A calculation whose end is the interrupt. Its destructor ends it, whatever
/// the block does: the handler's line closed, the interrupt off and cleared,
/// the block reset, and zero written into every memory, since the reset leaves
/// them.
#[must_use = "the interrupt is enabled as long as this lives"]
pub struct Raising<'a, P: Placement, L: Right + 'a, R: ResetLine<resets::Block>> {
    // The line closes before the block is touched: fields end in their order.
    _open: L::Open<'a>,
    enabled: Enabled<'a, P, R>,
}

/// The block with its interrupt on.
struct Enabled<'a, P: Placement, R: ResetLine<resets::Block>> {
    words: Words<On<'a, P>>,
    reset: &'a R,
}

impl<P: Placement, R: ResetLine<resets::Block>> Drop for Enabled<'_, P, R> {
    fn drop(&mut self) {
        self.words.set_enable(CalcDoneIntEna::Disabled);
        self.words.clear();
        self.reset.assert();
        self.reset.release();
        self.words.erase();
    }
}

/// What its holder asks once the end was told. It begins no other calculation.
impl<P: Placement, L: Right, R: ResetLine<resets::Block>> Raising<'_, P, L, R> {
    /// Whether the raw status stands: an end the handler did not clear.
    pub fn is_untold(&self) -> bool {
        self.enabled.words.is_raised()
    }

    /// [`Clocked::verdict`].
    pub fn verdict(&self) -> VerificationResult {
        self.enabled.words.verdict()
    }

    /// [`Clocked::read`].
    pub fn read(&self, memory: Memory, number: &mut Number) {
        self.enabled.words.read(memory, number);
    }
}

/// A calculation whose end is polled, the interrupt off.
#[must_use = "poll it to its end"]
pub struct Polling<'a, P: Placement> {
    words: &'a Words<P>,
}

impl<P: Placement> Polling<'_, P> {
    /// Whether it ended.
    pub fn is_ended(&self) -> bool {
        self.words.is_raised()
    }
}

/// What needs no handler, with the right to one or without it.
impl<'c, P: Placement, G> Clocked<'c, P, G> {
    /// Hold the accelerator: the ECDSA block takes it from no calculation.
    pub fn hold(&mut self) {
        self.words.engine.modify_free(|word| {
            word.set_free(Free::Held);
        });
    }

    /// Run `calculation`, on P-256, over what the memories hold; its end is
    /// polled.
    pub fn poll(&mut self, calculation: Calculation) -> Polling<'_, On<'c, P>> {
        self.words.clear();
        self.words.start(calculation);
        Polling { words: &self.words }
    }

    /// What a check found, once its calculation ended.
    pub fn verdict(&self) -> VerificationResult {
        self.words.verdict()
    }

    /// Write `number` into `memory`'s first words.
    pub fn load(&mut self, memory: Memory, number: &Number) {
        for (index, word) in Index::every().zip(number) {
            self.words.store(memory, index, *word);
        }
    }

    /// Read the number in `memory`'s first words into `number`: a secret
    /// leaves the block for its reader's place alone.
    pub fn read(&self, memory: Memory, number: &mut Number) {
        self.words.read(memory, number);
    }

    /// Write zero into every word of every memory.
    pub fn erase(&mut self) {
        self.words.erase();
    }
}

/// The driver's words.
struct Words<P: Placement> {
    engine: Engine<P>,
    operands: Operands<P>,
    status: Status<P>,
}

impl<P: Placement> Words<P> {
    fn is_raised(&self) -> bool {
        self.status.read_int_raw().calc_done_int_raw()
    }

    fn set_enable(&mut self, enable: CalcDoneIntEna) {
        self.engine.modify_int_ena(|word| {
            word.set_calc_done_int_ena(enable);
        });
    }

    /// Clear the status a calculation left. The interrupt is off and its line
    /// closed: no [`Raising`] lives.
    fn clear(&self) {
        self.status.trigger_int_clr_calc_done_int_clr();
    }

    /// Select `calculation` with no start, then start it. The block runs
    /// nothing meanwhile.
    ///
    /// SOURCE: `ESP_IDF_4D80C1B2_S31_ECC_LL`, `ecc_ll_start_calc`: the
    /// configured word with its start, in a store of its own.
    fn start(&mut self, calculation: Calculation) {
        self.engine.store_conf(calculation.word(Start::Idle));
        self.engine.store_conf(calculation.word(Start::Start));
    }

    fn verdict(&self) -> VerificationResult {
        self.engine.read_conf().verification_result()
    }

    fn read(&self, memory: Memory, number: &mut Number) {
        for (index, word) in Index::every().zip(number) {
            *word = self.word(memory, index);
        }
    }

    /// Write zero into every word of every memory.
    ///
    /// SOURCE: `ESP_IDF_4D80C1B2_S31_ECC_LL`, `clear_param_registers`: the
    /// twelve words of each, whatever the curve.
    fn erase(&mut self) {
        for memory in Memory::ALL {
            for index in Index::every() {
                self.store(memory, index, 0);
            }
        }
    }

    fn store(&mut self, memory: Memory, index: Index<{ registers::k::COUNT }>, value: u32) {
        match memory {
            Memory::K => self.operands.modify_k(index, |word| {
                word.set_data(value);
            }),
            Memory::Px => self.operands.modify_px(index, |word| {
                word.set_data(value);
            }),
            Memory::Py => self.operands.modify_py(index, |word| {
                word.set_data(value);
            }),
            Memory::Qx => self.operands.modify_qx(index, |word| {
                word.set_data(value);
            }),
            Memory::Qy => self.operands.modify_qy(index, |word| {
                word.set_data(value);
            }),
            Memory::Qz => self.operands.modify_qz(index, |word| {
                word.set_data(value);
            }),
        }
    }

    fn word(&self, memory: Memory, index: Index<{ registers::k::COUNT }>) -> u32 {
        match memory {
            Memory::K => self.operands.read_k(index).data(),
            Memory::Px => self.operands.read_px(index).data(),
            Memory::Py => self.operands.read_py(index).data(),
            Memory::Qx => self.operands.read_qx(index).data(),
            Memory::Qy => self.operands.read_qy(index).data(),
            Memory::Qz => self.operands.read_qz(index).data(),
        }
    }
}
