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
//! composition owns the first and lends the second to its user,
//! so the bus's clock runs no longer than each lend: the brownout's driver
//! takes the master from it ([`AnalogBusOn::master`]) for its threshold.
//!
//! The force (`MODEM_LPCON.CLK_CONF_FORCE_ON.CLK_I2C_MST_FO`) is not
//! written, and today's loader leaves it set. It opens the clock whatever the
//! modem's gating says; the vendor's later loader drops it (ESP-IDF 0c0ba6b1) and
//! opens the master's map and the active code instead. It is the loader's:
//! behind the ROM it reads 0 (HW_S31_WORDS_BEHIND_THE_ROM_20261230). Without
//! the force, the map and the code the bus takes no command, its gate open too,
//! and each poll ends at once, for the words read zero
//! (HW_S31_ANALOG_MASTER_WITHOUT_ITS_FORCE_20261230). So this device rests on
//! the loader's force or its maps.
//!
//! In stage two the radio's clocks are these fields' one writer
//! (`radio/clocks/device.rs`); the bootstrap's image holds them alone.
//!
//! SOURCE: ESP-IDF 9a97f6c5
//! `components/bootloader_support/src/esp32s31/bootloader_esp32s31.c:54-58`
//! (`bootloader_hardware_init`: the gate opened, then the source
//! configured), with ESP-IDF 4d80c1b2
//! `components/esp_hal_regi2c/esp32s31/include/hal/regi2c_ctrl_ll.h:26-69`
//! (`_regi2c_ctrl_ll_master_enable_clock`,
//! `regi2c_ctrl_ll_master_configure_clock`).

use oer_ip_espressif_i2c_ana_mst_block::Master;
use oer_ip_espressif_i2c_ana_mst_block::registers::clocks as master;
use oer_portable_machine_mmio::{At, Placement, Shut, StandsOn};
use oer_soc_espressif_esp32s31_ip_modem_lpcon_block::LowPowerGates;
use oer_soc_espressif_esp32s31_ip_modem_syscon_block::ModemGates;
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::ClockGate,
    instances,
    modem_lpcon::{ModemLpconChipClocks, clocks as low_power},
    modem_syscon::{ModemSysconClocks, clk_conf::ClkI2cMstSel160m, clocks as modem_system},
};

#[cfg(test)]
mod tests;

/// The modem's register bus as the vendor's loader leaves it, open: it runs before the bootstrap in every boot, and the
/// first to close the bus is the radio's last release, in stage two. No code of the bootstrap reads or writes its gate.
///
/// SOURCE: ESP-IDF 4d80c1b2 `components/bootloader_support/src/esp32s31/bootloader_esp32s31.c:53`;
/// HW_S31_RADIO_POWER_ON_WORDS_20261128 (the gate read open at stage two's start).
pub struct LoadersBus(());

/// The one of a boot.
const LOADERS_BUS: LoadersBus = LoadersBus(());

/// The analog master's clock is on: the guard that switched it on shows it.
pub struct MasterClocked(());

/// The one of a boot.
const MASTER_CLOCKED: MasterClocked = MasterClocked(());

impl StandsOn<master::Master, MasterClocked> for At<instances::I2cAnaMst> {}

impl StandsOn<low_power::Bus, LoadersBus> for At<instances::ModemLpcon> {}
impl StandsOn<modem_system::Bus, LoadersBus> for At<instances::ModemSyscon> {}

/// The analog bus master's clock, off: its gate's and its select's words.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct AnalogMasterClock<
    P: StandsOn<low_power::Bus, LoadersBus> = At<instances::ModemLpcon>,
    Q: StandsOn<modem_system::Bus, LoadersBus> = At<instances::ModemSyscon>,
> {
    gate: Shut<ModemLpconChipClocks<P>, low_power::Bus>,
    select: Shut<ModemSysconClocks<Q>, modem_system::Bus>,
}

impl<P: StandsOn<low_power::Bus, LoadersBus>, Q: StandsOn<modem_system::Bus, LoadersBus>>
    AnalogMasterClock<P, Q>
{
    /// Own the gate's and the select's words.
    pub(crate) const fn new(
        gate: Shut<ModemLpconChipClocks<P>, low_power::Bus>,
        select: Shut<ModemSysconClocks<Q>, modem_system::Bus>,
    ) -> Self {
        Self { gate, select }
    }

    /// Switch the clock on: the gate opened, then the 160 MHz source
    /// selected, as the vendor's loader does. Each write takes effect with
    /// it; no wait.
    pub fn on(&mut self) -> AnalogMasterClockOn<'_, P, Q> {
        LowPowerGates::new(self.gate.opened(&LOADERS_BUS)).set_analog_master(ClockGate::Enabled);
        ModemGates::new(self.select.opened(&LOADERS_BUS))
            .select_analog_master_source(ClkI2cMstSel160m::I2cMst160m);
        AnalogMasterClockOn(self)
    }
}

