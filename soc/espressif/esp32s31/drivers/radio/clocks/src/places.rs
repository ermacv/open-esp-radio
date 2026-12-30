//! Where the clocks' words lie, and which of the chip's blocks each proof opens.
//!
//! A block's driver says in its own places which of its blocks stand on a proof. That a value is the proof is said here
//! once, of the chip's place alone, by who makes it. Over a journal any value opens a block, and the journal's own model
//! judges its gate.

use oer_ip_espressif_coex_block::registers::clocks as coex;
use oer_ip_espressif_fe_block::registers::clocks as front_end;
use oer_ip_espressif_wifi_bb_block::registers::{clocks as baseband, conditions::Published};
use oer_ip_espressif_wifi_mac_block::registers::clocks;
use oer_portable_machine_mmio::{At, Placement, Places, StandsByStates, StandsOn};
use oer_soc_espressif_esp32s31_hal::instances;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::clocks as analog_master;
use oer_soc_espressif_esp32s31_ip_modem_lpcon_block::clocks as low_power;
use oer_soc_espressif_esp32s31_ip_modem_syscon_block::clocks as modem_system;

use crate::{
    ModemBusHeld, ModemBusOpen, WifiBusHeld, WifiHeld, WithCalibration, WithCoexistence, WithPhy,
};

/// The places of the clocks' words: the chip's by default, or a journal's in a test, over which the same code runs.
pub trait ClockPlaces:
    Places<At<instances::HpSysClkrst> = Self::Tree>
    + Places<At<instances::Pmu> = Self::Pmu>
    + Places<At<instances::ModemLpcon> = Self::LowPower>
    + Places<At<instances::ModemSyscon> = Self::ModemSystem>
    + Places<At<instances::WifiBb> = Self::WifiBb>
    + Places<At<instances::WifiMac> = Self::WifiMac>
{
    /// The placement of the modem's clock in the chip's tree.
    type Tree: Placement;
    /// The placement of what the PMU gives the radio.
    type Pmu: Placement;
    /// The placement of the clocks' low-power side, which answers behind the modem's register bus.
    type LowPower: StandsOn<low_power::Bus, ModemBusHeld>
        + StandsOn<low_power::Bus, WithPhy>
        + for<'c> StandsOn<low_power::Bus, ModemBusOpen<'c>>;
    /// The placement of the modem's gates, resets and baseband settings, which answer behind the same bus: any module's
    /// hold opens it, the PHY's and Wi-Fi's among them.
    type ModemSystem: StandsOn<modem_system::Bus, ModemBusHeld>
        + StandsOn<modem_system::Bus, WithPhy>
        + StandsOn<modem_system::Bus, WifiBusHeld>
        + for<'c> StandsOn<modem_system::Bus, ModemBusOpen<'c>>;
    /// The placement of the baseband. The PHY and Wi-Fi both have words in it, so its name is here, below both, and each
    /// says of the name what its own words stand on.
    type WifiBb: Placement;
    /// The placement of the MAC's block, where the PHY has words too: the same.
    type WifiMac: Placement;
}

/// Every place whose blocks stand on these proofs is one.
impl<P> ClockPlaces for P
where
    P: Places,
    P::At<instances::ModemLpcon>: StandsOn<low_power::Bus, ModemBusHeld>
        + StandsOn<low_power::Bus, WithPhy>
        + for<'c> StandsOn<low_power::Bus, ModemBusOpen<'c>>,
    P::At<instances::ModemSyscon>: StandsOn<modem_system::Bus, ModemBusHeld>
        + StandsOn<modem_system::Bus, WithPhy>
        + StandsOn<modem_system::Bus, WifiBusHeld>
        + for<'c> StandsOn<modem_system::Bus, ModemBusOpen<'c>>,
{
    type Tree = P::At<instances::HpSysClkrst>;
    type Pmu = P::At<instances::Pmu>;
    type LowPower = P::At<instances::ModemLpcon>;
    type ModemSystem = P::At<instances::ModemSyscon>;
    type WifiBb = P::At<instances::WifiBb>;
    type WifiMac = P::At<instances::WifiMac>;
}

/// The calibration module of the PHY's clocks holds `CLK_WIFI_APB_EN`.
impl StandsOn<baseband::Bus, WithCalibration> for At<instances::WifiBb> {}
/// The first hold of any module publishes the modem's power state, and the last release withdraws it.
impl StandsOn<Published, WithPhy> for At<instances::WifiBb> {}
impl StandsOn<Published, WifiBusHeld> for At<instances::WifiBb> {}
/// The PHY's module holds `CLK_I2C_MST_EN`.
impl StandsOn<analog_master::Master, WithPhy> for At<instances::I2cAnaMst> {}
/// The coexistence module of the modem's clocks holds `CLK_COEX_EN`.
impl StandsOn<coex::Function, WithCoexistence> for At<instances::Coex> {}
/// Wi-Fi's modem clock module holds both of the MAC's clocks.
impl StandsOn<clocks::Mac, WifiHeld> for At<instances::WifiMac> {}
impl StandsOn<clocks::Bus, WifiHeld> for At<instances::WifiMac> {}
/// The MAC goes through its states by value, and Wi-Fi's level holds the module under them: its body
/// (the port's `WifiOff::on`) has to give the MAC back at rest before the module is
/// released, and a body that is let go drops the MAC before the level's guard ends.
impl StandsByStates<clocks::Bus, WifiHeld> for At<instances::WifiMac> {}
/// Whoever holds a module that lists `CLK_WIFI_APB_EN` says so by this value.
impl StandsOn<clocks::Bus, WifiBusHeld> for At<instances::WifiMac> {}
/// The PHY's module holds `CLK_FE_APB_EN`, and with it the modem's register bus.
impl StandsOn<front_end::Bus, WithPhy> for At<instances::Fe> {}
impl StandsOn<low_power::Bus, WithPhy> for At<instances::ModemLpcon> {}
/// The modem clocks' accounting opens the register bus at the first hold of anything.
impl StandsOn<low_power::Bus, ModemBusHeld> for At<instances::ModemLpcon> {}
/// A diagnostic read the bus's gates open.
impl StandsOn<low_power::Bus, ModemBusOpen<'_>> for At<instances::ModemLpcon> {}
/// The modem's system words lie behind the same bus, by the same proofs; and Wi-Fi's held module has it open too.
impl StandsOn<modem_system::Bus, ModemBusHeld> for At<instances::ModemSyscon> {}
impl StandsOn<modem_system::Bus, WithPhy> for At<instances::ModemSyscon> {}
impl StandsOn<modem_system::Bus, WifiBusHeld> for At<instances::ModemSyscon> {}
impl StandsOn<modem_system::Bus, ModemBusOpen<'_>> for At<instances::ModemSyscon> {}
