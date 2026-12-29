//! The code by which the PMU gates the modem's clocks in the active state.

use oer_portable_machine_mmio::Placement;
use oer_soc_espressif_esp32s31_pac::pmu::{
    PmuModemGating, hp_active_icg_modem, hp_active_icg_modem::HpActiveDigIcgModemCode,
};

use crate::Placed;

#[cfg(test)]
mod tests;

/// The modem's code and the triggers that make it count.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct ModemGating<P: Placement = Placed> {
    part: PmuModemGating<P>,
}

impl<P: Placement> ModemGating<P> {
    /// The device over its partition.
    pub const fn new(part: PmuModemGating<P>) -> Self {
        Self { part }
    }

    /// Gate the modem's clocks by the code of an active modem, and make it count: the update of the
    /// modem's gates, then that of the switch.
    ///
    /// SOURCE: ESP_IDF_4D59230D_S31_PMU_ACTIVE_ICG, ESP_HAL_63E97BE_S31_MODEM_CLOCK_MAP,
    /// S31_PMU_HEADERS; ESP-IDF 4d80c1b2 `port/esp32s31/pmu_init.c:93-95,137-139`.
    pub fn gate_as_active(&mut self) {
        self.gate_by(HpActiveDigIcgModemCode::Active);
    }

    /// Gate them by the code of a modem that sleeps, its value at power-on.
    ///
    /// SOURCE: S31_PMU_HEADERS (the code's reset value 0,
    /// `HpActiveDigIcgModemCode::Sleep`), ESP_IDF_4D59230D_S31_PMU_ACTIVE_ICG.
    pub fn gate_as_asleep(&mut self) {
        self.gate_by(HpActiveDigIcgModemCode::Sleep);
    }

    fn gate_by(&mut self, code: HpActiveDigIcgModemCode) {
        self.part.modify_hp_active_icg_modem(|w| {
            w.set_hp_active_dig_icg_modem_code(code.into());
        });
        self.part.trigger_imm_modem_icg_update_dig_icg_modem_en();
        self.part.trigger_imm_sleep_sysclk_update_dig_icg_switch();
    }

    /// The word of the modem's code as it stands: an observation. No operation here reads it to decide.
    pub fn modem_code(&self) -> hp_active_icg_modem::R {
        self.part.read_hp_active_icg_modem()
    }
}
