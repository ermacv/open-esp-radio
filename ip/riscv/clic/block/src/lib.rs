#![no_std]
#![forbid(unsafe_code)]

//! A hart's core-local interrupt controller, RISC-V's CLIC, as the hart itself reaches it.
//!
//! Every hart reaches its own at the same address, so each type has its hart by its first argument and every
//! store takes the proof that the code runs there ([`OnHart`]). [`Parts`] is at rest: it may be made for a hart
//! and go to it, and does nothing. [`Clic`] is the same on its hart, and never leaves it.
//!
//! A line is four byte registers (pending, enable, attribute and control: SOURCE
//! `ESP_IDF_4D59230D_S31_CLIC` lines 113-160 and `HW_S31_CLIC_LINE_BYTES_20261119`), each changed by its
//! own byte access, so a change of one never writes another, and the attribute byte keeps its privilege
//! mode. The attribute and the control byte are the controller's alone. The pending and the enable bytes are stored
//! by every context of the hart ([`Bytes`]), a whole byte each time, and read back by none of them: what was stored
//! they hold.
//!
//! The registers' names are the chips' of one maker; what the bytes do is RISC-V's draft's.

#[cfg(test)]
extern crate std;

use oer_portable_machine_mmio::Placement;
use oer_portable_machine_riscv::{
    OnHart,
    clic::{Control, LevelBits},
};
use oer_portable_values_bounded::{Index, bits::U32};

/// The registers and the divisions, rendered from the unit's facts.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "generated, for good: the value form of a one-bit field (`assign_`) takes the bit's value, one fact and not a choice of behaviour; a literal has the pair without an argument"
)]
pub mod registers {
    include!(concat!(env!("OUT_DIR"), "/registers.rs"));
}
use registers::{Config, Enables, Lines, Pending, attr};

#[cfg(test)]
mod tests;

/// The lines of the controller, those of the hart itself among them.
pub const LINES: usize = registers::ip::COUNT;

/// Hart `H`'s pending and enable bytes, which every context of the hart stores.
pub struct Bytes<'b, const H: u8, P: Placement> {
    pending: &'b Pending<H, P>,
    enables: &'b Enables<H, P>,
}

impl<const H: u8, P: Placement> Clone for Bytes<'_, H, P> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<const H: u8, P: Placement> Copy for Bytes<'_, H, P> {}

impl<'b, const H: u8, P: Placement> Bytes<'b, H, P> {
    /// The two of one hart.
    pub const fn new(pending: &'b Pending<H, P>, enables: &'b Enables<H, P>) -> Self {
        Self { pending, enables }
    }

    /// The enable byte of `line`.
    pub const fn enable(self, line: Index<LINES>) -> EnableByte<'b, H, P> {
        EnableByte {
            enables: self.enables,
            line,
        }
    }

    /// Clear the pending byte of `line`.
    #[inline(always)]
    pub fn clear(self, line: Index<LINES>, hart: &OnHart<H>) {
        self.pending.clear_line(line, hart);
    }
}

/// The enable byte of one line on hart `H`, the line fixed as it is made: two stores of the whole byte, which read
/// nothing. The controller enters no line whose byte is zero.
///
/// SOURCE: `HW_S31_CLIC_LINE_BYTES_20261119` (a store of the byte changes no other). An
/// entry comes at the first instruction behind a closing store at the latest
/// (`HW_S31_CLIC_ENTRY_BEHIND_A_CLOSING_STORE_20261225`).
pub struct EnableByte<'b, const H: u8, P: Placement> {
    enables: &'b Enables<H, P>,
    line: Index<LINES>,
}

impl<const H: u8, P: Placement> Clone for EnableByte<'_, H, P> {
    fn clone(&self) -> Self {
        Self {
            enables: self.enables,
            line: self.line,
        }
    }
}

impl<const H: u8, P: Placement> EnableByte<'_, H, P> {
    /// Let the line enter.
    #[inline(always)]
    pub fn open(&self, hart: &OnHart<H>) {
        self.enables.enable_line(self.line, hart);
    }

    /// Let it not.
    #[inline(always)]
    pub fn close(&self, hart: &OnHart<H>) {
        self.enables.disable_line(self.line, hart);
    }
}

/// Give a hart's controller `bits` level bits, keeping its other configuration fields.
pub fn set_level_bits<const H: u8, P: Placement>(config: &mut Config<H, P>, bits: LevelBits) {
    config.modify_int_config(|config| {
        // At most eight, so the field of four bits holds them.
        config.set_mnlbits(U32::field::<0>(u32::from(bits.bits())));
    });
}

/// What hart `H`'s controller alone writes, at rest: no code of the hart runs on it yet.
///
/// A part of one hart's is not taken for another's, though both lie at one address:
///
/// ```
/// use oer_ip_riscv_clic_block::{Parts, registers::{Config, Lines}};
/// use oer_portable_machine_mmio::Placement;
/// fn of_one_hart<P: Placement>(lines: Lines<1, P>, config: Config<1, P>) -> Parts<1, P> {
///     Parts::new(lines, Some(config))
/// }
/// ```
///
/// ```compile_fail,E0308
/// use oer_ip_riscv_clic_block::{Parts, registers::{Config, Lines}};
/// use oer_portable_machine_mmio::Placement;
/// fn of_two<P: Placement>(lines: Lines<1, P>, config: Config<0, P>) -> Parts<1, P> {
///     Parts::new(lines, Some(config)) // the level bits of hart 0
/// }
/// ```
#[must_use = "dropping them loses the hart's lines for good"]
pub struct Parts<const H: u8, P: Placement> {
    lines: Lines<H, P>,
    config: Option<Config<H, P>>,
}

