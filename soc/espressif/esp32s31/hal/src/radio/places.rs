//! Where the radio's blocks lie: one family of places for the PHY, the modem and the Wi-Fi MAC.
//!
//! An operation of the radio is generic over [`RadioPlaces`]: the chip's by default, or a journal's
//! memories in a test, over which the same code runs. An instance is asked for by its name,
//! `P::At<instances::Fe>`; the few whose place says more than that, whose clock runs or whose reset
//! is held by a value, have a name with that bound.
#![forbid(unsafe_code)]

use oer_ip_espressif_coex_block::grant_protect::clocks as coex;
use oer_ip_espressif_wifi_bb_block::clocked::clocks as baseband;
use oer_ip_espressif_wifi_mac_block::{clocks, registers::resets};
use oer_portable_machine_mmio::{At, ClockedBy, Instance, Placement, Reaches, ResetBy};
use oer_soc_espressif_esp32s31_pac::instances;

use crate::{
    layouts::DmaWindow,
    radio::{
        domain::{WifiPowered, WithCalibration, WithCoexistence},
        ieee80211::registers::{MacResetLine, WifiBus},
    },
};

pub(crate) mod sealed {
    /// Only this crate says where the radio's blocks lie.
    pub trait Sealed {}
}

/// A place for each instance.
pub trait Places {
    /// The placement of the parts of the instance `I`.
    type At<I: Instance>: Placement;
}

/// The places of the radio's blocks: [`ChipPlaces`], or a journal's in a test.
///
/// A name below is the same type as [`Places::At`] of its instance.
pub trait RadioPlaces:
    sealed::Sealed
    + Sized
    + Places<At<instances::WifiBb> = Self::WifiBb>
    + Places<At<instances::WifiMac> = Self::WifiMac>
    + Places<At<instances::Coex> = Self::Coex>
{
    /// The placement of the baseband's parts. The clock of its receive block is that of Wi-Fi's
    /// register bus: it runs while the PHY's calibration module holds it, and while a MAC is clocked.
    type WifiBb: ClockedBy<baseband::Bus, WithCalibration>
        + for<'m> ClockedBy<baseband::Bus, WifiBus<'m, Self::WifiMac>>;
    /// The placement of the MAC's parts, whose descriptors lie in the chip's DMA window, whose block
    /// its line of `MODEM_SYSCON` holds in its reset, and whose clocks run while the radio's domain
    /// says so.
    type WifiMac: Reaches<DmaWindow>
        + for<'l> ResetBy<resets::Mac, MacResetLine<'l, Self::At<instances::ModemSyscon>>>
        + for<'c> ClockedBy<clocks::Mac, WifiPowered<'c, Self>>
        + for<'c> ClockedBy<clocks::Bus, WifiPowered<'c, Self>>;
    /// The placement of the coexistence's block, whose clock runs while its module is held.
    type Coex: ClockedBy<coex::Function, WithCoexistence>;
    /// The coexistence's blocks that the radio's domain holds at these places.
    type Coexistence: crate::radio::modem::ownership::CoexistenceBlocks<Self::Coex>;
}

/// The analog bus at the places `P`: its master and the memory of its commands.
pub type RadioAnalogBus<P> = oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::AnalogBus<
    <P as Places>::At<instances::I2cAnaMst>,
    <P as Places>::At<instances::I2cAnaMstMem>,
>;

/// The chip's own places, at their fixed addresses.
pub enum ChipPlaces {}

impl sealed::Sealed for ChipPlaces {}

impl Places for ChipPlaces {
    type At<I: Instance> = At<I>;
}

impl RadioPlaces for ChipPlaces {
    type WifiBb = At<instances::WifiBb>;
    type WifiMac = At<instances::WifiMac>;
    type Coex = At<instances::Coex>;
    type Coexistence = oer_soc_espressif_esp32s31_pac::ownership::CoexistencePeripherals;
}

/// The calibration module of the PHY's clocks holds `CLK_WIFI_APB_EN`.
impl ClockedBy<baseband::Bus, WithCalibration> for At<instances::WifiBb> {}
/// So does a clocked MAC ([`WifiBus`]).
impl ClockedBy<baseband::Bus, WifiBus<'_, At<instances::WifiMac>>> for At<instances::WifiBb> {}
/// The coexistence module of the modem's clocks holds `CLK_COEX_EN`.
impl ClockedBy<coex::Function, WithCoexistence> for At<instances::Coex> {}
/// Wi-Fi's modem clock module holds both of the MAC's clocks.
impl ClockedBy<clocks::Mac, WifiPowered<'_, ChipPlaces>> for At<instances::WifiMac> {}
impl ClockedBy<clocks::Bus, WifiPowered<'_, ChipPlaces>> for At<instances::WifiMac> {}

#[cfg(any(test, feature = "test-support"))]
pub mod journal;
