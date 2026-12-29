//! What the PMU gives the radio: the RF circuits' power and the tie of the baseband's analog bus.

use oer_portable_machine_mmio::Placement;
use oer_soc_espressif_esp32s31_pac::pmu::{PmuRadio, rf_pwc, rf_pwc::XpdRfCircuit};

use crate::{ActivePower, ModemGating, Placed, Plls};

#[cfg(test)]
mod tests;

/// The PMU's radio words.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct RadioSupply<P: Placement = Placed> {
    part: PmuRadio<P>,
}

impl<P: Placement> RadioSupply<P> {
    /// The device over its partition.
    pub const fn new(part: PmuRadio<P>) -> Self {
        Self { part }
    }

    /// Power the sixteen RF circuits.
    ///
    /// SOURCE: S31_PMU_HEADERS.
    pub fn power_rf_circuits(&mut self) {
        self.part.modify_rf_pwc(|w| {
            w.set_xpd_rf_circuit(XpdRfCircuit::PoweredOn);
        });
    }

    /// Power them off.
    ///
    /// SOURCE: S31_PMU_HEADERS.
    pub fn cut_rf_circuits(&mut self) {
        self.part.modify_rf_pwc(|w| {
            w.set_xpd_rf_circuit(XpdRfCircuit::PoweredOff);
        });
    }

    /// Tie the power of the baseband's analog bus high.
    ///
    /// The tie has no release: `TIE_HIGH_XPD_BB_I2C` (bit 28 of
    /// `IMM_HP_CK_POWER_0`) is a write trigger. The header classes it so, and a
    /// stand run read the word as zero after a write of the bit and after the
    /// vendor's clearing write, so the word holds nothing written.
    ///
    /// SOURCE: BLOB_LIBPHY_PHY_OPEN_I2C_XPD_NEW, S31_PMU_HEADERS,
    /// HW_S31_PMU_TIE_BB_I2C_READS_ZERO_20261212.
    pub fn tie_baseband_i2c(&mut self) {
        self.part.trigger_imm_hp_ck_power_0_tie_high_xpd_bb_i2c();
    }

    /// Write `IMM_HP_CK_POWER_0` whole as zero, as `phy_xpd_rf_new` does at
    /// the close: every field is a write trigger, so a zero starts nothing.
    ///
    /// SOURCE: BLOB_LIBPHY_PHY_XPD_RF_NEW_20260907, S31_PMU_HEADERS.
    // REDUNDANT: the vendor's write of `IMM_HP_CK_POWER_0` as zero after the RF
    // circuits' power, at the close (`phy_xpd_rf_new`). Every field of the word
    // is a write trigger (S31_PMU_HEADERS) and the word read zero after the
    // vendor's clearing write (HW_S31_PMU_TIE_BB_I2C_READS_ZERO_20261212), so a
    // zero looks to start nothing. Not known: whether a write of zero has an
    // effect the header does not name; it stays until a stand run shows the
    // close without it. The vendor's read of the word before it, whose value
    // nothing uses, is not repeated: the model has no read of a word of write
    // triggers.
    pub fn clear_immediate_ties(&mut self) {
        self.part.trigger_imm_hp_ck_power_0(|_| {});
    }

    /// Put the radio's power at its power-on value, whatever it held: the RF
    /// circuits off (`RF_PWC`), the baseband's analog bus off (a bit of `active`'s
    /// word), the modem's gates by the code of a modem that sleeps (`gating`'s). No wait. A program that leaves
    /// the radio off runs without it then.
    ///
    /// The software reset keeps the PMU's words, the watchdog's does not
    /// (`HW_S31_WARM_RESETS_PMU_20261128`): after a reset with RF open the sixteen
    /// RF circuits stay powered, the baseband's analog bus with them, and the modem's
    /// gates stand by the code of an active modem.
    ///
    /// It comes after the bootstrap's last use of the analog bus. Under this code
    /// the clock maps of a sleeping modem count, and they are empty, the bus
    /// master's among them. Today the loader's force bit
    /// (`MODEM_LPCON.CLK_CONF_FORCE_ON.CLK_I2C_MST_FO`) keeps that clock open all the
    /// same; the vendor's later loader sets no such bit and opens three maps and
    /// the active code in its place.
    ///
    /// A departure from the vendor: its start never writes the RF circuits' word, and
    /// its `pmu_init` switches the other two on at every start, radio or not. Ours
    /// leaves both to the radio, which takes them when it starts: the code with the
    /// first hold of a modem clock, the analog bus with the PHY's registration.
    ///
    /// SOURCE: the register model (`pmu.toml`, each reset 0);
    /// `HW_S31_RADIO_POWER_ON_WORDS_20261128`, the three after a power cycle;
    /// `HW_S31_WARM_RESETS_PMU_20261128`, the three kept by three of three software
    /// resets; `HW_S31_RADIO_POWER_AT_REST_20261224`, the three at rest after this
    /// step, whatever reset came before; ESP-IDF 0c0ba6b1 for the later loader; ESP-IDF 4d80c1b2
    /// `components/esp_hw_support/port/esp32s31/pmu_param.c:42,133` (`xpd_bb_i2c = 1`,
    /// `icg_modem.code = PMU_HP_ICG_MODEM_CODE_ACTIVE`).
    pub fn rest(&mut self, active: &mut ActivePower<Plls, P>, gating: &mut ModemGating<P>) {
        self.cut_rf_circuits();
        active.rest_baseband_i2c();
        gating.gate_as_asleep();
    }

    /// The RF circuits' word as it stands: an observation. No operation here reads it to decide.
    pub fn rf_circuits(&self) -> rf_pwc::R {
        self.part.read_rf_pwc()
    }
}
