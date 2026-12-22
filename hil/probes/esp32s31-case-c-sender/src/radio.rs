//! The radio held by the probe: Wi-Fi brought up by the public operations of
//! the PHY crate and the HAL in the radio system's order (README, "The
//! order"), and the receive ring's start and stop by the path table of
//! `tasks/277` (the cold preparation, the channel, the core, the publication,
//! the walker; the walker's edge, the stop request, the reset after a stop,
//! the release). Shared by the case C sender and the receive ring's probe
//! (`esp32s31-rx-ring`), which includes this file.

use core::mem::MaybeUninit;

use oer_chips_esp32s31_hal::peripherals::temperature_sensor::{
    PoweredTemperature, TemperatureDevice,
};
use oer_chips_esp32s31_hal::{
    layouts::DmaWindow,
    radio::domain::RadioDomain,
    radio::ieee80211::{
        client::{MacFirstReset, WifiClocked, WifiClocksOn, WifiCold},
        dma::receive::{RxRing, RxRingParts, WalkerEdge, WalkerEnabled},
        init::{
            MAC_COLD_HANDSHAKE_DEADLINE, MacBlockReset, MacCoexEvent, MacCoexPti, MacCoexPtiSource,
            MacColdStartConfig, MacDelayEntropy, MacPrepared, MacSlowClockCalibration,
            MacSlowClockCalibrationSource, MacTxPowerSource, initialize_wifi_mac,
        },
        registers::WifiRxDmaRegisters,
        tx_queue::{TxQueues, TxStopReset},
    },
    system::owner::{MacInterruptEnable, MacPowerInterruptRegisters, RadioAccess},
    types::{MacTxPowerEntry, MacTxPowerPair},
};
use oer_chips_esp32s31_ip_i2c_ana_mst_block::AnalogBus;
use oer_chips_esp32s31_platform_board as board;
use oer_chips_esp32s31_radio_phy::{
    ChannelRequest, NoopPhyObserver, PhyChannelWidth, PhyObserver, PhyTxTargetPowerProfile, Rf,
    TableFrequency,
    owner::{ChipPhy, PhyStateRight, Tracking, tracking_due},
    record::{PhyRecord, RxDcSearches, Transaction, Vertices, WaitSite},
    tracking::{Branch, TemperatureShift, TrackingDecision, TrackingInputs},
    wait::{Polled, Seen, WaitTally, Waited},
};
use oer_hil_services_radio_pair as service;
use oer_portable_clock::Clock as _;
use oer_portable_embassy_time::EmbassyClock;
use oer_portable_memory::Occupied;
use oer_portable_memory::arena::Brand;
use oer_protocols_ieee80211_wire::channel::{ChannelWidth, Ghz2_4Channel};
use oer_protocols_radio_regulatory::{Country, RegulatoryDomain};

/// Both boards' channel with `ht40`: 9 and 13, the primary 9.
#[cfg(feature = "ht40")]
pub(crate) const CHANNEL: Ghz2_4Channel = match Ghz2_4Channel::new(9, ChannelWidth::Mhz40Above) {
    Ok(channel) => channel,
    Err(_) => panic!("channel 9 with 13 above it is a 2.4-GHz channel"),
};
/// The stand's busy channel, 20 MHz.
#[cfg(not(feature = "ht40"))]
pub(crate) const CHANNEL: Ghz2_4Channel = match Ghz2_4Channel::new(13, ChannelWidth::Mhz20) {
    Ok(channel) => channel,
    Err(_) => panic!("channel 13 at 20 MHz is a 2.4-GHz channel"),
};
/// The stand channel's width, as the PHY and the MAC block's reset take it.
pub(crate) const WIDTH: PhyChannelWidth = phy_channel(CHANNEL).width;

/// The PHY's request for `channel`, as the vendor's Wi-Fi layer makes it:
/// the channel's centre frequency (the primary's at 20 MHz, 10 MHz toward
/// the secondary at 40) and its width. It cannot fail: every 2.4-GHz
/// channel's centre is a frequency of the PHY's table, which the const
/// check below proves for each.
///
/// SOURCE: pinned `libnet80211.a`, `chm_set_current_channel` (the PHY's
/// [`PhyChannelWidth`] cites it).
pub(crate) const fn phy_channel(channel: Ghz2_4Channel) -> ChannelRequest {
    ChannelRequest {
        frequency: TableFrequency::clamped(channel.center_frequency_mhz()),
        width: match channel.width() {
            ChannelWidth::Mhz20 => PhyChannelWidth::Mhz20,
            ChannelWidth::Mhz40Above => PhyChannelWidth::Mhz40SecondaryAbove,
            ChannelWidth::Mhz40Below => PhyChannelWidth::Mhz40SecondaryBelow,
        },
    }
}

// Every 2.4-GHz channel of the Wi-Fi table names a frequency of the PHY's
// table, unclamped: the two tables agree.
const _: () = {
    let mut rows = oer_protocols_ieee80211_wire::channel::Channel::ALL.as_slice();
    while let Some((row, rest)) = rows.split_first() {
        if let Some(channel) = row.ghz2_4_channel()
            && phy_channel(channel).frequency.mhz() != channel.center_frequency_mhz()
        {
            panic!("a 2.4-GHz channel's centre is outside the PHY's frequency table");
        }
        rows = rest;
    }
};

