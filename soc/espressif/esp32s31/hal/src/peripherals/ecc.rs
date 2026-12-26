//! The ECC accelerator's owners: its words and its status
//! (`ip/espressif/ecc`), and the power of its memories. Its gate and its reset
//! are lent by the crypto clocks (`Hardware::crypto_clocks`). Adopting the
//! parts performs no hardware writes.

use core::marker::PhantomData;
pub use oer_ip_espressif_ecc_block::{
    Calculation, Done, Ecc, Memory, ModBase, Number, Polled, Polling, Raising, Right, SecurityMode,
    VerificationResult, WorkMode,
    registers::{Engine, Status},
    split,
};
use oer_ip_espressif_ecc_block::{Supply, registers::resets};
use oer_portable_machine_mmio::{At, Placement, ResetBy};
use oer_portable_values_counter::Hertz;
pub use oer_soc_espressif_esp32s31_ip_hp_sys_block::EccMemories;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{CryptoSource, EccClock, EccLine};
use oer_soc_espressif_esp32s31_pac::{efuse, hp_sys_clkrst, instances, ownership::EccPeripherals};

use super::crypto_clocks::CryptoClocksPlacement;
use crate::system::boot::XTAL;

/// Where the accelerator lies.
pub type EccPlacement = At<instances::Ecc>;

/// Where its memories' power lies.
pub type EccMemoriesPlacement = At<instances::HpSys>;

/// What the accelerator runs on here: its view of the crypto clocks and its memories' power, both
/// lent. `E` is where the accelerator lies.
pub struct EccSupply<'h, E = EccPlacement, C = CryptoClocksPlacement, M = EccMemoriesPlacement>
where
    C: Placement,
    M: Placement,
{
    clock: EccClock<'h, C>,
    memories: &'h mut EccMemories<M>,
    place: PhantomData<fn() -> E>,
}

impl<'h, E, C: Placement, M: Placement> EccSupply<'h, E, C, M> {
    /// Over its two parts. Nothing is written.
    pub const fn new(clock: EccClock<'h, C>, memories: &'h mut EccMemories<M>) -> Self {
        Self {
            clock,
            memories,
            place: PhantomData,
        }
    }
}

/// The 240 MHz reference's rate.
///
/// SOURCE: the model's clock source `PLL_F240M` (`registers/chip.toml`).
const REFERENCE_240: Hertz = Hertz::constant::<240_000_000>();

impl<'h, E, C: Placement, M: Placement> Supply for EccSupply<'h, E, C, M>
where
    E: Placement + ResetBy<resets::Block, EccLine<'h, C>>,
{
    type Place = E;
    type Reset = EccLine<'h, C>;
    const SLOWEST: Hertz = XTAL;

    fn rate(&self) -> Hertz {
        match self.clock.source() {
            CryptoSource::Crystal => XTAL,
            CryptoSource::Reference240(_) => REFERENCE_240,
        }
    }

    fn reset_line(&self) -> &EccLine<'h, C> {
        self.clock.reset_line()
    }

    fn switch_on(&mut self) {
        self.memories.power_up();
        self.clock.run_from_reset();
    }

    fn switch_off(&mut self) {
        self.clock.close();
        self.memories.power_down();
    }
}

/// The accelerator, split once from Root.
pub struct EccParts {
    /// The driver's words.
    pub engine: Engine<EccPlacement>,
    /// The status of a calculation, source 57's, of which the driver and the
    /// interrupt's handler each hold a value ([`split`]).
    pub status: Status<EccPlacement>,
    pub memories: EccMemories,
    pub surroundings: EccSurroundings,
}

/// What else the accelerator's clock and its constant-time mode hang on, as
/// the words themselves: no operation is over them yet.
pub struct EccSurroundings {
    /// The divider after the crypto blocks' selector, HMAC's, ECC's and
    /// ECDSA's.
    pub divider: hp_sys_clkrst::EccClockDivider,
    /// The eFuse's forced constant-time mode and DPA level.
    pub fuses: efuse::EccFuses,
}

impl EccParts {
    pub(crate) fn new(parts: EccPeripherals) -> Self {
        Self {
            engine: parts.ecc_engine,
            status: parts.ecc_status,
            memories: EccMemories::new(parts.ecc_memory_power),
            surroundings: EccSurroundings {
                divider: parts.ecc_clock_divider,
                fuses: parts.ecc_fuses,
            },
        }
    }
}

#[cfg(test)]
mod tests;
