#![no_std]
#![forbid(unsafe_code)]

//! The PLL clock gates of `HP_ALIVE_SYS`: one device, [`PllGates`], over
//! the PAC's `HpAliveSysPllClock` partition. Each atom opens one PLL's
//! clock; no boot user closes one.

#[cfg(test)]
extern crate std;

use oer_portable_machine_mmio::{At, Placement};
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::ClockGate, hp_alive_sys::HpAliveSysPllClock, instances,
};

/// The block's place in the chip: its instance's base.
pub type Placed = At<instances::HpAliveSys>;

/// The PLLs' clock gates (`HP_CLK_CTRL`).
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct PllGates<P: Placement = Placed> {
    part: HpAliveSysPllClock<P>,
}

impl<P: Placement> PllGates<P> {
    /// The device over its partition.
    pub const fn new(part: HpAliveSysPllClock<P>) -> Self {
        Self { part }
    }

    /// Open the CPU PLL's 300-MHz clock (`HP_CPLL_300M_CLK_EN`).
    ///
    /// SOURCE: ESP-IDF 4d80c1b2
    /// `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:93-99`
    /// (`clk_ll_cpll_enable`).
    pub fn open_cpll_300m(&mut self) {
        self.part.modify_hp_clk_ctrl(|w| {
            w.set_hp_cpll_300m_clk_en(ClockGate::Enabled);
        });
    }

    /// Close it.
    ///
    /// SOURCE: ESP-IDF 4d59230d
    /// `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:104-110`
    /// (`clk_ll_cpll_disable`).
    pub fn close_cpll_300m(&mut self) {
        self.part.modify_hp_clk_ctrl(|w| {
            w.set_hp_cpll_300m_clk_en(ClockGate::Disabled);
        });
    }

    /// Whether it is open, for a diagnostic record.
    pub fn cpll_300m_is_open(&self) -> bool {
        self.part.read_hp_clk_ctrl().hp_cpll_300m_clk_en() == ClockGate::Enabled
    }

    /// Open the BBPLL's 480-MHz clock (`HP_SPLL_480M_CLK_EN`).
    ///
    /// SOURCE: ESP_IDF_B30AD8BA_S31_BBPLL_ENABLE.
    pub fn open_bbpll_480m(&mut self) {
        self.part.modify_hp_clk_ctrl(|w| {
            w.set_hp_spll_480m_clk_en(ClockGate::Enabled);
        });
    }

    /// Close it.
    ///
    /// SOURCE: ESP-IDF 4d59230d
    /// `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:169-175`
    /// (`clk_ll_bbpll_disable`).
    pub fn close_bbpll_480m(&mut self) {
        self.part.modify_hp_clk_ctrl(|w| {
            w.set_hp_spll_480m_clk_en(ClockGate::Disabled);
        });
    }

    /// Whether it is open, for a diagnostic record.
    pub fn bbpll_480m_is_open(&self) -> bool {
        self.part.read_hp_clk_ctrl().hp_spll_480m_clk_en() == ClockGate::Enabled
    }

    /// Open the memory PLL's 500-MHz clock (`HP_MPLL_500M_CLK_EN`).
    ///
    /// SOURCE: ESP-IDF 4d80c1b2
    /// `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:200-208`
    /// (`clk_ll_mpll_enable`).
    pub fn open_mpll_500m(&mut self) {
        self.part.modify_hp_clk_ctrl(|w| {
            w.set_hp_mpll_500m_clk_en(ClockGate::Enabled);
        });
    }

    /// Close it.
    ///
    /// SOURCE: ESP-IDF 4d59230d
    /// `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:213-219`
    /// (`clk_ll_mpll_disable`).
    pub fn close_mpll_500m(&mut self) {
        self.part.modify_hp_clk_ctrl(|w| {
            w.set_hp_mpll_500m_clk_en(ClockGate::Disabled);
        });
    }
}

#[cfg(test)]
mod tests {
    use std::vec;

    use super::*;

    #[test]
    fn each_gate_opens_its_own_pll_s_clock_alone() {
        let mut words = vec![0; instances::hp_alive_sys::SIZE / 4];
        let mut gates =
            PllGates::new(HpAliveSysPllClock::host(&mut words).expect("host memory holds it"));
        gates.open_cpll_300m();
        assert!(gates.cpll_300m_is_open());
        gates.close_cpll_300m();
        assert!(!gates.cpll_300m_is_open());
        gates.open_cpll_300m();
        drop(gates);
        let view = HpAliveSysPllClock::host(&mut words).expect("host memory holds it");
        assert_eq!(
            view.read_hp_clk_ctrl().hp_cpll_300m_clk_en(),
            ClockGate::Enabled
        );
        assert_eq!(
            view.read_hp_clk_ctrl().hp_mpll_500m_clk_en(),
            ClockGate::Disabled
        );
        let mut words = vec![0; instances::hp_alive_sys::SIZE / 4];
        let mut gates =
            PllGates::new(HpAliveSysPllClock::host(&mut words).expect("host memory holds it"));
        gates.open_mpll_500m();
        drop(gates);
        let view = HpAliveSysPllClock::host(&mut words).expect("host memory holds it");
        assert_eq!(
            view.read_hp_clk_ctrl().hp_cpll_300m_clk_en(),
            ClockGate::Disabled
        );
        assert_eq!(
            view.read_hp_clk_ctrl().hp_mpll_500m_clk_en(),
            ClockGate::Enabled
        );
    }
}