pub(crate) type Radio = RadioDomain;
/// The PHY's guard, over the session's parts.
pub(crate) type Phy<'p, 'a, 't> = oer_chips_esp32s31_radio_phy::Phy<'p, 'a, RadioTimer<'t>>;
/// The view of open RF, lent from the guard.
pub(crate) type RfOpen<'g, 'a, 't> = oer_chips_esp32s31_radio_phy::RfOpen<'g, 'a, RadioTimer<'t>>;
/// The PHY's one place in the session's frame.
pub(crate) type Place<'a, 't> = oer_chips_esp32s31_radio_phy::PhyPlace<'a, RadioTimer<'t>>;
/// The radio level's one timer: TIMG0 T0's deadline, read on the
/// application's clock.
pub(crate) type TaskTimer = oer_chips_family_platform_executor::LevelTimer<EmbassyClock>;
/// The executor's cooperative timer beside the settle counter at the adopted
/// CPU rate, counting its waits in the session's book: what the PHY's
/// operations take.
pub(crate) type RadioTimer<'t> = oer_chips_esp32s31_radio_phy::wait::PhyTimer<
    't,
    TaskTimer,
    oer_chips_esp32s31_hal::system::cycles::CycleCounter,
    &'t WaitBook,
>;

/// The session's waits and polls of readiness by kind: those since it was
/// last read, counted in place ([`crate::book::Book`]), and the last
/// registration's, kept for its request.
#[derive(Default)]
pub(crate) struct WaitBook {
    running: crate::book::Book,
    registration: core::cell::Cell<service::Waits>,
}

impl WaitBook {
    /// The waits since the last read, and an empty book.
    pub(crate) fn take(&self) -> service::Waits {
        self.running.take()
    }

    /// The waits since the last read are the registration's that just
    /// ended, whether it completed or failed.
    pub(crate) fn registered(&self) {
        self.registration.set(self.running.take());
    }

    /// The last registration's waits; none when no registration ran.
    pub(crate) fn registration(&self) -> service::Waits {
        self.registration.get()
    }
}

impl WaitTally for WaitBook {
    const COUNTS: bool = true;
    fn waited(&self, kind: Waited, asked_micros: u64, taken_micros: u64) {
        use crate::book::WaitKind;
        let kind = match kind {
            Waited::SettleSpun => WaitKind::SettleSpun,
            Waited::SettleTimed => WaitKind::SettleTimed,
            Waited::Completion => WaitKind::Completion,
        };
        self.running
            .waited(kind, saturated(asked_micros), saturated(taken_micros));
    }
    fn polled(&self, kind: Polled, reads: u32, ready: Seen, taken_micros: u64) {
        use crate::book::PollKind;
        let kind = match kind {
            Polled::DcIqReadiness => PollKind::DcIqReadiness,
            Polled::ToneSarReady => PollKind::ToneSarReady,
            Polled::PwdetReady => PollKind::PwdetReady,
            Polled::TxDcReady => PollKind::TxDcReady,
            Polled::FrequencyReady => PollKind::FrequencyReady,
            Polled::RfpllLock => PollKind::RfpllLock,
            Polled::BusCommand => PollKind::BusCommand,
            Polled::PbusForceTest => PollKind::PbusForceTest,
            Polled::SdmStable => PollKind::SdmStable,
            Polled::ChargePumpLock => PollKind::ChargePumpLock,
        };
        let seen = match ready {
            Seen::Ready => crate::book::Seen::Ready,
            Seen::NotReady => crate::book::Seen::NotReady,
        };
        self.running
            .polled(kind, reads, seen, saturated(taken_micros));
    }
}

/// The DAC the first temperature read of an operation found on the bus:
/// the first a tracking pass or a channel selection reports. The probe
/// reads it after the registration and after each wake.
#[derive(Default)]
pub(crate) struct FirstDac(core::cell::Cell<Option<u8>>);

impl FirstDac {
    /// The DAC the first read found, if a read ran.
    pub(crate) fn get(&self) -> Option<u8> {
        self.0.get()
    }

    fn seen(&self, found: u8) {
        if self.0.get().is_none() {
            self.0.set(Some(found));
        }
    }
}

impl PhyObserver for &FirstDac {
    fn temperature_completed(
        &mut self,
        outcome: oer_chips_esp32s31_radio_phy::PhyTemperatureOutcome,
    ) {
        self.seen(outcome.found_dac);
    }
}

/// The PHY's record as the service reports it.
pub(crate) fn phy_record_of(record: &PhyRecord) -> service::PhyRecord {
    service::PhyRecord {
        count: record.count(),
        last: record.last().map(|last| service::ExhaustedWait {
            site: site_of(last.site),
            transaction: match last.transaction {
                Transaction::Pbus(_) => service::Transaction::Pbus,
                Transaction::AnalogBus(_) => service::Transaction::AnalogBus,
                Transaction::MasterReset(_) => service::Transaction::MasterReset,
                Transaction::RfpllLock => service::Transaction::RfpllLock,
                Transaction::FrequencyReady => service::Transaction::FrequencyReady,
                Transaction::SdmStable => service::Transaction::SdmStable,
                Transaction::ChargePumpLock => service::Transaction::ChargePumpLock,
                Transaction::TemperatureDac(_) => service::Transaction::TemperatureDac,
                Transaction::EstimatorReady => service::Transaction::EstimatorReady,
                Transaction::SarReady => service::Transaction::SarReady,
                Transaction::TxDcReady => service::Transaction::TxDcReady,
                Transaction::MacIdle => service::Transaction::MacIdle,
                Transaction::DeadlineRefused => service::Transaction::DeadlineRefused,
            },
        }),
    }
}

/// The PHY record's searches as the service reports them.
pub(crate) fn searches_of(record: &PhyRecord) -> service::Searches {
    service::Searches::Read {
        vertices: match record.vertices() {
            Vertices::Found => service::Vertices::Found,
            Vertices::Missed { last, count } => service::Vertices::Missed {
                last: service::MissedVertex {
                    row: last.row,
                    component: last.component,
                    fits: last.fits,
                    code: last.code,
                },
                count: count.get(),
            },
        },
        rx_dc: match record.rx_dc() {
            RxDcSearches::Converged => service::RxDcSearches::Converged,
            RxDcSearches::Limited { last, count } => service::RxDcSearches::Limited {
                last: service::RxDcQuality {
                    shared_baseband: mask(last.shared_baseband()),
                    wifi_baseband: mask(last.wifi_baseband()),
                    wifi_fine: mask(last.wifi_fine()),
                },
                count: count.get(),
            },
        },
    }
}

