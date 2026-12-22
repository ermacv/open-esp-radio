#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::disallowed_types,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

//! `HP_SYS`, the system's registers: one device of them, [`EccMemories`].

#[cfg(test)]
extern crate std;

use oer_portable_machine_mmio::{At, Placement};
use oer_soc_espressif_esp32s31_pac::{hp_system, instances};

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
mod tests;
