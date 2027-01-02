//! The bootstrap's SoC initialization, which `esp_hal::init` and the
//! ESP-IDF application startup did before the bootstrap owned the chip:
//! hart 1 contained, the three APM access-path filters opened. The generator of random
//! numbers, which both start here, is the program's, which has it run for a draw alone (`drivers/entropy`). The PMS words are the vendor's loader's and
//! stay as found. The memory attributes are none of this: the bootstrap's entry
//! programs their whole chain, the PSRAM's among them.
//!
//! SOURCE: esp-hal 1f646c5 `esp-hal/src/soc/esp32s31/mod.rs:22-141`
//! (`riscv_preinit`),
//! `esp-hal/src/soc/esp32s31/cpu_control.rs:6-96` (hart 1 stalled and held),
//! `esp-hal/src/soc/mod.rs:81-565` (`init`: the APM filters),
//! ESP-IDF 4d80c1b2
//! `components/soc/esp32s31/register/soc/{lp_apm,hp_apm,hp_mem_apm}_reg.h`
//! (`FUNC_CTRL`: the masters' filter enables).

use oer_portable_machine_mmio::{ChipPlaces, Places};
use oer_soc_espressif_esp32s31_pac::{
    hp_apm::HpApmFilter, hp_mem_apm::HpMemApmFilter, instances, lp_apm::LpApmFilter,
};
use oer_soc_espressif_esp32s31_platform::core_control::CoreControlRegisters;

/// The core-control words at the places of `P`.
type CoresAt<P> = CoreControlRegisters<
    <P as Places>::At<instances::Pmu>,
    <P as Places>::At<instances::HpSys>,
    <P as Places>::At<instances::HpSysClkrst>,
    <P as Places>::At<instances::LpAonClkrst>,
    <P as Places>::At<instances::LpSys>,
>;

/// The SoC words the bootstrap initializes: the three APM filters and the core-control words that
/// contain hart 1.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct Soc<P: Places = ChipPlaces> {
    lp_apm: LpApmFilter<P::At<instances::LpApm>>,
    hp_apm: HpApmFilter<P::At<instances::HpApm>>,
    hp_mem_apm: HpMemApmFilter<P::At<instances::HpMemApm>>,
    cores: CoresAt<P>,
}

impl<P: Places> Soc<P> {
    /// Own the bootstrap's SoC parts and the core-control words.
    pub(crate) const fn new(
        lp_apm: LpApmFilter<P::At<instances::LpApm>>,
        hp_apm: HpApmFilter<P::At<instances::HpApm>>,
        hp_mem_apm: HpMemApmFilter<P::At<instances::HpMemApm>>,
        cores: CoresAt<P>,
    ) -> Self {
        Self {
            lp_apm,
            hp_apm,
            hp_mem_apm,
            cores,
        }
    }
}

impl<P: Places> Soc<P> {
    /// Hold the secondary harts and open the filters. Writes alone, with no wait and no failure.
    pub fn initialize(&mut self) {
        self.cores.contain_secondaries();
        self.open_filters();
    }

    /// Open the three access-path filters: the low-power system's, the harts' system's and its
    /// memory's.
    fn open_filters(&mut self) {
        self.lp_apm.modify_func_ctrl(|w| {
            w.clear_m0_func_en()
                .clear_m1_func_en()
                .clear_m2_func_en()
                .clear_m3_func_en();
        });
        self.hp_apm.modify_func_ctrl(|w| {
            w.clear_m0_func_en()
                .clear_m1_func_en()
                .clear_m2_func_en()
                .clear_m3_func_en()
                .clear_m4_func_en()
                .clear_m5_func_en()
                .clear_m6_func_en();
        });
        self.hp_mem_apm.modify_func_ctrl(|w| {
            w.clear_m0_func_en()
                .clear_m1_func_en()
                .clear_m2_func_en()
                .clear_m3_func_en()
                .clear_m4_func_en()
                .clear_m5_func_en();
        });
    }
}

#[cfg(test)]
mod tests;