/// A bank's searches as the link carries them: bit `i` set where search
/// `i` converged. Each bank has at most 16 searches, so the mask's width
/// is the result's, checked where it is built.
fn mask<
    M: From<u8> + core::ops::BitOr<Output = M> + core::ops::Shl<usize, Output = M>,
    const N: usize,
>(
    converged: [bool; N],
) -> M {
    const {
        if N > 8 * core::mem::size_of::<M>() {
            panic!("a bank's searches fit its mask");
        }
    }
    converged
        .into_iter()
        .enumerate()
        .fold(M::from(0), |mask, (index, converged)| {
            mask | (M::from(u8::from(converged)) << index)
        })
}

/// A wait's site as the service names it.
const fn site_of(site: WaitSite) -> service::WaitSite {
    use service::WaitSite as S;
    match site {
        WaitSite::WakePbusClear => S::WakePbusClear,
        WaitSite::TrackingPbusClear => S::TrackingPbusClear,
        WaitSite::ColdPbusClear => S::ColdPbusClear,
        WaitSite::ColdForceTest => S::ColdForceTest,
        WaitSite::RxGain => S::RxGain,
        WaitSite::RxSaturation => S::RxSaturation,
        WaitSite::RxIqGain => S::RxIqGain,
        WaitSite::RxIqInit => S::RxIqInit,
        WaitSite::RxDcOffset => S::RxDcOffset,
        WaitSite::TxCapEnvironment => S::TxCapEnvironment,
        WaitSite::TxPowerEnvironment => S::TxPowerEnvironment,
        WaitSite::TxIqEnvironment => S::TxIqEnvironment,
        WaitSite::BluetoothTxPowerEnvironment => S::BluetoothTxPowerEnvironment,
        WaitSite::TxDcOffset => S::TxDcOffset,
        WaitSite::TxDcPowerDetector => S::TxDcPowerDetector,
        WaitSite::TxDcPowerDetectorSearch => S::TxDcPowerDetectorSearch,
        WaitSite::TxIq => S::TxIq,
        WaitSite::TxPowerDetector => S::TxPowerDetector,
        WaitSite::TxCap => S::TxCap,
        WaitSite::TxPower => S::TxPower,
        WaitSite::BluetoothTxPower => S::BluetoothTxPower,
        WaitSite::BluetoothTxPowerControl => S::BluetoothTxPowerControl,
        WaitSite::RxGainField => S::RxGainField,
        WaitSite::TrackingField => S::TrackingField,
        WaitSite::TxCapField => S::TxCapField,
        WaitSite::TxPowerField => S::TxPowerField,
        WaitSite::BluetoothTxCapField => S::BluetoothTxCapField,
        WaitSite::BluetoothTxPowerField => S::BluetoothTxPowerField,
        WaitSite::TxIqField => S::TxIqField,
        WaitSite::ChannelFrequencyInit => S::ChannelFrequencyInit,
        WaitSite::CrystalDutyFrequency => S::CrystalDutyFrequency,
        WaitSite::CrystalDuty => S::CrystalDuty,
        WaitSite::BluetoothTxGainFrequency => S::BluetoothTxGainFrequency,
        WaitSite::RxIqInitFrequency => S::RxIqInitFrequency,
        WaitSite::TxIqInitFrequency => S::TxIqInitFrequency,
        WaitSite::RxGainFrequency => S::RxGainFrequency,
        WaitSite::TxCapFrequency => S::TxCapFrequency,
        WaitSite::TxPowerFrequency => S::TxPowerFrequency,
        WaitSite::BasebandDcode => S::BasebandDcode,
        WaitSite::TrackingDcode => S::TrackingDcode,
        WaitSite::WakeClockGenerator => S::WakeClockGenerator,
        WaitSite::WakeFrequencyI2c => S::WakeFrequencyI2c,
        WaitSite::ColdOpenI2c => S::ColdOpenI2c,
        WaitSite::WakeOpenI2c => S::WakeOpenI2c,
        WaitSite::ColdI2cConfiguration => S::ColdI2cConfiguration,
        WaitSite::WakeI2cConfiguration => S::WakeI2cConfiguration,
        WaitSite::WakeI2cStageTwo => S::WakeI2cStageTwo,
        WaitSite::WakeMasterReset => S::WakeMasterReset,
        WaitSite::WakeTxCap => S::WakeTxCap,
        WaitSite::ColdRcCalibration => S::ColdRcCalibration,
        WaitSite::ColdChargePump => S::ColdChargePump,
        WaitSite::BasebandTemperatureFirst => S::BasebandTemperatureFirst,
        WaitSite::BasebandTemperatureSecond => S::BasebandTemperatureSecond,
        WaitSite::RegistrationTemperature => S::RegistrationTemperature,
        WaitSite::ChannelTemperature => S::ChannelTemperature,
        WaitSite::ChannelFrequency => S::ChannelFrequency,
        WaitSite::ChannelTxCap => S::ChannelTxCap,
        WaitSite::TrackingTemperature => S::TrackingTemperature,
        WaitSite::TxIqTemperature => S::TxIqTemperature,
        WaitSite::CloseTemperature => S::CloseTemperature,
        WaitSite::CloseI2c => S::CloseI2c,
        WaitSite::TrackingRfpll => S::TrackingRfpll,
        WaitSite::WakeFrequencyReady => S::WakeFrequencyReady,
        WaitSite::ChannelMacIdle => S::ChannelMacIdle,
        WaitSite::BluetoothTxDcOffset => S::BluetoothTxDcOffset,
        WaitSite::BluetoothTxDcPowerDetector => S::BluetoothTxDcPowerDetector,
        WaitSite::BluetoothTxDcPowerDetectorSearch => S::BluetoothTxDcPowerDetectorSearch,
        WaitSite::BluetoothTxPowerConversion => S::BluetoothTxPowerConversion,
        WaitSite::RxIqLoopback => S::RxIqLoopback,
        WaitSite::BluetoothTxPowerFrequency => S::BluetoothTxPowerFrequency,
        WaitSite::RegistrationMasterReset => S::RegistrationMasterReset,
        WaitSite::RegistrationFinalI2c => S::RegistrationFinalI2c,
    }
}

