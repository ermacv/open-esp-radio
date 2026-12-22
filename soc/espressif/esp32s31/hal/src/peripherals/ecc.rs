//! The ECC accelerator's owners: its words and its status
//! (`ip/espressif/ecc`), and the power of its memories. Its gate and its reset
//! are lent by the crypto clocks (`Hardware::crypto_clocks`). Adopting the
//! parts performs no hardware writes.

pub use oer_ip_espressif_ecc_block::{
    Accelerator, Calculation, Done, Memory, ModBase, Number, Polled, Raising, SecurityMode,
    VerificationResult, WorkMode,
    registers::{Engine as EccEngine, Status as EccStatus},
    split,
};
use oer_portable_mmio::{At, Placement};
use oer_soc_espressif_esp32s31_pac::{
    efuse, hp_sys_clkrst, hp_system, instances, ownership::EccPeripherals,
};

/// Where the accelerator lies.
pub type EccPlacement = At<instances::Ecc>;

/// Where its memories' power lies.
pub type EccMemoriesPlacement = At<instances::HpSys>;

/// The accelerator, split once from Root.
pub struct EccParts {
    /// The driver's words.
    pub engine: EccEngine<EccPlacement>,
    /// The status of a calculation, source 57's: the image gives it a place,
    /// where the driver and the interrupt's handler reach it ([`split`]).
    pub status: EccStatus<EccPlacement>,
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

/// The power of the accelerator's memories.
pub struct EccMemories<P: Placement = EccMemoriesPlacement>(hp_system::EccMemoryPower<P>);

impl<P: Placement> EccMemories<P> {
    /// The power over its part.
    pub const fn new(part: hp_system::EccMemoryPower<P>) -> Self {
        Self(part)
    }

    /// Take the memories' power from the hardware's control and switch it on.
    ///
    /// SOURCE: ESP_IDF_4D80C1B2_S31_ECC_CLOCKS, `ecc_ll_power_up`, in its
    /// order of stores.
    pub fn power_up(&mut self) {
        self.0.modify_ecc_mem_lp_ctrl(|word| {
            word.clear_ecc_mem_lp_en();
        });
        self.0.modify_ecc_mem_lp_ctrl(|word| {
            word.set_ecc_mem_lp_force_ctrl();
        });
    }

    /// Their word, as it lies.
    pub fn read(&self) -> hp_system::ecc_mem_lp_ctrl::R {
        self.0.read_ecc_mem_lp_ctrl()
    }

    /// Switch the memories off.
    ///
    /// SOURCE: ESP_IDF_4D80C1B2_S31_ECC_CLOCKS, `ecc_ll_power_down`.
    pub fn power_down(&mut self) {
        self.0.modify_ecc_mem_lp_ctrl(|word| {
            word.set_ecc_mem_lp_en();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{vec, vec::Vec};

    #[test]
    fn the_memories_are_switched_on_out_of_the_hardware_s_control_and_off_again() {
        let mut words: Vec<u32> = vec![0; instances::hp_sys::SIZE.div_ceil(4)];
        let part = hp_system::EccMemoryPower::host(&mut words).expect("memory holds the part");
        let mut memories = EccMemories::new(part);
        memories.power_down();
        assert!(memories.0.read_ecc_mem_lp_ctrl().ecc_mem_lp_en());
        memories.power_up();
        let word = memories.0.read_ecc_mem_lp_ctrl();
        assert!(!word.ecc_mem_lp_en() && word.ecc_mem_lp_force_ctrl());
        memories.power_down();
        let word = memories.0.read_ecc_mem_lp_ctrl();
        assert!(word.ecc_mem_lp_en() && word.ecc_mem_lp_force_ctrl());
    }
}
