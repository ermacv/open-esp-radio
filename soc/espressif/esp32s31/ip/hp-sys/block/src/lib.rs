#![no_std]
#![forbid(unsafe_code)]

//! `HP_SYS`, the system's registers: the power of the ECC accelerator's memories
//! ([`EccMemories`]) and the four software interrupt lines ([`software_interrupt`]).

#[cfg(test)]
extern crate std;

use oer_portable_machine_mmio::{At, Placement};
pub use oer_soc_espressif_esp32s31_pac::hp_system::ecc_mem_lp_ctrl::EccMemLpEn;
use oer_soc_espressif_esp32s31_pac::{hp_system, instances};

pub mod software_interrupt;

/// The power of the accelerator's memories.
pub struct EccMemories<P: Placement = At<instances::HpSys>>(hp_system::EccMemoryPower<P>);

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
            word.set_ecc_mem_lp_en(EccMemLpEn::On);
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
            word.set_ecc_mem_lp_en(EccMemLpEn::Off);
        });
    }
}

#[cfg(test)]
mod tests;