/// `micros` as a counter's `u32`, saturating.
pub(crate) fn saturated(micros: u64) -> u32 {
    u32::try_from(micros).unwrap_or(u32::MAX)
}

/// A failure: its phase and its index.
pub(crate) type Failure = (u32, u32);

/// The phases a failure names.
pub(crate) mod phase {
    pub const REGISTER: u32 = 1;
    pub const MAINTAIN: u32 = 6;
    pub const CHANNEL: u32 = 8;
    pub const MAC_COLD: u32 = 10;
    pub const RING: u32 = 11;
    pub const RECEIVE: u32 = 12;
    pub const CEILING: u32 = 19;
}

/// What the session is given at boot.
pub(crate) struct SessionParts {
    /// The radio's root, which the session splits in its own frame.
    pub(crate) radio: oer_chips_esp32s31_hal::system::root::RadioHardware,
    pub(crate) mac_irq: MacInterruptEnable,
    pub(crate) power_irq: MacPowerInterruptRegisters,
    pub(crate) seed: u32,
    pub(crate) station: [u8; 6],
    pub(crate) ap: [u8; 6],
    /// The settle counter at the adopted CPU rate.
    pub(crate) cycles: oer_chips_esp32s31_hal::system::cycles::CycleCounter,
}

/// The platform values the MAC cold start reads.
///
/// SOURCE: `oer-chips-esp32s31-radio-client` `wifi::MacColdSources` and
/// `MAC_COEX_EVENTS` (the four events in `MacColdCoexPti::query` order), at
/// the tag `legacy-wifi-2026-11-20`.
pub(crate) struct Sources {
    pti: [MacCoexPti; 4],
    pub(crate) tx_power: PhyTxTargetPowerProfile,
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

impl MacTxPowerSource for Sources {
    fn mac_tx_power_pair(&mut self, entry: MacTxPowerEntry) -> MacTxPowerPair {
        // The MAC's per-rate table is built once, at the MAC's cold start,
        // before any channel is tuned, and no image tunes channel 14 with
        // its option on: no channel's cap applies. A caller that switches to
        // channel 14 with the option on rebuilds the table with the PHY's
        // `channel_power_cap`, as the vendor's `ieee80211_update_channel`
        // calls `hal_init_tx_pwr` after each switch.
        let pair = self.tx_power.pair(
            entry,
            oer_chips_esp32s31_radio_phy::PhyChannelPowerCap::None,
        );
        MacTxPowerPair {
            primary: pair.primary,
            alternate: pair.alternate,
        }
    }
}

/// Await `$future` pinned in place, polled by [`poll_apart`] in a frame of
/// its own: inlined into one poll, its temporaries would lie beside the
/// PHY's deepest calls on the radio executor's interrupt stack.
macro_rules! apart {
    ($future:expr) => {{
        let mut future = core::pin::pin!($future);
        core::future::poll_fn(|context| $crate::radio::poll_apart(future.as_mut(), context)).await
    }};
}
pub(crate) use apart;

/// Poll `future` in this function's frame, never inlined into its caller's.
#[inline(never)]
pub(crate) fn poll_apart<F: core::future::Future>(
    future: core::pin::Pin<&mut F>,
    context: &mut core::task::Context<'_>,
) -> core::task::Poll<F::Output> {
    future.poll(context)
}

/// A future, pinned where its caller made it, driven to its end in this
/// frame: its output and the polls it took.
pub(crate) async fn counted<F: core::future::Future>(
    mut future: core::pin::Pin<&mut F>,
) -> (F::Output, u32) {
    let mut polls = 0u32;
    let output = core::future::poll_fn(|context| {
        polls = polls.saturating_add(1);
        poll_apart(future.as_mut(), context)
    })
    .await;
    (output, polls)
}

/// The view of open RF, or `failure` when an operation before left RF in
/// another state.
pub(crate) fn rf_open<'g, 'a, 't>(
    phy: &'g mut Phy<'_, 'a, 't>,
    failure: Failure,
) -> Result<RfOpen<'g, 'a, 't>, Failure> {
    match phy.rf() {
        Rf::Open(open) => Ok(open),
        Rf::Closed(_) | Rf::Out => Err(failure),
    }
}

/// The PHY's registration, borrowing the session's PHY place: the PHY's
/// guard, RF open.
pub(crate) async fn register<'p, 'a, 't>(
    place: &'p mut Place<'a, 't>,
    sensor: &PoweredTemperature<'_>,
) -> Result<(Phy<'p, 'a, 't>, u32), Failure> {
    let registration = core::pin::pin!(oer_chips_esp32s31_radio_phy::register(
        place,
        sensor,
        NoopPhyObserver,
    ));
    let (registered, polls) = counted(registration).await;
    let phy = registered.map_err(|_| (phase::REGISTER, 0))?;
    Ok((phy, polls))
}

/// The PHY's tracking pass, when one is due, its temperature read's DAC
/// told to `dac`.
pub(crate) fn track_if_due(
    phy: &mut Phy<'_, '_, '_>,
    sensor: &PoweredTemperature<'_>,
    timer: &RadioTimer<'_>,
    dac: &FirstDac,
) -> Result<Option<service::TrackingPass>, Failure> {
    if let Tracking::NotBefore(_) = tracking_due(phy.state(), timer.now()) {
        return Ok(None);
    }
    track(phy, sensor, timer, dac, Policy::Vendor).map(Some)
}

