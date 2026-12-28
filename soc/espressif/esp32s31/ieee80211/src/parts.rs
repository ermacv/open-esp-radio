//! The radio as the chip's root gives it, split for its two tasks: the session's, on the application's
//! level, and the port's, on the radio's.

use core::mem::MaybeUninit;

use oer_ip_espressif_wifi_mac_block::{Addresses as MacAddresses, MacAddress};
use oer_portable_crypto_contracts_engine::random::{RandomRefused, RandomSource};
use oer_portable_memory_placement::Occupied;
use oer_portable_time_values::Duration;
use oer_protocols_radio_regulatory::{Mbm, PowerLimits};
use oer_soc_espressif_esp32s31_composition::addresses::Addresses;
use oer_soc_espressif_esp32s31_composition::platform::Entropy;
use oer_soc_espressif_esp32s31_drivers_radio_phy::{
    PhyTxTargetPowerProfile,
    owner::{ChipPhy, PhyStateRight},
};
use oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::{
    Sensor, SensorPlacement, SensorSupply,
};
use oer_soc_espressif_esp32s31_hal::radio::coex::CoexPtiTable;
use oer_soc_espressif_esp32s31_hal::radio::domain::RadioDomain;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::WifiOff;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::init::{
    MacCoexEvent, MacCoexPti, MacCoexPtiSource, MacColdStartConfig, MacDelayEntropy,
};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::WifiRxDmaRegisters;
use oer_soc_espressif_esp32s31_hal::system::root::{ProtocolPartitions, RadioHardware};
use oer_soc_espressif_esp32s31_hal::types::SlowClockPeriod;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::AnalogBus;
use oer_soc_espressif_esp32s31_platform_board as board;

/// What the session owns, everything off.
pub struct SessionParts {
    /// The radio's domain, in its place.
    pub radio: Occupied<'static, RadioDomain>,
    /// The PHY's right.
    pub right: PhyStateRight<ChipPhy>,
    /// The analog bus, lent to a registration for its life.
    pub bus: AnalogBus,
    pub sensor: Sensor<SensorPlacement>,
    /// What the sensor stands on.
    pub sensor_supply: SensorSupply,
    /// Wi-Fi, off.
    pub wifi: WifiOff,
}

/// Split the radio between its two tasks, its domain in `place`: the session's parts and the receive
/// walker's registers. No register is written.
pub fn split(
    place: &'static mut MaybeUninit<RadioDomain>,
    radio: RadioHardware,
) -> (SessionParts, WifiRxDmaRegisters) {
    let (radio, partitions) = radio.split(place);
    let ProtocolPartitions {
        wifi,
        phy: right,
        analog: bus,
        sensor,
        sensor_supply,
    } = partitions;
    let (wifi, walker) = WifiOff::from_partition(wifi);
    (
        SessionParts {
            radio,
            right,
            bus,
            sensor,
            sensor_supply,
            wifi,
        },
        walker,
    )
}

/// What the program found of the chip as it started, and drew.
#[derive(Clone, Copy)]
pub struct Identity {
    pub addresses: Addresses,
    /// A word of the generator's.
    pub seed: u32,
    pub slow_clock: SlowClockPeriod,
}

/// The platform's values that a cold start of the MAC reads: the four events of the coexistence table
/// and a random word.
///
/// SOURCE: `oer-soc-espressif-esp32s31-drivers-radio-client` `wifi::MacColdSources` and
/// `MAC_COEX_EVENTS`, at the tag `legacy-wifi-2026-11-20`.
pub struct Sources {
    delay_random: u32,
}

impl MacCoexPtiSource for Sources {
    fn mac_coex_pti(&mut self, event: MacCoexEvent) -> MacCoexPti {
        MacCoexPti::from(CoexPtiTable::VENDOR.pti(event.coex_event()))
    }
}

impl MacDelayEntropy for Sources {
    fn mac_delay_random(&mut self) -> u32 {
        self.delay_random
    }
}

/// How long the MAC's ready edge may take; the vendor waits for ever.
pub(crate) const READY_WITHIN: Duration = Duration::from_millis(1);

/// What every cold start of the MAC takes, data alone.
pub(crate) const fn cold(identity: &Identity) -> (Sources, MacColdStartConfig) {
    (
        Sources {
            delay_random: identity.seed,
        },
        MacColdStartConfig {
            addresses: MacAddresses {
                station: MacAddress::new(identity.addresses.station.get().octets()),
                access_point: MacAddress::new(identity.addresses.access_point.get().octets()),
            },
            slow_clock: identity.slow_clock,
        },
    )
}

/// The powers that the PHY is calibrated for.
pub(crate) const TARGETS: PhyTxTargetPowerProfile = PhyTxTargetPowerProfile::PRODUCTION;

/// What besides the domain bounds the powers: the board's antenna, the most that the PHY tunes to and
/// the application's cap.
pub(crate) fn power_limits(cap: Option<Mbm>) -> PowerLimits {
    board::wifi_power_limits(TARGETS.highest().mbm(), cap)
}

/// The chip's generator, as the source of the station's random octets.
pub struct Random(pub Entropy);

impl RandomSource for Random {
    fn fill(&mut self, octets: &mut [u8]) -> Result<(), RandomRefused> {
        // What the health test found is the generator's own record; the next draw starts it again.
        self.0.fill(octets).map_err(|_| RandomRefused)
    }
}
