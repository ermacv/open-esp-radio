//! Where the radio's blocks lie: one family of places for the PHY, the modem and the Wi-Fi MAC.
//!
//! An operation of the radio is generic over [`RadioPlaces`]: the chip's by default, or a journal's
//! memories in a test, over which the same code runs. An instance is asked for by its name,
//! `P::At<instances::Fe>`; the few whose place says more than that, whose clock runs or whose reset
//! is held by a value, have a name with that bound.
#![forbid(unsafe_code)]

use oer_ip_espressif_coex_block::registers::clocks as coex;
use oer_ip_espressif_fe_block::registers::clocks as front_end;
use oer_ip_espressif_modem_pwr_block::{TimersMayRun, registers::clocks as power};
use oer_ip_espressif_wifi_bb_block::registers::clocks as baseband;
use oer_ip_espressif_wifi_mac_block::{
    Mac,
    registers::{clocks, resets},
};
use oer_portable_machine_mmio::{
    At, ChipPlaces, Places, Reaches, ResetBy, StandsByStates, StandsOn,
};
use oer_soc_espressif_esp32s31_pac::{
    instances, modem_lpcon::clocks as low_power, modem_syscon::clocks as modem_system,
};

use crate::{
    layouts::DmaWindow,
    peripherals::temperature_sensor::SensorPlaces,
    radio::{
        clocks::{
            ModemBusHeld, WifiBusHeld, WifiPowered, WithCalibration, WithCoexistence, WithPhy,
        },
        ieee80211::registers::{MacResetLine, WithMac},
        phy::power_words::ModemBusOpen,
    },
};

/// The places of the radio's blocks: [`ChipPlaces`], or a journal's in a test.
///
/// A name below is the same type as [`Places::At`] of its instance.
pub trait RadioPlaces:
    Sized
    + SensorPlaces
    + Places<At<instances::WifiBb> = Self::WifiBb>
    + Places<At<instances::WifiMac> = Self::WifiMac>
    + Places<At<instances::Coex> = Self::Coex>
    + Places<At<instances::ModemPwr> = Self::ModemPwr>
    + Places<At<instances::Fe> = Self::FrontEnd>
    + Places<At<instances::ModemLpcon> = Self::LowPower>
    + Places<At<instances::ModemSyscon> = Self::ModemSystem>
{
    /// The placement of the baseband's parts. The clock of its receive block is that of Wi-Fi's
    /// register bus: it runs while the PHY's calibration module holds it, and while a MAC is clocked.
    type WifiBb: StandsOn<baseband::Bus, WithCalibration> + StandsOn<baseband::Bus, WithMac>;
    /// The placement of the MAC's parts, whose descriptors lie in the chip's DMA window, whose block
    /// its line of `MODEM_SYSCON` holds in its reset, and whose clocks run while the radio's clocks
    /// says so. A MAC with its clocks on is the proof for what stands beside it, and Wi-Fi's bus held for the PHY's two
    /// words and the coexistence's one in the block.
    type WifiMac: Reaches<DmaWindow>
        + for<'l> ResetBy<resets::Mac, MacResetLine<'l, Self::ModemSystem>>
        + for<'c> StandsOn<clocks::Mac, WifiPowered<'c, Self>>
        + for<'c> StandsByStates<clocks::Bus, WifiPowered<'c, Self>>
        + StandsByStates<clocks::Bus, Mac<Self::WifiMac>>
        + StandsOn<clocks::Bus, WifiBusHeld>;
    /// The placement of the power block's parts. Wi-Fi's words in it have their clock while a MAC is clocked.
    type ModemPwr: StandsByStates<power::Wifi, WithMac> + StandsOn<power::Wifi, TimersMayRun>;
    /// The placement of the front end's parts, whose clock runs while the PHY's module is held.
    type FrontEnd: StandsOn<front_end::Bus, WithPhy>;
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
    /// The placement of the coexistence's block, whose clock runs while its module is held.
    type Coex: StandsOn<coex::Function, WithCoexistence>;
}

/// The analog bus at the places `P`: its master and the memory of its commands.
pub type RadioAnalogBus<P> = oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::AnalogBus<
    <P as Places>::At<instances::I2cAnaMst>,
    <P as Places>::At<instances::I2cAnaMstMem>,