/// The probes' tracking policy: the application's, which the PHY does not
/// hold (tasks/682). The vendor's numbers, as policy values: a branch runs
/// when the temperature has moved from its reference by at least its
/// threshold.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Policy {
    /// The vendor's thresholds for every branch.
    Vendor,
    /// The vendor's for the RFPLL and the TX power, and the calibration's
    /// two branches run whatever the temperature (the vendor's debug
    /// policy's threshold of zero).
    CalibrationForced,
}

/// The RFPLL's threshold. SOURCE: libphy `phy_rfpll_cap_track_new`'s
/// default, 15 sensor units.
const RFPLL_THRESHOLD: TemperatureShift = TemperatureShift::from_sensor_units(15);

/// The TX power's threshold, on the bounded temperature's shift from its
/// last tracking. SOURCE: libphy `phy_txpwr_cal_track_new`'s relaxed
/// threshold, selected by `phy_param[0x1ab]` = 1 of the initial data
/// (oer-notes `research/671-registration-path-table-2026-12-13.md` §3).
const TX_POWER_THRESHOLD: TemperatureShift = TemperatureShift::from_sensor_units(10);

/// The calibration's threshold. SOURCE: libphy `phy_cal_param_track`'s
/// default, 30 sensor units.
const CALIBRATION_THRESHOLD: TemperatureShift = TemperatureShift::from_sensor_units(30);

impl Policy {
    /// The decision on `inputs`.
    fn decide(self, inputs: &TrackingInputs) -> TrackingDecision {
        let at = |shift: TemperatureShift, threshold: TemperatureShift| {
            if shift >= threshold {
                Branch::Run
            } else {
                Branch::Keep
            }
        };
        let calibration = |shift| match self {
            Self::Vendor => at(shift, CALIBRATION_THRESHOLD),
            Self::CalibrationForced => Branch::Run,
        };
        TrackingDecision {
            rfpll: at(inputs.rfpll, RFPLL_THRESHOLD),
            tx_power: at(inputs.tx_power, TX_POWER_THRESHOLD),
            common: calibration(inputs.common),
            transmit: calibration(inputs.transmit),
        }
    }
}

/// The PHY's tracking pass, observed by `observer`: the temperature
/// measured, `policy`'s decision on it, the pass that executes it; the
/// pass as the PHY answered it with the temperature it left in the state.
pub(crate) fn track(
    phy: &mut Phy<'_, '_, '_>,
    sensor: &PoweredTemperature<'_>,
    timer: &RadioTimer<'_>,
    mut observer: impl PhyObserver,
    policy: Policy,
) -> Result<service::TrackingPass, Failure> {
    let mut open = rf_open(phy, (phase::MAINTAIN, 1))?;
    let measured = open
        .measure_temperature(sensor, &mut observer)
        .map_err(|_| (phase::MAINTAIN, 2))?;
    let inputs = open.state().tracking_inputs(&measured, timer.now());
    let decided = measured.decide(policy.decide(&inputs));
    let (open, outcome) = open
        .track(sensor, observer, decided)
        .map_err(|_| (phase::MAINTAIN, 0))?;
    use oer_chips_esp32s31_radio_phy::tracking::{Commit, Updated};
    let child = |updated: Updated| match updated {
        Updated::Updated => service::Child::Updated,
        Updated::Unchanged => service::Child::Unchanged,
    };
    let branch = |committed: Commit| match committed {
        Commit::Committed => service::Branch::Committed,
        Commit::NotRun => service::Branch::NotRun,
    };
    let pass = service::TrackingPass {
        temperature: open.state().temperature_observation().value,
        rfpll: child(outcome.rfpll_corrected),
        wifi_i2c: child(outcome.wifi_i2c_changed),
        tx_power: if outcome.tx_power.wifi {
            service::Child::Updated
        } else {
            service::Child::Unchanged
        },
        calibration_common: branch(outcome.calibration.common),
        calibration_transmit: branch(outcome.calibration.transmit),
    };
    Ok(pass)
}

/// The channel's selection, by its primary number (20 MHz), over the
/// registers the guard's domain and Wi-Fi's client lend, its temperature
/// read's DAC told to `dac`: the selection's time in microseconds.
fn tune(
    phy: &mut Phy<'_, '_, '_>,
    clocked: &mut WifiClocked,
    sensor: &PoweredTemperature<'_>,
    platform: &mut (),
    channel: Ghz2_4Channel,
    timer: &RadioTimer<'_>,
    dac: &FirstDac,
) -> Result<u32, Failure> {
    let mut observer = dac;
    let began = timer.now();
    let _tuned = rf_open(phy, (phase::CHANNEL, 0))?
        .select_channel(
            clocked,
            sensor,
            platform,
            phy_channel(channel),
            &mut observer,
        )
        .map_err(|_| (phase::CHANNEL, 1))?;
    Ok(micros_between(began, timer.now()))
}

/// What stays held for the run beside the radio: coexistence, and the
/// power and clock words right after Wi-Fi's power-up and clocks.
pub(crate) struct Held {
    pub(crate) coex: Option<
        oer_chips_esp32s31_hal::radio::domain::Coexisting<
            oer_chips_esp32s31_hal::radio::domain::WifiMember,
        >,
    >,
    pub(crate) powered: crate::pair::PowerReadings,
}

impl Held {
    /// Nothing held yet: the place a bring-up writes into.
    pub(crate) const fn new() -> Self {
        Self {
            coex: None,
            powered: crate::pair::PowerReadings::new(),
        }
    }
}

