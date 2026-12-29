//! The radio of the probes, on two levels: the PHY and Wi-Fi's level are the radio's session's, a
//! task of the application's level; the MAC, the receive ring and the transmit half are the port's,
//! the radio level's task. Here lie the split of the radio between the two and what a cold start of
//! the MAC takes. Shared by the probes of the pair and of the port, which include this file; the
//! pair's own start and stop are `own_run.rs`'s.

use core::mem::MaybeUninit;
use oer_ip_espressif_wifi_mac_block::MacAddress;
use oer_protocols_ieee802_wire::IndividualAddress;

use oer_portable_memory_placement::Occupied;
use oer_protocols_ieee80211_contracts_lower_mac::RegulatedChannel;
use oer_protocols_ieee80211_wire::channel::{Channel, Ghz2_4Channel};
use oer_protocols_radio_regulatory::{Country, Mbm, Permitted, PowerLimits, RegulatoryDomain};
use oer_soc_espressif_esp32s31_drivers_radio_phy::PhyTxTargetPowerProfile;
use oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::{
    SensorPlacement, SensorSupply, ShutSensor,
};
use oer_soc_espressif_esp32s31_hal::radio::domain::{ChipPhy, PhyStateRight};
use oer_soc_espressif_esp32s31_hal::{
    radio::domain::RadioDomain,
    radio::ieee80211::{
        client::WifiOff,
        init::{MacColdStartConfig, MacDelayEntropy},
        registers::WifiRxDmaRegisters,
    },
};
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::AnalogBus;
use oer_soc_espressif_esp32s31_platform_board as board;

pub(crate) type Radio = RadioDomain;
/// The radio level's one timer: TIMG0 T0's deadline, read on the
/// application's clock.
pub(crate) type TaskTimer = oer_soc_espressif_family_platform_executor::LevelTimer<
    oer_soc_espressif_esp32s31_composition::start::SystemClock,
>;
/// The level's timer beside the settle counter at the adopted CPU
/// rate: what the MAC's cold preparation takes.
pub(crate) type RadioTimer<'t> = oer_soc_espressif_esp32s31_drivers_radio_phy::wait::PhyTimer<
    't,
    TaskTimer,
    oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter,
>;

/// The radio split for its two tasks: what the session owns, everything off.
pub struct SessionParts {
    /// The radio's domain, in its place.
    pub(crate) radio: Occupied<'static, Radio>,
    /// The PHY's right.
    pub(crate) right: PhyStateRight<ChipPhy>,
    /// The analog bus, lent to a registration for its life.
    pub(crate) bus: AnalogBus,
    /// The temperature sensor.
    pub(crate) sensor: ShutSensor<SensorPlacement>,
    /// What the sensor stands on.
    pub(crate) sensor_supply: SensorSupply,
    /// Wi-Fi, off.
    pub(crate) wifi: WifiOff,
    /// The settle counter at the adopted CPU rate.
    pub(crate) cycles: oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter,
}

/// What the port owns of the radio while its MAC is the session's.
pub struct PortParts {
    /// The receive walker's registers.
    pub(crate) walker: WifiRxDmaRegisters,
    pub(crate) identity: Identity,
    /// The settle counter at the adopted CPU rate.
    pub(crate) cycles: oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter,
}

/// The probes' policy of the radio: the vendor's tracking, and RF open for five
/// milliseconds with nobody needing it, so that a turn asked again at once finds
/// it open and one that waits finds it closed.
pub(crate) const POLICY: oer_soc_espressif_esp32s31_drivers_radio_session::RfPolicy =
    oer_soc_espressif_esp32s31_drivers_radio_session::RfPolicy::vendor(
        oer_portable_time_values::Duration::from_millis(5),
    );

/// Split the radio between its two tasks, its domain in `place`. No register is written.
pub(crate) fn split(
    place: &'static mut MaybeUninit<Radio>,
    radio: oer_soc_espressif_esp32s31_hal::radio::partitions::RadioHardware,
    reference: oer_soc_espressif_esp32s31_hal::radio::domain::Reference,
    identity: Identity,
    cycles: oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter,
) -> (SessionParts, PortParts) {
    let (radio, partitions) = radio.split(place, reference);
    let oer_soc_espressif_esp32s31_hal::radio::partitions::ProtocolPartitions {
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
            cycles,
        },
        PortParts {
            walker,
            identity,
            cycles,
        },
    )
}

/// The platform's value that the MAC's cold start reads: a random word.
pub(crate) struct Sources {
    delay_random: u32,
}

impl MacDelayEntropy for Sources {
    fn mac_delay_random(&mut self) -> u32 {
        self.delay_random
    }
}

/// How long the MAC's ready edge may take; the vendor waits forever.
pub(crate) const READY_WITHIN: oer_portable_time_values::Duration =
    oer_portable_time_values::Duration::from_millis(1);

/// What every cold start of the MAC takes of the platform, and its addresses: data alone.
pub(crate) fn cold(identity: Identity) -> (Sources, MacColdStartConfig) {
    let sources = Sources {
        delay_random: identity.seed,
    };
    let mac = MacColdStartConfig {
        addresses: oer_ip_espressif_wifi_mac_block::Addresses {
            station: MacAddress::new(identity.station.get().octets()),
            access_point: MacAddress::new(identity.ap.get().octets()),
        },
        slow_clock: identity.slow_clock,
    };
    (sources, mac)
}

/// The most that the probes send at, the stand's choice: 10 dBm.
const STAND_CAP: Mbm = Mbm::new(1000);

/// What besides the domain bounds the powers: the board's antenna, the most that the PHY tunes to
/// and the stand's cap.
pub(crate) fn power_limits() -> PowerLimits {
    let most = PhyTxTargetPowerProfile::PRODUCTION.highest().mbm();
    board::wifi_power_limits(most, Some(STAND_CAP))
}

/// `channel` as the domain of the stand permits it.
pub(crate) fn permitted(channel: Ghz2_4Channel) -> Option<Permitted<RegulatedChannel>> {
    RegulatoryDomain::of(Country::new(*b"DE").ok()?)?
        .permit(RegulatedChannel::from(Channel::from(channel)))
        .ok()
}

/// The addresses, the entropy and the slow clock of the session, its data for its life.
#[derive(Clone, Copy)]
pub(crate) struct Identity {
    pub(crate) seed: u32,
    pub(crate) station: IndividualAddress,
    pub(crate) ap: IndividualAddress,
    pub(crate) slow_clock: oer_soc_espressif_esp32s31_hal::types::SlowClockPeriod,
}
