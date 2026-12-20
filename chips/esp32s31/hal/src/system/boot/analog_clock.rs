//! The analog bus master's clock in the bootstrap: its gate
//! (`MODEM_LPCON.CLK_CONF.CLK_I2C_MST_EN`) and its 160 MHz source select
//! (`MODEM_SYSCON.CLK_CONF.CLK_I2C_MST_SEL_160M`).
//!
//! The clock is a device with two types: [`AnalogMasterClock`], off as the
//! reset leaves it (the gate closed, the select at its reset value), and
//! [`AnalogMasterClockOn`], made from it by [`AnalogMasterClock::on`], whose
//! destructor writes those two known values again. The bootstrap's users of
//! the analog bus (the brownout's threshold) borrow the bus through the
//! second, so the bus's clock runs no longer than they do.
//!
//! The force (`MODEM_LPCON.CLK_CONF_FORCE_ON.CLK_I2C_MST_FO`) is not
//! written: the vendor marks it for removal ("TODO: IDF-14678 Remove
//! this?") and gives no reason.
//!
//! In stage two the radio's platform clocks are these fields' one writer
//! (`power/platform.rs`); the bootstrap's image holds them alone.
//!
//! SOURCE: ESP-IDF 9a97f6c5
//! `components/bootloader_support/src/esp32s31/bootloader_esp32s31.c:54-58`
//! (`bootloader_hardware_init`: the gate opened, then the source
//! configured), with ESP-IDF 4d80c1b2
//! `components/esp_hal_regi2c/esp32s31/include/hal/regi2c_ctrl_ll.h:26-69`
//! (`_regi2c_ctrl_ll_master_enable_clock`,
//! `regi2c_ctrl_ll_master_configure_clock`).

use oer_chips_esp32s31_pac::{
    dictionaries::ClockGate, instances, modem_lpcon::ModemLpconChipClocks,
    modem_syscon::ModemSysconClockReset, modem_syscon::clk_conf::ClkI2cMstSel160m,
};
use oer_portable_mmio::{Fixed, Placement};

#[cfg(test)]
mod tests;

/// The analog bus master's clock, off: its gate's and its select's words.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct AnalogMasterClock<
    P: Placement = Fixed<{ instances::modem_lpcon::BASE }>,
    Q: Placement = Fixed<{ instances::modem_syscon::BASE }>,
> {
    gate: ModemLpconChipClocks<P>,
    select: ModemSysconClockReset<Q>,
}

impl<P: Placement, Q: Placement> AnalogMasterClock<P, Q> {
    /// Own the gate's and the select's words.
    pub(crate) const fn new(
        gate: ModemLpconChipClocks<P>,
        select: ModemSysconClockReset<Q>,
    ) -> Self {
        Self { gate, select }
    }

    /// Switch the clock on: the gate opened, then the 160 MHz source
    /// selected, as the vendor's loader does. Each write takes effect with
    /// it; no wait.
    pub fn on(&mut self) -> AnalogMasterClockOn<'_, P, Q> {
        self.gate.set_i2c_ana_mst_master_clock(ClockGate::Enabled);
        self.select.modify_clk_conf(|w| {
            w.set_clk_i2c_mst_sel_160m(ClkI2cMstSel160m::I2cMst160m);
        });
        AnalogMasterClockOn(self)
    }
}

/// The analog bus master's clock, on; its end switches it off.
#[must_use = "the clock switches off when this is dropped"]
pub struct AnalogMasterClockOn<'a, P: Placement, Q: Placement>(&'a mut AnalogMasterClock<P, Q>);

impl<P: Placement, Q: Placement> AnalogMasterClockOn<'_, P, Q> {
    /// The gate and the select as the hardware has them: a test's reading;
    /// nothing decides by it.
    #[cfg(test)]
    fn fields(&self) -> (ClockGate, ClkI2cMstSel160m) {
        (
            self.0.gate.read_clk_conf().clk_i2c_mst_en(),
            self.0.select.read_clk_conf().clk_i2c_mst_sel_160m(),
        )
    }
}

impl<P: Placement, Q: Placement> Drop for AnalogMasterClockOn<'_, P, Q> {
    /// The clock's stop: the select's reset value, then the gate closed, in
    /// the reverse of [`AnalogMasterClock::on`]. Two writes, no wait.
    fn drop(&mut self) {
        // SOURCE: the register model (`modem-syscon.toml`, `CLK_CONF` reset
        // 0x200002: the select's bit 12 is 0, `ClkI2cMstSel160m::Default`).
        self.0.select.modify_clk_conf(|w| {
            w.set_clk_i2c_mst_sel_160m(ClkI2cMstSel160m::Default);
        });
        self.0
            .gate
            .set_i2c_ana_mst_master_clock(ClockGate::Disabled);
    }
}
