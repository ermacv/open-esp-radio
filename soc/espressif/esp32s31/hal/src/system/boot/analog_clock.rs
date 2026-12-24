//! The analog bus in the bootstrap, with its master's clock: the gate
//! (`MODEM_LPCON.CLK_CONF.CLK_I2C_MST_EN`) and the 160 MHz source select
//! (`MODEM_SYSCON.CLK_CONF.CLK_I2C_MST_SEL_160M`).
//!
//! The clock is a device with two types: [`AnalogMasterClock`], off as the
//! reset leaves it (the gate closed, the select at its reset value), and
//! [`AnalogMasterClockOn`], made from it by [`AnalogMasterClock::on`], whose
//! destructor writes those two known values again.
//!
//! The bus is a device of the bootstrap with two types too: [`AnalogBus`],
//! the master and its clock off, and [`AnalogBusOn`], made by
//! [`AnalogBus::on`], the master lent with its clock on. The bootstrap's
//! composition owns the first and lends the second to each of its users,
//! so the bus's clock runs no longer than each lend: the brownout's driver
//! takes the master from it ([`AnalogBusOn::master`]) for its threshold,
//! and the PSRAM's for the memory PLL's setting, the bus on for its whole
//! bring-up.
//!
//! The force (`MODEM_LPCON.CLK_CONF_FORCE_ON.CLK_I2C_MST_FO`) is not
//! written, and today's loader leaves it set. It opens the clock whatever the
//! modem's gating says; the vendor's later loader drops it (ESP-IDF 0c0ba6b1) and
//! opens the master's map and the active code instead. Whether the bus answers
//! under a loader that does neither has not been seen.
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

use oer_portable_machine_mmio::{At, Placement};
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::{self as analog_bus, Master};
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::ClockGate, instances, modem_lpcon::ModemLpconChipClocks,
    modem_syscon::ModemSysconClockReset, modem_syscon::clk_conf::ClkI2cMstSel160m,
};

#[cfg(test)]
mod tests;

/// The analog bus master's clock, off: its gate's and its select's words.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct AnalogMasterClock<
    P: Placement = At<instances::ModemLpcon>,
    Q: Placement = At<instances::ModemSyscon>,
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

/// The analog bus of the bootstrap, off: the bus's IP device (its master
/// and its command memory, which no user in the bootstrap writes) and its
/// master's clock.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct AnalogBus<
    P: Placement = At<instances::I2cAnaMst>,
    R: Placement = At<instances::I2cAnaMstMem>,
    L: Placement = At<instances::ModemLpcon>,
    S: Placement = At<instances::ModemSyscon>,
> {
    bus: analog_bus::AnalogBus<P, R>,
    clock: AnalogMasterClock<L, S>,
}

impl<P: Placement, R: Placement, L: Placement, S: Placement> AnalogBus<P, R, L, S> {
    /// Own the bus's device and the master's clock for the bootstrap.
    pub(crate) const fn new(
        bus: analog_bus::AnalogBus<P, R>,
        clock: AnalogMasterClock<L, S>,
    ) -> Self {
        Self { bus, clock }
    }
}

/// The analog bus, on: the master lent while its clock runs; its end
/// switches the clock off, after the bus's last transaction.
pub struct AnalogBusOn<
    'a,
    P: Placement = At<instances::I2cAnaMst>,
    L: Placement = At<instances::ModemLpcon>,
    S: Placement = At<instances::ModemSyscon>,
> {
    master: Master<'a, P>,
    _clock: AnalogMasterClockOn<'a, L, S>,
}

impl<P: Placement, R: Placement, L: Placement, S: Placement> AnalogBus<P, R, L, S> {
    /// Switch the bus on: its clock, then the master lent. It switches off
    /// when the result ends.
    pub fn on(&mut self) -> AnalogBusOn<'_, P, L, S> {
        let clock = self.clock.on();
        AnalogBusOn {
            master: self.bus.master(),
            _clock: clock,
        }
    }
}

impl<P: Placement, L: Placement, S: Placement> AnalogBusOn<'_, P, L, S> {
    /// Lend the master, its clock on, to one transaction of a driver's.
    pub const fn master(&mut self) -> Master<'_, P> {
        self.master.renew()
    }
}
