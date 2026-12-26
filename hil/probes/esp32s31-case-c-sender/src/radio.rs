//! The radio of the probes, on two levels: the PHY and Wi-Fi's level are the radio's session's, a
//! task of the application's level; the MAC, the receive ring and the transmit half are the port's,
//! the radio level's task. Here lie the split of the radio between the two and what a cold start of
//! the MAC takes. Shared by the probes of the pair and of the port, which include this file; the
//! pair's own start and stop are `own_run.rs`'s.

use core::mem::MaybeUninit;

use oer_portable_memory_placement::Occupied;
use oer_protocols_ieee80211_contracts_lower_mac::RegulatedChannel;
use oer_protocols_ieee80211_wire::channel::{Channel, Ghz2_4Channel};
use oer_protocols_radio_regulatory::{Country, Mbm, Permitted, PowerLimits, RegulatoryDomain};
use oer_soc_espressif_esp32s31_drivers_radio_phy::{
    PhyTxTargetPowerProfile,
    owner::{ChipPhy, PhyStateRight},
};
use oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::{SarSide, TemperatureDevice};
use oer_soc_espressif_esp32s31_hal::{
    radio::domain::RadioDomain,
    radio::ieee80211::{
        client::WifiOff,
        init::{
            MacCoexEvent, MacCoexPti, MacCoexPtiSource, MacColdStartConfig, MacDelayEntropy,
            MacSlowClockCalibration, MacSlowClockCalibrationSource,
        },
        registers::WifiRxDmaRegisters,
    },
    system::owner::MacPowerInterruptRegisters,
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
    /// The temperature sensor's device.
    pub(crate) sensor: TemperatureDevice,
    /// The analog side the sensor stands on.
    pub(crate) sar: SarSide,
    /// Wi-Fi, off.
    pub(crate) wifi: WifiOff,
    /// The settle counter at the adopted CPU rate.
    pub(crate) cycles: oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter,
}

/// What the port owns of the radio while its MAC is the session's.
pub struct PortParts {
    /// The receive walker's registers.
    pub(crate) walker: WifiRxDmaRegisters,
    /// The power bank: a run of the MAC opens it.
    pub(crate) power_irq: MacPowerInterruptRegisters,
    pub(crate) identity: Identity,
    /// The settle counter at the adopted CPU rate.
    pub(crate) cycles: oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter,
}

/// The probes' policy of the radio: the vendor's tracking, and RF open for five
/// milliseconds with nobody needing it, so that a turn asked again at once finds
/// it open and one that waits finds it closed.
pub(crate) const POLICY: oer_soc_espressif_esp32s31_drivers_radio_session::Policy =
    oer_soc_espressif_esp32s31_drivers_radio_session::Policy::vendor(
        oer_portable_time_values::Duration::from_millis(5),
    );

/// Split the radio between its two tasks, its domain in `place`. No register is written.
pub(crate) fn split(
    place: &'static mut MaybeUninit<Radio>,
    radio: oer_soc_espressif_esp32s31_hal::system::root::RadioHardware,
    power_irq: MacPowerInterruptRegisters,
    identity: Identity,
    cycles: oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter,
) -> (SessionParts, PortParts) {
    let (radio, partitions) = radio.split(place);
    let oer_soc_espressif_esp32s31_hal::system::root::ProtocolPartitions {
        wifi,
        phy: right,
        analog: bus,
        sensor,
        sar,
    } = partitions;
    let (wifi, walker) = WifiOff::from_partition(wifi);
    (
        SessionParts {
            radio,
            right,
            bus,
            sensor,
            sar,
            wifi,
            cycles,
        },
        PortParts {
            walker,
            power_irq,
            identity,
            cycles,
        },
    )
}

/// The platform values the MAC cold start reads.
///
/// SOURCE: `oer-soc-espressif-esp32s31-drivers-radio-client` `wifi::MacColdSources` and
/// `MAC_COEX_EVENTS` (the four events in `MacColdCoexPti::query` order), at
/// the tag `legacy-wifi-2026-11-20`.
pub(crate) struct Sources {
    pti: [MacCoexPti; 4],
    delay_random: u32,
}

impl MacCoexPtiSource for Sources {
    fn mac_coex_pti(&mut self, event: MacCoexEvent) -> MacCoexPti {
        let [one, three, ten, fifteen] = self.pti;
        match event {
            MacCoexEvent::Event1 => one,
            MacCoexEvent::Event3 => three,
            MacCoexEvent::Event10 => ten,
            MacCoexEvent::Event15 => fifteen,
        }
    }
}

impl MacDelayEntropy for Sources {
    fn mac_delay_random(&mut self) -> u32 {
        self.delay_random
    }
}

impl MacSlowClockCalibrationSource for Sources {
    fn mac_slow_clock_calibration(&mut self) -> MacSlowClockCalibration {
        MacSlowClockCalibration::Unavailable
    }
}

/// How long the MAC's ready edge may take; the vendor waits forever.
pub(crate) const READY_WITHIN: oer_portable_time_values::Duration =
    oer_portable_time_values::Duration::from_millis(1);

/// What every cold start of the MAC takes of the platform, and its addresses: data alone.
pub(crate) fn cold(identity: Identity) -> (Sources, MacColdStartConfig) {
    let events = [
        MacCoexEvent::Event1,
        MacCoexEvent::Event3,
        MacCoexEvent::Event10,
        MacCoexEvent::Event15,
    ];
    let sources = Sources {
        pti: events.map(|event| {
            MacCoexPti::from(
                oer_soc_espressif_esp32s31_hal::radio::coex::CoexPtiTable::VENDOR
                    .pti(event.coex_event()),
            )
        }),
        delay_random: identity.seed,
    };
    let mac = MacColdStartConfig {
        station_address: identity.station,
        access_point_address: identity.ap,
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

/// The addresses and the entropy of the session, its data for its life.
#[derive(Clone, Copy)]
pub(crate) struct Identity {
    pub(crate) seed: u32,
    pub(crate) station: [u8; 6],
    pub(crate) ap: [u8; 6],
}

/// The radio's private hand-over between its owner, a task of the
/// application's level, and the radio level's task: `portable/memory/hand-over`'s
/// exchange, one command in work at a time and its one result. The radio's
/// end is notified by a pend of its level task's line (`N`, the image's
/// `LevelNotify`), the owner's end by ordinary wakers. The composition
/// splits it once: the owner holds [`Commands`], the radio level's task
/// [`Work`], and nothing else names them.
pub(crate) type Handover<Q, A, N> = oer_portable_memory_hand_over::exchange::Exchange<
    Q,
    A,
    N,
    oer_portable_memory_hand_over::AtomicWaker,
>;
/// The owner's end of the hand-over: the console lends it to each command.
pub(crate) type Commands<Q, A, N> =
    oer_hil_agent::line::Line<'static, Q, A, N, oer_portable_memory_hand_over::AtomicWaker>;
/// The radio level's end of the hand-over.
pub(crate) type Work<Q, A, N> = oer_portable_memory_hand_over::exchange::Answering<
    'static,
    Q,
    A,
    N,
    oer_portable_memory_hand_over::AtomicWaker,
>;
/// The hand-over whose radio level's end is notified by `asked`, its line's
/// pend.
pub(crate) const fn handover<Q, A, N: oer_portable_memory_hand_over::QueueNotify>(
    asked: N,
) -> Handover<Q, A, N> {
    oer_portable_memory_hand_over::exchange::Exchange::with_notifies(
        asked,
        oer_portable_memory_hand_over::AtomicWaker::new(),
    )
}