/// The analog bus master's clock, on; its end switches it off.
#[must_use = "the clock switches off when this is dropped"]
pub struct AnalogMasterClockOn<
    'a,
    P: StandsOn<low_power::Bus, LoadersBus>,
    Q: StandsOn<modem_system::Bus, LoadersBus>,
>(&'a mut AnalogMasterClock<P, Q>);

impl<P: StandsOn<low_power::Bus, LoadersBus>, Q: StandsOn<modem_system::Bus, LoadersBus>>
    AnalogMasterClockOn<'_, P, Q>
{
    /// What opens the bus, for as long as this is borrowed.
    const fn shown(&self) -> &MasterClocked {
        &MASTER_CLOCKED
    }

    /// The gate and the select as the hardware has them: a test's reading;
    /// nothing decides by it.
    #[cfg(test)]
    fn fields(&self) -> (ClockGate, ClkI2cMstSel160m) {
        (
            self.0
                .gate
                .read(&LOADERS_BUS)
                .read_clk_conf()
                .clk_i2c_mst_en(),
            self.0
                .select
                .read(&LOADERS_BUS)
                .read_clk_conf()
                .clk_i2c_mst_sel_160m(),
        )
    }
}

impl<P: StandsOn<low_power::Bus, LoadersBus>, Q: StandsOn<modem_system::Bus, LoadersBus>> Drop
    for AnalogMasterClockOn<'_, P, Q>
{
    /// The clock's stop: the select's reset value, then the gate closed, in
    /// the reverse of [`AnalogMasterClock::on`]. Two writes, no wait.
    fn drop(&mut self) {
        // SOURCE: the register model (`modem-syscon.toml`, `CLK_CONF` reset
        // 0x200002: the select's bit 12 is 0, `ClkI2cMstSel160m::Default`).
        ModemGates::new(self.0.select.opened(&LOADERS_BUS))
            .select_analog_master_source(ClkI2cMstSel160m::Default);
        LowPowerGates::new(self.0.gate.opened(&LOADERS_BUS)).set_analog_master(ClockGate::Disabled);
    }
}

/// The analog bus of the bootstrap, off: the bus's IP device (its master
/// and its command memory, which no user in the bootstrap writes) and its
/// master's clock.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct AnalogBus<
    P: Placement = At<instances::I2cAnaMst>,
    R: Placement = At<instances::I2cAnaMstMem>,
    L: StandsOn<low_power::Bus, LoadersBus> = At<instances::ModemLpcon>,
    S: StandsOn<modem_system::Bus, LoadersBus> = At<instances::ModemSyscon>,
> {
    bus: crate::peripherals::analog_bus::AnalogBus<P, R>,
    clock: AnalogMasterClock<L, S>,
}

impl<
    P: Placement,
    R: Placement,
    L: StandsOn<low_power::Bus, LoadersBus>,
    S: StandsOn<modem_system::Bus, LoadersBus>,
> AnalogBus<P, R, L, S>
{
    /// Own the bus's device and the master's clock for the bootstrap.
    pub(crate) const fn new(
        bus: crate::peripherals::analog_bus::AnalogBus<P, R>,
        clock: AnalogMasterClock<L, S>,
    ) -> Self {
        Self { bus, clock }
    }
}

/// The analog bus, on: the master lent while its clock runs; its end
/// switches the clock off, after the bus's last transaction.
pub struct AnalogBusOn<
    'a,
    P: StandsOn<master::Master, MasterClocked> = At<instances::I2cAnaMst>,
    R: Placement = At<instances::I2cAnaMstMem>,
    L: StandsOn<low_power::Bus, LoadersBus> = At<instances::ModemLpcon>,
    S: StandsOn<modem_system::Bus, LoadersBus> = At<instances::ModemSyscon>,
> {
    bus: &'a mut crate::peripherals::analog_bus::AnalogBus<P, R>,
    clock: AnalogMasterClockOn<'a, L, S>,
}

impl<
    P: StandsOn<master::Master, MasterClocked>,
    R: Placement,
    L: StandsOn<low_power::Bus, LoadersBus>,
    S: StandsOn<modem_system::Bus, LoadersBus>,
> AnalogBus<P, R, L, S>
{
    /// Switch the bus on: its clock, then the bus beside it. It switches off
    /// when the result ends.
    pub fn on(&mut self) -> AnalogBusOn<'_, P, R, L, S> {
        AnalogBusOn {
            clock: self.clock.on(),
            bus: &mut self.bus,
        }
    }
}

impl<
    P: StandsOn<master::Master, MasterClocked>,
    R: Placement,
    L: StandsOn<low_power::Bus, LoadersBus>,
    S: StandsOn<modem_system::Bus, LoadersBus>,
> AnalogBusOn<'_, P, R, L, S>
{
    /// Lend the master, its clock on, to one transaction of a driver's.
    pub const fn master(&mut self) -> Master<'_, P> {
        self.bus.opened(self.clock.shown()).into_master()
    }
}
