//! The ECC accelerator's owners: its words and its status
//! (`ip/espressif/ecc`), and the power of its memories. Its gate and its reset
//! are lent by the crypto clocks (`Hardware::crypto_clocks`). Adopting the
//! parts performs no hardware writes.

use core::marker::PhantomData;
use oer_ip_espressif_ecc_block::registers::{clocks, resets};
pub use oer_ip_espressif_ecc_block::{
    Calculation, Clocked, Done, Ecc, Memory, ModBase, Number, Polled, Polling, Raising, Right,
    SecurityMode, VerificationResult, WorkMode,
    registers::{Engine, Status},
    split,
};
pub use oer_ip_espressif_ecc_block::{Supplied, Supply};
use oer_portable_machine_mmio::{At, Placement, ResetBy, Shut, StandsOn};
use oer_portable_values_counter::Hertz;
pub use oer_soc_espressif_esp32s31_ip_hp_sys_block::EccMemories;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{CryptoSource, EccClock, EccLine};
use oer_soc_espressif_esp32s31_pac::{efuse, hp_sys_clkrst, instances, ownership::EccPeripherals};

use super::crypto_clocks::CryptoClocksPlacement;
use oer_soc_espressif_esp32s31_pac::clock_sources::{PLL_F240M, XTAL};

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

impl<'h, E, C: Placement, M: Placement> Supply for EccSupply<'h, E, C, M>
where
    E: Placement + ResetBy<resets::Block, EccLine<'h, C>> + StandsOn<clocks::Block, EccClocked>,
{
    type Place = E;
    type Reset = EccLine<'h, C>;
    type Clocked = EccClocked;
    type On = EccOn<'h, C, M>;
    const SLOWEST: Hertz = XTAL;

    fn on(self) -> EccOn<'h, C, M> {
        self.memories.power_up();
        self.clock.run_from_reset();
        EccOn {
            clock: self.clock,
            memories: self.memories,
            clocked: EccClocked(()),
        }
    }
}

/// The proof that ECC's gate is open, and that its memories have their power. The first alone is what the chip's facts
/// name; that the second stands before it is held by [`EccSupply`], the one maker.
///
/// ```compile_fail,E0603
/// let _forged = oer_soc_espressif_esp32s31_hal::peripherals::ecc::EccClocked(());
/// ```
pub struct EccClocked(());

/// [`EccOn`] opens the gate of this instance.
impl StandsOn<clocks::Block, EccClocked> for EccPlacement {}

/// The accelerator with its memories' power on and its gate open. Its end closes the gate, then
/// takes the power off.
#[must_use = "the accelerator goes off with its guard"]
pub struct EccOn<'h, C = CryptoClocksPlacement, M = EccMemoriesPlacement>
where
    C: Placement,
    M: Placement,
{
    clock: EccClock<'h, C>,
    memories: &'h mut EccMemories<M>,
    clocked: EccClocked,
}

impl<'h, C: Placement, M: Placement> Supplied for EccOn<'h, C, M> {
    type Reset = EccLine<'h, C>;
    type Clocked = EccClocked;

    fn rate(&self) -> Hertz {
        match self.clock.source() {
            CryptoSource::Crystal => XTAL,
            CryptoSource::Reference240 => PLL_F240M,
        }
    }

    fn reset_line(&self) -> &EccLine<'h, C> {
        self.clock.reset_line()
    }

    fn clocked(&self) -> &EccClocked {
        &self.clocked
    }
}

impl<C: Placement, M: Placement> Drop for EccOn<'_, C, M> {
    fn drop(&mut self) {
        self.clock.close();
        self.memories.power_down();
    }
}

/// The accelerator, split once from Root.
pub struct EccParts {
    /// The driver's words, behind the gate of its clock.
    pub engine: Shut<Engine<EccPlacement>, clocks::Block>,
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
    /// Measure the accelerator behind the power of its memories: a word of the first memory, one of the last and one of
    /// control, with the power on, off, and on again. `step` is told each access before it is made, `read` each word.
    pub fn measure_memories(
        &mut self,
        clock: &EccClock<'_>,
        mut step: impl FnMut(u32),
        mut read: impl FnMut(u32),
    ) {
        use oer_ip_espressif_ecc_block::registers::free::Free;
        use oer_portable_machine_mmio::Fence;
        use oer_portable_values_bounded::Index;
        const FIRST: Index<12> = Index::constant::<0>();
        const LAST: Index<12> = Index::constant::<11>();
        self.memories.power_up();
        clock.run_from_reset();
        let clocked = EccClocked(());
        let mut engine = self.engine.opened(&clocked);
        step(1);
        engine.modify_k(FIRST, |w| {
            w.set_data(0x5a5a_1234);
        });
        engine.modify_qz(LAST, |w| {
            w.set_data(0x3c3c_5678);
        });
        engine.modify_free(|w| {
            w.set_free(Free::Held);
        });
        engine.order(Fence::All);
        step(2);
        read(engine.read_k(FIRST).data());
        read(engine.read_qz(LAST).data());
        read(u32::from(engine.read_free().free() == Free::Held));
        step(3);
        self.memories.power_down();
        let power = self.memories.read();
        read(
            power.ecc_mem_lp_mode().get()
                | u32::from(power.ecc_mem_lp_en()) << 2
                | u32::from(power.ecc_mem_lp_force_ctrl()) << 3,
        );
        step(4);
        read(engine.read_k(FIRST).data());
        step(5);
        read(engine.read_qz(LAST).data());
        step(6);
        engine.modify_k(FIRST, |w| {
            w.set_data(0xa5a5_4321);
        });
        engine.order(Fence::All);
        step(7);
        read(engine.read_k(FIRST).data());
        step(8);
        read(u32::from(engine.read_free().free() == Free::Held));
        step(9);
        engine.modify_free(|w| {
            w.set_free(Free::Free);
        });
        engine.order(Fence::All);
        step(10);
        read(u32::from(engine.read_free().free() == Free::Held));
        step(11);
        self.memories.power_up();
        read(engine.read_k(FIRST).data());
        read(engine.read_qz(LAST).data());
        read(u32::from(engine.read_free().free() == Free::Held));
        step(12);
        engine.modify_k(FIRST, |w| {
            w.set_data(0x1357_2468);
        });
        engine.order(Fence::All);
        read(engine.read_k(FIRST).data());
        step(13);
        clock.close();
        self.memories.power_down();
        step(14);
    }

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
