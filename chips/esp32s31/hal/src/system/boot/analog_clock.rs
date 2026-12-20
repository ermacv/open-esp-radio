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
//! composition owns the first and lends the second to each of its users
//! (the brownout's threshold, the memory PLL's owner), so the bus's clock
//! runs no longer than each lend.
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

use crate::peripherals::analog_bus::{self, Fault, Master, Request};
use oer_chips_esp32s31_pac::{
    dictionaries::ClockGate, i2c_ana_mst::I2cAnaMst, i2c_ana_mst_mem::PhyI2cCommandRam, instances,
    modem_lpcon::ModemLpconChipClocks, modem_syscon::ModemSysconClockReset,
    modem_syscon::clk_conf::ClkI2cMstSel160m,
};
use oer_chips_family_boot::{
    BootFailure,
    analog::{self, FieldBus},
    wait::{BoundedWait, WaitFailure},
};
use oer_chips_family_registers_analog_i2c::FieldValue;
use oer_portable_clock::Clock;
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

/// The analog bus of the bootstrap, off: its master, its command memory and
/// its master's clock.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct AnalogBus<
    P: Placement = Fixed<{ instances::i2c_ana_mst::BASE }>,
    R: Placement = Fixed<{ instances::i2c_ana_mst_mem::BASE }>,
    L: Placement = Fixed<{ instances::modem_lpcon::BASE }>,
    S: Placement = Fixed<{ instances::modem_syscon::BASE }>,
> {
    master: I2cAnaMst<P>,
    /// The bus's command memory: no user in the bootstrap writes it; the
    /// bus holds it so that its partition stays whole.
    _command_memory: PhyI2cCommandRam<R>,
    clock: AnalogMasterClock<L, S>,
}

impl<P: Placement, R: Placement, L: Placement, S: Placement> AnalogBus<P, R, L, S> {
    /// Own the bus's master and command memory and the master's clock for
    /// the bootstrap.
    pub(crate) const fn new(
        master: I2cAnaMst<P>,
        command_memory: PhyI2cCommandRam<R>,
        clock: AnalogMasterClock<L, S>,
    ) -> Self {
        Self {
            master,
            _command_memory: command_memory,
            clock,
        }
    }
}

/// The analog bus, on: the master lent while its clock runs; its end
/// switches the clock off, after the bus's last transaction.
pub struct AnalogBusOn<
    'a,
    P: Placement = Fixed<{ instances::i2c_ana_mst::BASE }>,
    L: Placement = Fixed<{ instances::modem_lpcon::BASE }>,
    S: Placement = Fixed<{ instances::modem_syscon::BASE }>,
> {
    master: Master<'a, P>,
    _clock: AnalogMasterClockOn<'a, L, S>,
}

impl<P: Placement, R: Placement, L: Placement, S: Placement> analog::AnalogBus
    for AnalogBus<P, R, L, S>
{
    type Value = FieldValue<Request>;
    type Fault = Fault<WaitFailure>;
    type On<'a>
        = AnalogBusOn<'a, P, L, S>
    where
        Self: 'a;
    /// The clock switched on, then the master lent.
    fn on(&mut self) -> AnalogBusOn<'_, P, L, S> {
        let clock = self.clock.on();
        AnalogBusOn {
            master: Master::new(&mut self.master),
            _clock: clock,
        }
    }
}

/// The boot's field port of a bus whose clock is on.
impl<P: Placement, L: Placement, S: Placement> FieldBus for AnalogBusOn<'_, P, L, S> {
    type Value = FieldValue<Request>;
    type Fault = Fault<WaitFailure>;
    fn write_field<C: Clock + ?Sized>(
        &mut self,
        value: FieldValue<Request>,
        wait: BoundedWait<'_, '_, C>,
    ) -> Result<(), Fault<WaitFailure>> {
        analog_bus::write_field(self.master.renew(), value, wait)
    }
}

/// A bus write that did not end fails the boot by its named wait; the byte
/// it stopped at is the wait's: each wait names the one field it serves.
impl From<Fault<WaitFailure>> for BootFailure {
    fn from(fault: Fault<WaitFailure>) -> Self {
        Self::Wait(fault.exhausted)
    }
}