impl<const H: u8, P: Placement> Parts<H, P> {
    /// The hart's lines, and its level bits where the controller sets them: none where they are set already.
    pub const fn new(lines: Lines<H, P>, config: Option<Config<H, P>>) -> Self {
        Self { lines, config }
    }

    /// The controller, on its hart: with `bits` level bits where it has them to set. Every line stays as it is.
    ///
    /// Another hart's proof does not make it: that hart would reach its own controller through these parts.
    ///
    /// ```
    /// use oer_ip_riscv_clic_block::{Clic, Parts};
    /// use oer_portable_machine_mmio::Placement;
    /// use oer_portable_machine_riscv::{OnHart, clic::LevelBits};
    /// fn on_its<const H: u8, P: Placement>(parts: Parts<H, P>, hart: OnHart<H>) -> Clic<H, P> {
    ///     parts.on(hart, LevelBits::constant::<3>())
    /// }
    /// ```
    ///
    /// ```compile_fail,E0308
    /// use oer_ip_riscv_clic_block::{Clic, Parts};
    /// use oer_portable_machine_mmio::Placement;
    /// use oer_portable_machine_riscv::{OnHart, clic::LevelBits};
    /// fn on_another<P: Placement>(parts: Parts<1, P>, hart: OnHart<0>) -> Clic<1, P> {
    ///     parts.on(hart, LevelBits::constant::<3>()) // hart 0 runs here
    /// }
    /// ```
    pub fn on(self, hart: OnHart<H>, bits: LevelBits) -> Clic<H, P> {
        let Self { lines, mut config } = self;
        if let Some(config) = config.as_mut() {
            set_level_bits(config, bits);
        }
        Clic {
            lines,
            _config: config,
            hart,
        }
    }
}

/// Hart `H`'s controller, on that hart. It writes a line's wiring, and enables none: a line's enable byte is its
/// holder's ([`EnableByte`]).
///
/// ```compile_fail,E0277
/// use oer_ip_riscv_clic_block::Clic;
/// use oer_portable_machine_mmio::Placement;
/// fn send<T: Send>() {}
/// fn leaves<P: Placement>() {
///     send::<Clic<0, P>>(); // it stays on its hart
/// }
/// ```
#[must_use = "dropping the controller loses the hart's lines for good"]
pub struct Clic<const H: u8, P: Placement> {
    lines: Lines<H, P>,
    /// The writer of the level bits, retained once it set them.
    _config: Option<Config<H, P>>,
    /// The words reach the controller of the hart that runs.
    hart: OnHart<H>,
}

impl<const H: u8, P: Placement> Clic<H, P> {
    /// Wire a closed `line` for a source that is routed to it, at the level of `control`. It stays closed, and its
    /// pending byte, which follows the source, is neither read nor written.
    pub fn wire(&mut self, line: Index<LINES>, control: Control) {
        self.attributes(line, ROUTED_TRIGGER, control);
    }

    /// Wire a closed `line` for software's pends alone, at the level of `control`: an edge, and the pending byte
    /// cleared with the trigger an edge already. It stays closed. `bytes` are the hart's.
    pub fn wire_task<Q: Placement>(
        &mut self,
        line: Index<LINES>,
        control: Control,
        bytes: Bytes<'_, H, Q>,
    ) {
        self.attributes(line, TASK_TRIGGER, control);
        bytes.clear(line, &self.hart);
    }

    /// Leave `line` as one that nobody serves, at the level of `control`: closed first, whatever it was, so that it
    /// is never open with another level or trigger than its own. Its pending bit is kept. `bytes` are the hart's.
    pub fn vacate<Q: Placement>(
        &mut self,
        line: Index<LINES>,
        control: Control,
        bytes: Bytes<'_, H, Q>,
    ) {
        bytes.enable(line).close(&self.hart);
        self.attributes(line, ROUTED_TRIGGER, control);
    }

    /// The attribute byte, hardware-vectored with `trigger`, its privilege mode kept, then the level byte.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2 `components/soc/esp32s31/include/soc/clic_reg.h`
    /// `:113-160` (the four byte registers); `HW_S31_CLIC_LINE_BYTES_20261119`
    /// (a store of one byte changes it and no other).
    fn attributes(&mut self, line: Index<LINES>, trigger: attr::Trig, control: Control) {
        self.lines.modify_attr(line, |byte| {
            byte.set_shv(attr::Shv::Vectored).set_trig(trigger);
        });
        self.lines.modify_ctl(line, |byte| {
            byte.set_ctl(control.byte());
        });
    }
}

/// The trigger of a line whose source is routed to it: level, its
/// pending bit following the source.
///
/// SOURCE: `ESP_HAL_1F646C5_CLIC_LEVEL_LINES` in the unit's facts.
const ROUTED_TRIGGER: attr::Trig = attr::Trig::PositiveLevel;

/// The trigger of a level task's line: positive edge, the one trigger whose
/// pending bit is software's, so that its raisers pend it and the vectored
/// entry clears it.
///
/// SOURCE: `HW1_S31_CLIC_20261026` (a software-set positive-edge pending bit
/// vectored once and read clear after the entry);
/// `HW_S31_CLIC_LEVELS_SOFTWARE_PEND_20261118` and
/// `HW_S31_CLIC_LINE_BYTES_20261119` (line 34 bound positive-edge, its
/// pending bit cleared before its enable, entered once a pend).
const TASK_TRIGGER: attr::Trig = attr::Trig::PositiveEdge;