/// Wi-Fi brought up to its first reset (S0 to S3): the clocked client with
/// the first reset's proof, the walker's registers by value, the cold
/// start's sources, the channel tuned, the registered PHY with RF open.
pub(crate) struct Brought<'p, 'a, 't> {
    /// The PHY's guard, RF open.
    pub(crate) phy: Phy<'p, 'a, 't>,
    /// The polls the registration's future took.
    pub(crate) register_polls: u32,
    /// The registration's time, in microseconds.
    pub(crate) register_micros: u32,
    /// The bring-up's channel selection, in microseconds.
    pub(crate) channel_micros: u32,
    /// The DAC the first temperature read after the registration found.
    pub(crate) temperature_dac: Option<u8>,
    pub(crate) clocked: WifiClocked,
    pub(crate) first: MacFirstReset,
    pub(crate) walker: WifiRxDmaRegisters,
    pub(crate) sources: Sources,
    pub(crate) mac: MacColdStartConfig,
    pub(crate) channel: Ghz2_4Channel,
    pub(crate) mac_irq: MacInterruptEnable,
    pub(crate) power_irq: MacPowerInterruptRegisters,
    pub(crate) station: [u8; 6],
}

/// The split radio and the PHY's right: the parts the session's frame keeps
/// while RF's guard borrows them.
pub(crate) struct Placed<'p> {
    /// The radio domain, in the session's place.
    pub(crate) radio: Occupied<'p, Radio>,
    /// The PHY's right.
    pub(crate) right: PhyStateRight<ChipPhy>,
    /// The analog bus, lent to a registration for its life.
    pub(crate) bus: AnalogBus,
    /// The temperature sensor's device, powered before a registration and
    /// lent powered to the PHY's operations.
    pub(crate) sensor: TemperatureDevice,
    /// What the bring-up takes beside them.
    pub(crate) rest: Rest,
}

/// The session's parts the bring-up takes beside the radio and the PHY.
pub(crate) struct Rest {
    pub(crate) wifi: oer_chips_esp32s31_hal::system::root::WifiPartition,
    pub(crate) coex: oer_chips_esp32s31_hal::radio::domain::CoexAbsent<
        oer_chips_esp32s31_hal::radio::domain::WifiMember,
    >,
    pub(crate) mac_irq: MacInterruptEnable,
    pub(crate) power_irq: MacPowerInterruptRegisters,
    pub(crate) seed: u32,
    pub(crate) station: [u8; 6],
    pub(crate) ap: [u8; 6],
}

/// Split the radio into `radio_memory`. No register is written.
pub(crate) fn place(parts: SessionParts, radio_memory: &mut MaybeUninit<Radio>) -> Placed<'_> {
    let SessionParts {
        radio,
        mac_irq,
        power_irq,
        seed,
        station,
        ap,
        cycles: _,
    } = parts;
    let (radio, partitions) = radio.split(radio_memory);
    let oer_chips_esp32s31_hal::system::root::ProtocolPartitions {
        wifi,
        wifi_coex: coex,
        phy: right,
        analog: bus,
        sensor,
    } = partitions;
    Placed {
        radio,
        right,
        bus,
        sensor,
        rest: Rest {
            wifi,
            coex,
            mac_irq,
            power_irq,
            seed,
            station,
            ap,
        },
    }
}

/// What a bring-up shows its observer, in the bring-up's order: the PHY at
/// rest just before its registration, with its right; RF open right after
/// the registration; RF open after the channel, where the observer may run
/// a pass of the PHY of its own before the bring-up goes on. A closed set:
/// each probe passes its own type.
pub(crate) trait BringUpObserver {
    /// The PHY at rest, its registration next.
    fn before_registration(&mut self, place: &mut Place<'_, '_>);
    /// RF open, the registration (its cold calibration included) just done:
    /// the failure of what the observer read.
    fn registered(&mut self, phy: &mut Phy<'_, '_, '_>) -> Result<(), Failure>;
    /// RF open, the channel just selected: the failure of what the observer
    /// ran.
    async fn tuned(
        &mut self,
        phy: &mut Phy<'_, '_, '_>,
        sensor: &PoweredTemperature<'_>,
        timer: &RadioTimer<'_>,
    ) -> Result<(), Failure>;
}

/// The observer that observes nothing and runs nothing.
#[derive(Default)]
pub(crate) struct Unobserved;

impl BringUpObserver for Unobserved {
    fn before_registration(&mut self, _place: &mut Place<'_, '_>) {}

    fn registered(&mut self, _phy: &mut Phy<'_, '_, '_>) -> Result<(), Failure> {
        Ok(())
    }

