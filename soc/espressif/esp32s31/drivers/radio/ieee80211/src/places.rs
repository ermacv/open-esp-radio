//! Where the MAC's parts lie: the radio's places, with what a MAC with its clocks on opens and the line that resets
//! it.

use oer_ip_espressif_modem_pwr_block::registers::clocks as power;
use oer_ip_espressif_wifi_bb_block::registers::{clocks as baseband, conditions::Published};
use oer_ip_espressif_wifi_mac_block::registers::resets;
use oer_portable_machine_mmio::{ResetBy, StandsByStates, StandsOn};
use oer_soc_espressif_esp32s31_hal::radio::clocks::WifiMacLine;
use oer_soc_espressif_esp32s31_hal::radio::places::{ChipModemPwr, ChipWifiBb, RadioPlaces};

use crate::registers::WithMac;

/// The places that the port's operations are written over: the chip's, or a journal's in a test.
///
/// - The baseband's receive block has its clock while a MAC is clocked, and its other words the power state that they want.
/// - The MAC's block is held in its reset by its own line of `MODEM_SYSCON`.
/// - Wi-Fi's words in the power block have their clock while a MAC is clocked.
pub trait MacPlaces:
    RadioPlaces<
        WifiBb: StandsOn<baseband::Bus, WithMac> + StandsOn<Published, WithMac>,
        WifiMac: for<'l> ResetBy<resets::Mac, WifiMacLine<'l, <Self as RadioPlaces>::ModemSystem>>,
        ModemPwr: StandsByStates<power::Wifi, WithMac>,
    >
{
}

/// Every place whose blocks stand on these proofs is one.
impl<P> MacPlaces for P where
    P: RadioPlaces<
            WifiBb: StandsOn<baseband::Bus, WithMac> + StandsOn<Published, WithMac>,
            WifiMac: for<'l> ResetBy<resets::Mac, WifiMacLine<'l, <P as RadioPlaces>::ModemSystem>>,
            ModemPwr: StandsByStates<power::Wifi, WithMac>,
        >
{
}

/// Wi-Fi's module holds `CLK_WIFI_APB_EN`, and there is a MAC with its clocks on while that is held.
impl StandsOn<baseband::Bus, WithMac> for ChipWifiBb {}
/// That module is a hold like any other, and the first hold publishes the modem's power state.
impl StandsOn<Published, WithMac> for ChipWifiBb {}
/// `CLK_WIFIPWR_EN` opens behind Wi-Fi's module and before the MAC becomes clocked, by [`WifiHeld`](oer_soc_espressif_esp32s31_hal::radio::clocks::WifiHeld) alone, and closes
/// behind the MAC at rest.
impl StandsOn<power::Wifi, WithMac> for ChipModemPwr {}
/// The MAC's timers run in its open state, which ends under the same level.
impl StandsByStates<power::Wifi, WithMac> for ChipModemPwr {}
