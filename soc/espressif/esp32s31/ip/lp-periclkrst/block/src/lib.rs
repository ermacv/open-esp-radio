#![no_std]
#![forbid(unsafe_code)]

//! `LP_PERICLKRST`, the clocks and the resets of the LP system's peripherals: one device of them,
//! the temperature sensor's ([`SensorClock`]).

use oer_portable_machine_mmio::{At, Placement};
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::Reset,
    instances,
    lp_peri_clkrst::{LpPericlkrst, tsens_ctrl::LpTsensClkEn},
};

/// The temperature sensor's clock and reset.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct SensorClock<P: Placement = At<instances::LpPericlkrst>>(LpPericlkrst<P>);

impl<P: Placement> SensorClock<P> {
    /// The device over its part.
    pub const fn new(part: LpPericlkrst<P>) -> Self {
        Self(part)
    }

    /// The measurement's: the clock's gate, and the reset above it.
    pub fn measured(&self) -> u32 {
        let word = self.0.read_tsens_ctrl();
        u32::from(word.lp_tsens_clk_en() == LpTsensClkEn::Enabled)
            | u32::from(word.lp_tsens_rst_en() == Reset::Asserted) << 1
    }

    /// Open the sensor's clock.
    ///
    /// SOURCE: BLOB_LIBPHY_PHY_TSENS_READ_INIT.
    pub fn open(&mut self) {
        self.set(LpTsensClkEn::Enabled);
    }

    /// Close it.
    pub fn close(&mut self) {
        self.set(LpTsensClkEn::Disabled);
    }

    fn set(&mut self, clock: LpTsensClkEn) {
        self.0.modify_tsens_ctrl(|w| {
            w.set_lp_tsens_clk_en(clock);
        });
    }

    /// The sensor's reset set, then released.
    ///
    /// SOURCE: IDF_S31_TSENS_POWER_LIFECYCLE.
    pub fn pulse_reset(&mut self) {
        for reset in [Reset::Asserted, Reset::Released] {
            self.0.modify_tsens_ctrl(|w| {
                w.set_lp_tsens_rst_en(reset);
            });
        }
    }
}