    async fn tuned(
        &mut self,
        _phy: &mut Phy<'_, '_, '_>,
        _sensor: &PoweredTemperature<'_>,
        _timer: &RadioTimer<'_>,
    ) -> Result<(), Failure> {
        Ok(())
    }
}

/// Bring Wi-Fi up in the radio system's order: the PHY's registration over
/// the session's parts, coexistence, power (and the first reset's proof),
/// the tracking due, RX enable and the channel; `observer` shown each step
/// its trait names.
pub(crate) async fn bring_up<'p, 'a, 't, O: BringUpObserver>(
    timer: &RadioTimer<'t>,
    place: &'p mut Place<'a, 't>,
    sensor: &PoweredTemperature<'_>,
    rest: Rest,
    platform: &mut (),
    observer: &mut O,
    held: &mut Held,
) -> Result<Brought<'p, 'a, 't>, Failure> {
    let Rest {
        wifi,
        coex,
        mac_irq,
        power_irq,
        seed,
        station,
        ap,
    } = rest;
    let _before = timer.tally().take();
    observer.before_registration(place);
    let began = timer.now();
    let registered = register(place, sensor).await;
    let register_micros = micros_between(began, timer.now());
    // The registration's waits are kept whether it completed or failed.
    timer.tally().registered();
    let (mut phy, register_polls) = registered?;
    observer.registered(&mut phy)?;
    let coexisting = phy.radio().enter_coex(coex);
    let (cold, walker) = WifiCold::from_partition(wifi);
    let powered = cold.power_up(phy.radio());
    let (mut clocked, first) = powered.enable_clocks(phy.radio());
    // Written where they are held for the run, not carried back by value
    // (tasks/676).
    {
        let radio = phy.radio();
        let observed = radio.observe_power();
        let platform = radio.observe_platform_clocks(&observed.1);
        crate::pair::power_words_into(
            &mut held.powered,
            observed,
            sensor.observe_power_word(),
            platform,
        );
    }
    held.coex = Some(coexisting);
    let dac = FirstDac::default();
    let _pass = track_if_due(&mut phy, sensor, timer, &dac)?;
    let channel = CHANNEL;
    let channel_micros = tune(
        &mut phy,
        &mut clocked,
        sensor,
        platform,
        channel,
        timer,
        &dac,
    )?;
    apart!(observer.tuned(&mut phy, sensor, timer))?;
    let ceiling = Country::new(*b"DE")
        .ok()
        .and_then(RegulatoryDomain::of)
        .and_then(|domain| {
            domain
                .permit(oer_protocols_ieee80211_contracts_port::RegulatedChannel::from(channel))
                .ok()
        })
        .map(|permitted| {
            permitted.tx_ceiling(board::wifi_power_limits(
                i32::from(PhyTxTargetPowerProfile::PRODUCTION.highest_quarter_dbm()) * 25,
                Some(1000),
            ))
        })
        .ok_or((phase::CEILING, 0))?;
    // The probe's own targets (`crate::transmit_targets`), under the ceiling.
    let tx_power = crate::transmit_targets().with_maximum_quarter_dbm(ceiling.quarter_dbm());
    let events = [
        MacCoexEvent::Event1,
        MacCoexEvent::Event3,
        MacCoexEvent::Event10,
        MacCoexEvent::Event15,
    ];
    let sources = Sources {
        pti: events.map(|event| MacCoexPti::from(phy.radio().coex_pti(event.coex_event()))),
        tx_power,
        delay_random: seed,
    };
    let mac = MacColdStartConfig {
        handshake_deadline: MAC_COLD_HANDSHAKE_DEADLINE,
        station_address: station,
        access_point_address: ap,
    };
    Ok(Brought {
        phy,
        register_polls,
        register_micros,
        channel_micros,
        temperature_dac: dac.get(),
        clocked,
        first,
        walker,
        sources,
        mac,
        channel,
        mac_irq,
        power_irq,
        station,
    })
}

/// The cold preparation (S5) with the walker's registers lent, then the
/// channel (S6), its temperature read's DAC told to `dac`: the
/// preparation's proof, which the core's opening takes, and the channel's
/// time in microseconds. A failed preparation gives none.
#[expect(
    clippy::too_many_arguments,
    reason = "each is one owner the preparation borrows"
)]
pub(crate) async fn prepare(
    clocked: &mut WifiClocked,
    phy: &mut Phy<'_, '_, '_>,
    walker: &mut WifiRxDmaRegisters,
    sources: &mut Sources,
    reset: MacBlockReset,
    mac: MacColdStartConfig,
    channel: Ghz2_4Channel,
    timer: &RadioTimer<'_>,
    sensor: &PoweredTemperature<'_>,
    platform: &mut (),
    dac: &FirstDac,
) -> Result<(MacPrepared, u32), Failure> {
    let (_outcome, prepared) = {
        let mut hal = clocked.cold_mac_hal(walker);
        initialize_wifi_mac(reset, sources, &mut hal, timer, mac)
            .await
            .map_err(|_| (phase::MAC_COLD, 0))?
    };
    let channel_micros = tune(phy, clocked, sensor, platform, channel, timer, dac)?;
    Ok((prepared, channel_micros))
}

/// The microseconds from `began` to `ended`, saturated.
pub(crate) fn micros_between(
    began: oer_portable_time::Instant,
    ended: oer_portable_time::Instant,
) -> u32 {
    u32::try_from(ended.saturating_duration_since(began).as_micros()).unwrap_or(u32::MAX)
}

/// The station's receive policy under which a frame addressed to the
/// station is taken and acknowledged whatever its BSSID: the HAL's scan
/// transition with the broadcast BSSID.
fn station_policy(access: &mut RadioAccess) {
    let broadcast = [0xff; 6];
    access
        .wifi_mac_hal()
        .configure_station_receive_policy(broadcast);
    access
        .wifi_mac_hal()
        .configure_station_scan_policy(broadcast);
}

/// The power bank's epoch as the port's start opens it: masked, cleared,
/// the station TBTT enabled. No line of either image routes the power
/// source. The MAC bank's mask is its enable word's holder's: the
/// receiver's port publishes it after its keeper's start, the sender
/// around its start.
fn open_epoch(power_irq: &mut MacPowerInterruptRegisters) {
    power_irq.mask_all_power_interrupts();
    power_irq.clear_all_power_interrupts();
    power_irq.enable_station_tbtt_interrupt();
}

/// The receive ring's start over a prepared MAC (S7 to S10): the core
/// opened by the preparation's proof, the cold publication, the open
/// receive and the epoch, the walker, the MAC's receive. The ring is sized
/// for units of `LONGEST` bytes.
pub(crate) fn begin<'p, B, const BYTES: usize, const N: usize, const LONGEST: usize>(
    access: &mut RadioAccess,
    power_irq: &mut MacPowerInterruptRegisters,
    prepared: MacPrepared,
    place: &'p mut MaybeUninit<RxRing<B, BYTES, N, WifiRxDmaRegisters>>,
    parts: RxRingParts<B, BYTES, N, WifiRxDmaRegisters>,
) -> (
    Occupied<'p, RxRing<B, BYTES, N, WifiRxDmaRegisters>>,
    WalkerEnabled,
    TxQueues,
)
where
    B: Brand<Window = DmaWindow>,
{
    let (core, queues) = access.wifi_mac_hal().open_core(prepared);
    let (mut ring, start) = RxRing::publish_cold::<LONGEST>(place, parts, core);
    access.wifi_mac_hal().configure_open_promiscuous_receive();
    station_policy(access);
    open_epoch(power_irq);
    let enabled = ring.enable_walker(start);
    access.wifi_mac_hal().start_receive(&enabled);
    (ring, enabled, queues)
}

