//! Where the MAC's parts lie, with what a MAC with its clocks on opens and the line that resets
//! it.

use oer_ip_espressif_modem_pwr_block::{TimersMayRun, registers::clocks as power};
use oer_ip_espressif_wifi_bb_block::registers::{clocks as baseband, conditions::Published};
use oer_ip_espressif_wifi_mac_block::{
    Mac,
    registers::{clocks, resets},
};
use oer_portable_machine_mmio::{At, Places, Reaches, ResetBy, StandsByStates, StandsOn};
use oer_soc_espressif_esp32s31_drivers_radio_clocks::{
    WifiBusHeld, WifiHeld, WifiMacLine, places::ClockPlaces,
};
use oer_soc_espressif_esp32s31_root::{instances, layouts::DmaWindow};

use crate::registers::WithMac;

/// The places that the port's operations are written over, the clocks' among them: the chip's by default, or a
/// journal's in a test, over which the same code runs.
///
/// - Wi-Fi's words in the baseband: its receive block has its clock while a MAC is clocked, and its other words the power
///   state that they want.
/// - The MAC's descriptors lie in the chip's DMA window, and its clocks run while the radio's clocks say so. A MAC with
///   its clocks on is the proof for what stands beside it. The block is held in its reset by its own line of
///   `MODEM_SYSCON`.
pub trait MacPlaces:
    ClockPlaces<
        WifiBb: StandsOn<baseband::Bus, WithMac> + StandsOn<Published, WithMac>,
        WifiMac: Reaches<DmaWindow>
                     + StandsOn<clocks::Mac, WifiHeld>
                     + StandsByStates<clocks::Bus, WifiHeld>
                     + StandsByStates<clocks::Bus, Mac<<Self as ClockPlaces>::WifiMac>>
                     + StandsOn<clocks::Bus, WifiBusHeld>
                     + for<'l> ResetBy<
            resets::Mac,
            WifiMacLine<'l, <Self as ClockPlaces>::ModemSystem>,
        >,
    > + Places<At<instances::ModemPwr> = Self::ModemPwr>
{
    /// The placement of the power block's parts. Wi-Fi's words in it have their clock while a MAC is clocked.
    type ModemPwr: StandsOn<power::Wifi, TimersMayRun> + StandsByStates<power::Wifi, WithMac>;
}

/// Every place whose blocks stand on these proofs is one.
impl<P> MacPlaces for P
where
    P: ClockPlaces<
            WifiBb: StandsOn<baseband::Bus, WithMac> + StandsOn<Published, WithMac>,
            WifiMac: Reaches<DmaWindow>
                         + StandsOn<clocks::Mac, WifiHeld>
                         + StandsByStates<clocks::Bus, WifiHeld>
                         + StandsByStates<clocks::Bus, Mac<<P as ClockPlaces>::WifiMac>>
                         + StandsOn<clocks::Bus, WifiBusHeld>
                         + for<'l> ResetBy<
                resets::Mac,
                WifiMacLine<'l, <P as ClockPlaces>::ModemSystem>,
            >,
        >,
    P::At<instances::ModemPwr>:
        StandsOn<power::Wifi, TimersMayRun> + StandsByStates<power::Wifi, WithMac>,
{
    type ModemPwr = P::At<instances::ModemPwr>;
}

/// Wi-Fi's module holds `CLK_WIFI_APB_EN`, and there is a MAC with its clocks on while that is held.
impl StandsOn<baseband::Bus, WithMac> for At<instances::WifiBb> {}
/// That module is a hold like any other, and the first hold publishes the modem's power state.
impl StandsOn<Published, WithMac> for At<instances::WifiBb> {}
/// `CLK_WIFIPWR_EN` opens behind Wi-Fi's module and before the MAC becomes clocked, by [`WifiHeld`](oer_soc_espressif_esp32s31_drivers_radio_clocks::WifiHeld) alone, and closes
/// behind the MAC at rest.
impl StandsOn<power::Wifi, WithMac> for At<instances::ModemPwr> {}
/// The MAC's timers run in its open state, which ends under the same level.
impl StandsByStates<power::Wifi, WithMac> for At<instances::ModemPwr> {}
