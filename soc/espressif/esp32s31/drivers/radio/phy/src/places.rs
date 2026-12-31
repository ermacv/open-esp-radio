//! Where the PHY's parts lie.

use oer_ip_espressif_coex_block::registers::clocks as coex;
use oer_ip_espressif_fe_block::registers::clocks as front_end;
use oer_ip_espressif_i2c_ana_mst_block::clocks as analog_master;
use oer_ip_espressif_wifi_bb_block::registers::{clocks as baseband, conditions::Published};
use oer_ip_espressif_wifi_mac_block::registers::clocks as mac;
use oer_portable_machine_mmio::{Places, StandsOn};
use oer_soc_espressif_esp32s31_drivers_radio_clocks::{
    WifiBusHeld, WithCalibration, WithCoexistence, WithPhy, places::ClockPlaces,
};
use oer_soc_espressif_esp32s31_hal::{instances, peripherals::temperature_sensor::SensorPlaces};

/// The places that the PHY's operations are written over, the clocks' among them: the chip's by default, or a
/// journal's in a test, over which the same code runs.
///
/// - The baseband's receive block has the clock of Wi-Fi's register bus: it runs while the calibration module holds it.
///   Its other words answer while the modem's power state is published: while the PHY's module is held, or one that
///   lists Wi-Fi's register bus.
/// - The PHY's words in the MAC's block are reached while Wi-Fi's register bus is held.
pub trait PhyPlaces:
    ClockPlaces<
        WifiBb: StandsOn<baseband::Bus, WithCalibration>
                    + StandsOn<Published, WithPhy>
                    + StandsOn<Published, WifiBusHeld>,
        WifiMac: StandsOn<mac::Bus, WifiBusHeld>,
    > + SensorPlaces
    + Places<At<instances::Coex> = Self::Coex>
    + Places<At<instances::Fe> = Self::FrontEnd>
    + Places<At<instances::I2cAnaMst> = Self::AnalogMaster>
{
    /// The placement of the front end's parts, whose clock runs while the PHY's module is held.
    type FrontEnd: StandsOn<front_end::Bus, WithPhy>;
    /// The placement of the analog bus's master, whose clock runs while the PHY's module is held.
    type AnalogMaster: StandsOn<analog_master::Master, WithPhy>;
    /// The placement of the coexistence's block, whose clock runs while its module is held.
    type Coex: StandsOn<coex::Function, WithCoexistence>;
}

/// Every place whose blocks stand on these proofs is one.
impl<P> PhyPlaces for P
where
    P: ClockPlaces<
            WifiBb: StandsOn<baseband::Bus, WithCalibration>
                        + StandsOn<Published, WithPhy>
                        + StandsOn<Published, WifiBusHeld>,
            WifiMac: StandsOn<mac::Bus, WifiBusHeld>,
        > + SensorPlaces,
    P::At<instances::Fe>: StandsOn<front_end::Bus, WithPhy>,
    P::At<instances::I2cAnaMst>: StandsOn<analog_master::Master, WithPhy>,
    P::At<instances::Coex>: StandsOn<coex::Function, WithCoexistence>,
{
    type FrontEnd = P::At<instances::Fe>;
    type AnalogMaster = P::At<instances::I2cAnaMst>;
    type Coex = P::At<instances::Coex>;
}

/// The analog bus at the places `P`: its master and the memory of its commands.
pub type AnalogBus<P> = oer_soc_espressif_esp32s31_hal::peripherals::analog_bus::AnalogBus<
    <P as PhyPlaces>::AnalogMaster,
    <P as Places>::At<instances::I2cAnaMstMem>,
>;

/// The analog bus at the places `P` with its master's clock on.
pub type OpenAnalogBus<'c, P> = oer_soc_espressif_esp32s31_hal::peripherals::analog_bus::OpenBus<
    'c,
    <P as PhyPlaces>::AnalogMaster,
    <P as Places>::At<instances::I2cAnaMstMem>,
>;
