//! The low-power side's clock gates.

use oer_portable_machine_mmio::{Placement, Shut};
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::ClockGate,
    modem_lpcon::{ModemLpconChipClocks, clk_conf},
};

use crate::Placed;

/// The gates' word as a program has it, behind the modem's register bus.
pub type ShutLowPowerGates<P = Placed> = Shut<ModemLpconChipClocks<P>, crate::clocks::Bus>;

/// The gates of the low-power side.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct LowPowerGates<P: Placement = Placed>(ModemLpconChipClocks<P>);

impl<P: Placement> LowPowerGates<P> {
    /// Own the gates' word. No MMIO.
    pub const fn new(part: ModemLpconChipClocks<P>) -> Self {
        Self(part)
    }

    /// Write the analog-I2C master's gate.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2 `esp_hal_regi2c/esp32s31/include/hal/regi2c_ctrl_ll.h:26-69`
    /// (`_regi2c_ctrl_ll_master_enable_clock`).
    pub fn set_analog_master(&mut self, state: ClockGate) {
        self.0.set_i2c_ana_mst_master_clock(state);
    }

    /// Write the coexistence's gate.
    ///
    /// SOURCE: ESP_IDF_4D59230D_S31_MODEM_LPCON_LL_H_L176.
    pub fn set_coexistence(&mut self, state: ClockGate) {
        self.0.set_coex_function_clock(state);
    }

    /// Write the gate of Wi-Fi's power domain.
    ///
    /// SOURCE: esp-hal 1f646c5 `esp-hal/src/rtc_cntl/rtc/esp32s31.rs:670` and
    /// `esp-hal/src/soc/esp32s31/regi2c.rs` (`enable_wifi_power_clock`).
    pub fn set_wifi_power(&mut self, state: ClockGate) {
        self.0.set_modem_pwr_wifi_clock(state);
    }

    /// The gates as they stand: an observation. No operation here reads them to decide.
    pub fn read(&self) -> clk_conf::R {
        self.0.read_clk_conf()
    }
}