/// What a stop gives back: the reset's proof, which the next cold
/// preparation takes, the reset's transmit part, the ring's parts and its
/// empty place.
pub(crate) type Stopped<'p, B, const BYTES: usize, const N: usize> = (
    MacBlockReset,
    TxStopReset,
    RxRingParts<B, BYTES, N, WifiRxDmaRegisters>,
    &'p mut MaybeUninit<RxRing<B, BYTES, N, WifiRxDmaRegisters>>,
);

/// The stop in its order (T1 to T4): the MAC bank masked, the walker's
/// edge, then [`stop_after_edge`].
pub(crate) fn stop<'p, B, const BYTES: usize, const N: usize>(
    radio: &mut Radio,
    access: &mut RadioAccess,
    mac_irq: &mut MacInterruptEnable,
    clocks_on: &WifiClocksOn,
    mut ring: Occupied<'p, RxRing<B, BYTES, N, WifiRxDmaRegisters>>,
    enabled: WalkerEnabled,
    cycles: oer_chips_esp32s31_hal::system::cycles::CycleCounter,
) -> Stopped<'p, B, BYTES, N>
where
    B: Brand<Window = DmaWindow>,
{
    mac_irq.mask_all_mac_interrupts();
    let edge = ring.stop_walker(enabled);
    stop_after_edge(radio, access, clocks_on, ring, edge, cycles)
}

/// The stop after the walker's edge (T2 to T4): the stop request and its
/// hold, the reset after a stop, the release. The reset's proof the next
/// cold preparation takes, the reset's transmit part for the transmit
/// half's retirement, every handle back, and the empty place.
pub(crate) fn stop_after_edge<'p, B, const BYTES: usize, const N: usize>(
    radio: &mut Radio,
    access: &mut RadioAccess,
    clocks_on: &WifiClocksOn,
    ring: Occupied<'p, RxRing<B, BYTES, N, WifiRxDmaRegisters>>,
    edge: WalkerEdge,
    cycles: oer_chips_esp32s31_hal::system::cycles::CycleCounter,
) -> Stopped<'p, B, BYTES, N>
where
    B: Brand<Window = DmaWindow>,
{
    let requested = access.wifi_mac_hal().request_stop(edge, &cycles);
    let (reset, stopped) = radio.reset_stopped_wifi_mac_block(clocks_on, requested, WIDTH);
    let (parts, place) = RxRing::release(ring, stopped.receive);
    (reset, stopped.transmit, parts, place)
}

/// The radio's private hand-over between its owner, a task of the
/// application's level, and the radio level's task: `portable/memory`'s
/// exchange, one command in work at a time and its one result. The radio's
/// end is notified by a pend of its level task's line (`N`, the image's
/// `LevelNotify`), the owner's end by ordinary wakers. The composition
/// splits it once: the owner holds [`Commands`], the radio level's task
/// [`Work`], and nothing else names them.
pub(crate) type Handover<Q, A, N> =
    oer_portable_memory::Exchange<Q, A, N, oer_portable_memory::AtomicWaker>;
/// The owner's end of the hand-over.
pub(crate) type Commands<Q, A, N> =
    oer_portable_memory::Asking<'static, Q, A, N, oer_portable_memory::AtomicWaker>;
/// The radio level's end of the hand-over.
pub(crate) type Work<Q, A, N> =
    oer_portable_memory::Answering<'static, Q, A, N, oer_portable_memory::AtomicWaker>;
/// The permit of one command's result.
pub(crate) type Done<'a, A> = oer_portable_memory::Reply<'a, A, oer_portable_memory::AtomicWaker>;

/// The hand-over over the radio level's two notifies: requests arrived and
/// room for an answer, both its line's pend.
pub(crate) const fn handover<Q, A, N: oer_portable_memory::QueueNotify>(
    requests_arrive: N,
    answer_room: N,
) -> Handover<Q, A, N> {
    oer_portable_memory::Exchange::with_notifies(
        requests_arrive,
        answer_room,
        oer_portable_memory::AtomicWaker::new(),
        oer_portable_memory::AtomicWaker::new(),
    )
}

/// The owner's part of a restart, after the radio level's task answered
/// the end: the end taken, a late pend of the still enabled line, the
/// retirement, the control's pend while the line is disabled when asked,
/// the second start with what the end gave back, and the task's polls
/// counted after a settle of a millisecond each.
pub(crate) async fn restart<H, S: 'static, K>(
    line: &mut oer_chips_family_platform_executor::LevelLine<H, K>,
    hart: &oer_portable_riscv::OnHart<0>,
    pend: impl Fn(&oer_portable_riscv::OnHart<0>),
    polls: &core::sync::atomic::AtomicU32,
    disabled: service::DisabledPend,
) -> service::LevelRestarted
where
    H: oer_chips_family_platform_executor::level::LevelHost<Start = S, Output = S>,
    K: oer_chips_family_platform_interrupt_table::TaskLineControl<0>,
{
    use core::sync::atomic::Ordering::Relaxed;
    let (ended, start) = line.ended().await;
    let before = polls.load(Relaxed);
    // The line is still enabled: the entry finds the place ended.
    pend(hart);
    settle().await;
    let late_polls = polls.load(Relaxed).wrapping_sub(before);
    let resting = line.retire(ended, hart);
    if let service::DisabledPend::With = disabled {
        pend(hart);
        settle().await;
    }
    let before = polls.load(Relaxed);
    line.start(resting, start, hart);
    settle().await;
    service::LevelRestarted::Restarted {
        late_polls,
        start_polls: polls.load(Relaxed).wrapping_sub(before),
    }
}

/// A millisecond on the application's clock.
async fn settle() {
    use oer_portable_clock::Timer as _;
    if let Some(at) = EmbassyClock
        .now()
        .checked_add(oer_portable_time::Duration::from_millis(1))
    {
        EmbassyClock.wait_until(at).await;
    }
}
