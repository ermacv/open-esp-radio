//! The radio's power words as the bootstrap leaves them to a program: what a
//! reset kept of the program before is put at its power-on value, so that a
//! program that leaves the radio off runs without it.
//!
//! The software reset keeps the PMU's words, the watchdog's does not
//! (`HW_S31_WARM_RESETS_PMU_20261128`): after a reset with RF open the sixteen
//! RF circuits stay powered, the baseband's analog bus with them, and the modem's
//! gates stand by the code of an active modem.
//!
//! A departure from the vendor: its start never writes the RF circuits' word, and
//! its `pmu_init` switches the other two on at every start, radio or not. Ours
//! leaves both to the radio, which takes them when it starts: the code with the
//! first hold of a modem clock, the analog bus with the PHY's registration.
//!
//! SOURCE: ESP-IDF 4d80c1b2
//! `components/esp_hw_support/port/esp32s31/pmu_param.c:42,133` (`xpd_bb_i2c = 1`,
//! `icg_modem.code = PMU_HP_ICG_MODEM_CODE_ACTIVE`).

use oer_portable_machine_mmio::{At, Placement};
use oer_soc_espressif_esp32s31_ip_pmu_block::{ActivePower, Plls};
use oer_soc_espressif_esp32s31_pac::{instances, pmu::PmuRadio};

#[cfg(test)]
mod tests;

/// The PMU's radio words, the bootstrap's to put at rest.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct RadioPower<P: Placement = At<instances::Pmu>> {
    pmu: PmuRadio<P>,
}

impl<P: Placement> RadioPower<P> {
    /// Own the PMU's radio words.
    pub(crate) const fn new(pmu: PmuRadio<P>) -> Self {
        Self { pmu }
    }

    /// Put the radio's power at its power-on value, whatever it held: the RF
    /// circuits off (`RF_PWC`), the baseband's analog bus off (a bit of `active`'s
    /// word), the modem's gates by the code of a modem that sleeps. No wait.
    ///
    /// It comes after the bootstrap's last use of the analog bus. Under this code
    /// the clock maps of a sleeping modem count, and they are empty, the bus
    /// master's among them. Today the loader's force bit
    /// (`MODEM_LPCON.CLK_CONF_FORCE_ON.CLK_I2C_MST_FO`) keeps that clock open all the
    /// same; the vendor's later loader sets no such bit and opens three maps and
    /// the active code in its place.
    ///
    /// SOURCE: the register model (`pmu.toml`, each reset 0);
    /// `HW_S31_RADIO_POWER_ON_WORDS_20261128`, the three after a power cycle;
    /// `HW_S31_WARM_RESETS_PMU_20261128`, the three kept by three of three software
    /// resets; `HW_S31_RADIO_POWER_AT_REST_20261224`, the three at rest after this
    /// step, whatever reset came before; ESP-IDF 0c0ba6b1 for the later loader.
    pub fn rest(&mut self, active: &mut ActivePower<Plls, P>) {
        crate::radio::modem::ops::power_off_rf_circuits(&mut self.pmu);
        active.rest_baseband_i2c();
        crate::radio::modem::ops::rest_modem_icg(&mut self.pmu);
    }
}