>;

/// Every place whose blocks stand on these proofs is one.
impl<P> RadioPlaces for P
where
    P: SensorPlaces,
    P::At<instances::WifiBb>:
        StandsOn<baseband::Bus, WithCalibration> + StandsOn<baseband::Bus, WithMac>,
    P::At<instances::WifiMac>: Reaches<DmaWindow>
        + for<'l> ResetBy<resets::Mac, MacResetLine<'l, P::At<instances::ModemSyscon>>>
        + for<'c> StandsOn<clocks::Mac, WifiPowered<'c, P>>
        + for<'c> StandsByStates<clocks::Bus, WifiPowered<'c, P>>
        + StandsByStates<clocks::Bus, Mac<P::At<instances::WifiMac>>>
        + StandsOn<clocks::Bus, WifiBusHeld>,
    P::At<instances::ModemPwr>:
        StandsByStates<power::Wifi, WithMac> + StandsOn<power::Wifi, TimersMayRun>,
    P::At<instances::Fe>: StandsOn<front_end::Bus, WithPhy>,
    P::At<instances::ModemLpcon>: StandsOn<low_power::Bus, ModemBusHeld>
        + StandsOn<low_power::Bus, WithPhy>
        + for<'c> StandsOn<low_power::Bus, ModemBusOpen<'c>>,
    P::At<instances::ModemSyscon>: StandsOn<modem_system::Bus, ModemBusHeld>
        + StandsOn<modem_system::Bus, WithPhy>
        + StandsOn<modem_system::Bus, WifiBusHeld>
        + for<'c> StandsOn<modem_system::Bus, ModemBusOpen<'c>>,
    P::At<instances::Coex>: StandsOn<coex::Function, WithCoexistence>,
{
    type WifiBb = P::At<instances::WifiBb>;
    type WifiMac = P::At<instances::WifiMac>;
    type ModemPwr = P::At<instances::ModemPwr>;
    type FrontEnd = P::At<instances::Fe>;
    type LowPower = P::At<instances::ModemLpcon>;
    type ModemSystem = P::At<instances::ModemSyscon>;
    type Coex = P::At<instances::Coex>;
}

/// The calibration module of the PHY's clocks holds `CLK_WIFI_APB_EN`.
impl StandsOn<baseband::Bus, WithCalibration> for At<instances::WifiBb> {}
/// So does Wi-Fi's module, and there is a MAC with its clocks on while that is held.
impl StandsOn<baseband::Bus, WithMac> for At<instances::WifiBb> {}
/// The coexistence module of the modem's clocks holds `CLK_COEX_EN`.
impl StandsOn<coex::Function, WithCoexistence> for At<instances::Coex> {}
/// Wi-Fi's modem clock module holds both of the MAC's clocks.
impl StandsOn<clocks::Mac, WifiPowered<'_, ChipPlaces>> for At<instances::WifiMac> {}
impl StandsOn<clocks::Bus, WifiPowered<'_, ChipPlaces>> for At<instances::WifiMac> {}
/// The MAC goes through its states by value, and Wi-Fi's level holds the module under them: its body
/// ([`WifiOff::on`](crate::radio::ieee80211::client::WifiOff::on)) has to give the MAC back at rest before the module is
/// released, and a body that is let go drops the MAC before the level's guard ends.
impl StandsByStates<clocks::Bus, WifiPowered<'_, ChipPlaces>> for At<instances::WifiMac> {}
/// Whoever holds a module that lists `CLK_WIFI_APB_EN` says so by this value.
impl StandsOn<clocks::Bus, WifiBusHeld> for At<instances::WifiMac> {}
/// `CLK_WIFIPWR_EN` opens behind Wi-Fi's module and before the MAC becomes clocked, by [`WifiPowered`] alone, and closes
/// behind the MAC at rest.
impl StandsOn<power::Wifi, WithMac> for At<instances::ModemPwr> {}
/// The MAC's timers run in its open state, which ends under the same level.
impl StandsByStates<power::Wifi, WithMac> for At<instances::ModemPwr> {}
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
