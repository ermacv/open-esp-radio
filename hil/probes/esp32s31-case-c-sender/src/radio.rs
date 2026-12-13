//! The radio held by the probe: Wi-Fi brought up by the public operations of
//! the PHY crate and the HAL in the radio system's order (README, "The
//! order"), and the receive ring's start and stop by the path table of
//! `tasks/277` (the cold preparation, the channel, the core, the publication,
//! the walker; the walker's edge, the stop request, the reset after a stop,
//! the release). Shared by the case C sender and the receive ring's probe
//! (`esp32s31-rx-ring`), which includes this file.

use core::mem::MaybeUninit;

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
    },
    system::owner::{MacInterruptEnable, MacPowerInterruptRegisters, RadioAccess},
    types::MacTxPowerPair,
};
use oer_chips_esp32s31_platform_board as board;
use oer_chips_esp32s31_radio_phy::{
    ChannelRequest, NoopPhyTargetObserver, PhyChannelWidth, PhyState, PhyTargetObserver,
    PhyTemperatureOutcome, PhyTxTargetPowerProfile, RomShortDelay, TableFrequency, enable_wifi_rx,
    executor::wait::{Polled, WaitTally, Waited},
    owner::{ChipPhy, PhyStateRight, Tracking, tracking_due},
    record::{PhyRecord, Transaction, WaitSite},
};
use oer_hil_services_radio_pair as service;
use oer_portable_clock::Clock as _;
use oer_portable_embassy_time::EmbassyClock;
use oer_portable_memory::Occupied;
use oer_portable_memory::arena::Brand;
use oer_protocols_ieee80211_wire::channel::{ChannelWidth, Ghz2_4Channel};
use oer_protocols_radio_regulatory::{Country, RegulatoryDomain};

/// TRIAL (tasks/674): the channel a build is for, `OER_TRIAL_CHANNEL`:
/// `9+` primary 9 with the secondary above, `13-` primary 13 with the
/// secondary below, else the stand's 13 at 20 MHz.
const fn trial_channel() -> (u8, ChannelWidth) {
    match option_env!("OER_TRIAL_CHANNEL") {
        Some(name) => match name.as_bytes() {
            b"9+" => (9, ChannelWidth::Mhz40Above),
            b"13-" => (13, ChannelWidth::Mhz40Below),
            _ => (13, ChannelWidth::Mhz20),
        },
        None => (13, ChannelWidth::Mhz20),
    }
}

/// The stand's busy channel, 20 MHz (TRIAL tasks/674: or a 40 MHz one).
pub(crate) const CHANNEL: Ghz2_4Channel = {
    let (primary, width) = trial_channel();
    match Ghz2_4Channel::new(primary, width) {
        Ok(channel) => channel,
        Err(_) => panic!("the trial's channel is a 2.4-GHz channel"),
    }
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
        if let Some(channel) = row.ghz2_4_channel() {
            if phy_channel(channel).frequency.mhz() != channel.center_frequency_mhz() {
                panic!("a 2.4-GHz channel's centre is outside the PHY's frequency table");
            }
        }
        rows = rest;
    }
};

pub(crate) type Radio = RadioDomain;
/// The guard that RF is open, over the session's parts.
pub(crate) type RfOpen<'a, 't> =
    oer_chips_esp32s31_radio_phy::RfOpen<'a, CooperativeTimer<'t>, RomShortDelay>;
/// The radio level's one timer: TIMG0 T0's deadline, read on the
/// application's clock.
pub(crate) type TaskTimer = oer_chips_family_platform_executor::LevelTimer<EmbassyClock>;
/// The executor's cooperative timer beside the settle counter at the adopted
/// CPU rate, counting its waits in the session's book: what the PHY's
/// operations take.
pub(crate) type CooperativeTimer<'t> = oer_chips_esp32s31_radio_phy::executor::wait::PhyTimer<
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
    // TRIAL (tasks/648): counting as the build asks (`OER_TRIAL_COUNTS`).
    const COUNTS: bool = option_env!("OER_TRIAL_COUNTS").is_some();
    fn waited(&self, kind: Waited, asked_micros: u64, taken_micros: u64) {
        use crate::book::WaitKind;
        let kind = match kind {
            Waited::SettleSpun => WaitKind::SettleSpun,
            Waited::SettleTimed => WaitKind::SettleTimed,
            Waited::Completion => WaitKind::Completion,
            Waited::BusBusy => WaitKind::BusBusy,
            Waited::Yield => WaitKind::Yield,
        };
        self.running
            .waited(kind, saturated(asked_micros), saturated(taken_micros));
    }
    fn polled(&self, kind: Polled, reads: u32, ready: bool, taken_micros: u64) {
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
        let seen = if ready {
            crate::book::Seen::Ready
        } else {
            crate::book::Seen::NotReady
        };
        self.running
            .polled(kind, reads, seen, saturated(taken_micros));
    }
    fn scan(&self, event: oer_chips_esp32s31_radio_phy::executor::wait::ScanEvent) {
        scan_journal::push(event);
    }
}

/// TRIAL (tasks/648): the scans' points of the last pass that asked for
/// them, two words a point, in order.
pub(crate) mod scan_journal {
    use core::cell::Cell;
    use oer_chips_esp32s31_radio_phy::executor::wait::ScanEvent;

    const WORDS: usize = 6144;

    pub(crate) struct Journal {
        words: [Cell<u32>; WORDS],
        length: Cell<usize>,
        dropped: Cell<u32>,
        on: Cell<bool>,
    }
    // SAFETY: trial; only the radio's task touches it.
    #[expect(unsafe_code, reason = "tasks/648 trial")]
    unsafe impl Sync for Journal {}
    static JOURNAL: Journal = Journal {
        words: [const { Cell::new(0) }; WORDS],
        length: Cell::new(0),
        dropped: Cell::new(0),
        on: Cell::new(false),
    };

    /// Begin a pass's journal, empty, recording when `on`.
    pub(crate) fn begin(on: bool) {
        JOURNAL.length.set(0);
        JOURNAL.dropped.set(0);
        JOURNAL.on.set(on);
    }

    /// TRIAL (tasks/674): the noise floor's raw code (`wifi_bb+0x08c`,
    /// `NOISE_FLOOR_MEASUREMENT`, bits 11:0), read once, into the journal
    /// at `place`.
    #[expect(unsafe_code, reason = "tasks/674 trial")]
    pub(crate) fn noise(place: u8) {
        // SAFETY: trial, not for a PR: one volatile read of a measurement
        // word of the Wi-Fi baseband, clocked while RF is open.
        let word = unsafe { core::ptr::read_volatile(0x2010_708c as *const u32) };
        push(ScanEvent::Noise {
            place,
            code: (word & 0xfff) as u16,
        });
    }

    /// TRIAL (tasks/674): the board's microseconds, the clock both the
    /// journal's times and [`oer_hil_services_radio_pair::Clocked`] read.
    pub(crate) fn micros() -> u64 {
        oer_portable_embassy_time::now_micros()
    }

    /// TRIAL (tasks/674): a pulse's turn, on (1) or off (0), at the board's
    /// microseconds (kind 11).
    pub(crate) fn turn(on: bool) {
        if JOURNAL.on.get() {
            write(11 | u32::from(on) << 8, micros() as u32);
        }
    }

    /// Stop recording.
    pub(crate) fn end() {
        JOURNAL.on.set(false);
    }

    fn clamp(value: i32) -> u32 {
        u32::from(value.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16 as u16)
    }

    fn write(first: u32, second: u32) {
        let at = JOURNAL.length.get();
        match (JOURNAL.words.get(at), JOURNAL.words.get(at.wrapping_add(1))) {
            (Some(a), Some(b)) => {
                a.set(first);
                b.set(second);
                JOURNAL.length.set(at.wrapping_add(2));
            }
            _ => JOURNAL.dropped.set(JOURNAL.dropped.get().saturating_add(1)),
        }
    }

    pub(crate) fn push(event: ScanEvent) {
        if !JOURNAL.on.get() {
            return;
        }
        match event {
            ScanEvent::TxRow { row, gain } => write(1 | u32::from(row) << 8, u32::from(gain)),
            ScanEvent::TxPoint {
                component,
                direction,
                code,
                sar,
            } => write(
                2 | u32::from(component) << 8 | u32::from(direction) << 16,
                u32::from(code) | u32::from(sar) << 16,
            ),
            ScanEvent::RxSearch { bank, index, radio } => write(
                3 | u32::from(bank) << 8 | u32::from(index) << 16 | u32::from(radio) << 24,
                0,
            ),
            ScanEvent::RxCodes { i, q } => write(4, u32::from(i) | u32::from(q) << 16),
            ScanEvent::RxAttempt {
                i,
                q,
                power,
                cycles,
                samples,
                activity,
            } => {
                write(5 | clamp(power) << 16, clamp(i) | clamp(q) << 16);
                // TRIAL (tasks/674): the attempt's time, reads and activity.
                write(7 | u32::from(activity) << 16, cycles);
                write(9, samples);
                // TRIAL (tasks/674): the attempt's end on the board's clock.
                write(10, micros() as u32);
            }
            ScanEvent::Noise { place, code } => {
                write(8 | u32::from(place) << 8, u32::from(code));
            }
            ScanEvent::RxEnd { converged, i, q } => write(
                6 | u32::from(converged) << 8,
                u32::from(i) | u32::from(q) << 16,
            ),
        }
    }

    pub(crate) fn page(page: u16) -> oer_hil_services_radio_pair::DcPaged {
        use oer_hil_services_radio_pair::{DC_PAGE_WORDS, DcPaged, Refusal};
        let length = JOURNAL.length.get();
        let pages = length.div_ceil(DC_PAGE_WORDS).max(1);
        let start = usize::from(page).saturating_mul(DC_PAGE_WORDS);
        if usize::from(page) >= pages {
            return DcPaged::Refused(Refusal::NoSuchPage);
        }
        DcPaged::Page {
            page,
            pages: u16::try_from(pages).unwrap_or(u16::MAX),
            dropped: JOURNAL.dropped.get(),
            words: JOURNAL
                .words
                .get(start..length)
                .unwrap_or_default()
                .iter()
                .take(DC_PAGE_WORDS)
                .map(Cell::get)
                .collect(),
        }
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

impl PhyTargetObserver for &FirstDac {
    fn temperature_completed(&mut self, outcome: PhyTemperatureOutcome) {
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
                Transaction::RfpllLock => service::Transaction::RfpllLock,
                Transaction::FrequencyReady => service::Transaction::FrequencyReady,
                Transaction::SdmStable => service::Transaction::SdmStable,
                Transaction::ChargePumpLock => service::Transaction::ChargePumpLock,
                Transaction::TemperatureDac(_) => service::Transaction::TemperatureDac,
                Transaction::EstimatorReady => service::Transaction::EstimatorReady,
                Transaction::SarReady => service::Transaction::SarReady,
                Transaction::TxDcReady => service::Transaction::TxDcReady,
            },
        }),
    }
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
        WaitSite::TxCalibrationEnvironment => S::TxCalibrationEnvironment,
        WaitSite::TxDcOffset => S::TxDcOffset,
        WaitSite::TxDcPowerDetector => S::TxDcPowerDetector,
        WaitSite::TxDcPowerDetectorSearch => S::TxDcPowerDetectorSearch,
        WaitSite::TxIq => S::TxIq,
        WaitSite::TxPowerDetector => S::TxPowerDetector,
        WaitSite::TxCap => S::TxCap,
        WaitSite::TxPower => S::TxPower,
        WaitSite::BluetoothTxPower => S::BluetoothTxPower,
        WaitSite::RxGainField => S::RxGainField,
        WaitSite::TrackingField => S::TrackingField,
        WaitSite::TxCalibrationField => S::TxCalibrationField,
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
        WaitSite::TrackingRfpll => S::TrackingRfpll,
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
    fn mac_tx_power_pair(&mut self, rate: u8) -> MacTxPowerPair {
        // The MAC's per-rate table is built once, at the MAC's cold start,
        // before any channel is tuned, and no image tunes channel 14 with
        // its option on: no channel's cap applies. A caller that switches to
        // channel 14 with the option on rebuilds the table with the PHY's
        // `channel_power_cap`, as the vendor's `ieee80211_update_channel`
        // calls `hal_init_tx_pwr` after each switch.
        let pair = self
            .tx_power
            .pair(rate, oer_chips_esp32s31_radio_phy::PhyChannelPowerCap::None);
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

/// The PHY's registration, borrowing the session's radio, right and state
/// memory: the guard that RF is open.
pub(crate) async fn register<'a, 't>(
    timer: &'a CooperativeTimer<'t>,
    radio: &'a mut Radio,
    right: &'a mut PhyStateRight<ChipPhy>,
    memory: &'a mut MaybeUninit<PhyState>,
    platform: &mut (),
) -> Result<(RfOpen<'a, 't>, u32), Failure> {
    let registration = core::pin::pin!(oer_chips_esp32s31_radio_phy::register::<
        _,
        RomShortDelay,
        _,
        _,
    >(
        timer,
        radio,
        right,
        memory,
        platform,
        NoopPhyTargetObserver,
    ));
    let (registered, polls) = counted(registration).await;
    let registered = registered.map_err(|_| (phase::REGISTER, 0))?;
    Ok((registered.open, polls))
}

/// The PHY's tracking pass, when one is due, its temperature read's DAC
/// told to `dac`.
pub(crate) fn track_if_due<'a, 't>(
    open: RfOpen<'a, 't>,
    timer: &CooperativeTimer<'_>,
    dac: &FirstDac,
) -> Result<(RfOpen<'a, 't>, Option<service::TrackingPass>), Failure> {
    if let Tracking::NotBefore(_) = tracking_due(open.state(), timer.now()) {
        return Ok((open, None));
    }
    track(open, dac).map(|(open, pass)| (open, Some(pass)))
}

/// The PHY's tracking pass, observed by `observer`: RF's proof, and the
/// pass as the PHY answered it with the temperature it left in the state.
pub(crate) fn track<'a, 't>(
    open: RfOpen<'a, 't>,
    observer: impl PhyTargetObserver,
) -> Result<(RfOpen<'a, 't>, service::TrackingPass), Failure> {
    let (open, outcome) =
        oer_chips_esp32s31_radio_phy::track(open, observer).map_err(|_| (phase::MAINTAIN, 0))?;
    let child = |updated: bool| {
        if updated {
            service::Child::Updated
        } else {
            service::Child::Unchanged
        }
    };
    let branch = |committed: bool| {
        if committed {
            service::Branch::Committed
        } else {
            service::Branch::NotRun
        }
    };
    let pass = service::TrackingPass {
        temperature: open.state().temperature_observation().value,
        rfpll: child(outcome.rfpll_corrected),
        wifi_i2c: child(outcome.wifi_i2c_changed),
        tx_power: child(outcome.tx_power.wifi),
        calibration_common: branch(outcome.calibration.common),
        calibration_transmit: branch(outcome.calibration.transmit),
    };
    Ok((open, pass))
}

/// The channel's selection, by its primary number (20 MHz), over the
/// registers the guard's domain and Wi-Fi's client lend, its temperature
/// read's DAC told to `dac`: RF's proof and the selection's time in
/// microseconds.
async fn tune<'a, 't>(
    open: RfOpen<'a, 't>,
    clocked: &mut WifiClocked,
    platform: &mut (),
    channel: Ghz2_4Channel,
    timer: &CooperativeTimer<'_>,
    dac: &FirstDac,
) -> Result<(RfOpen<'a, 't>, u32), Failure> {
    let mut observer = dac;
    let began = timer.now();
    let open = apart!(oer_chips_esp32s31_radio_phy::select_channel(
        open,
        clocked,
        platform,
        phy_channel(channel),
        &mut observer,
    ))
    .map_err(|_| (phase::CHANNEL, 1))?;
    Ok((open, micros_between(began, timer.now())))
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

/// Wi-Fi brought up to its first reset (S0 to S3): the clocked client with
/// the first reset's proof, the walker's registers by value, the cold
/// start's sources, the channel tuned, the registered PHY with RF open.
pub(crate) struct Brought<'a, 't> {
    /// RF open: the guard over the session's radio, right and state.
    pub(crate) open: RfOpen<'a, 't>,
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
    pub(crate) held: Held,
}

/// The split radio and the PHY's right: the parts the session's frame keeps
/// while RF's guard borrows them.
pub(crate) struct Placed<'p> {
    /// The radio domain, in the session's place.
    pub(crate) radio: Occupied<'p, Radio>,
    /// The PHY's right.
    pub(crate) right: PhyStateRight<ChipPhy>,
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
    } = partitions;
    Placed {
        radio,
        right,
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
    fn before_registration(&mut self, radio: &mut Radio, right: &mut PhyStateRight<ChipPhy>);
    /// RF open, the registration (its cold calibration included) just done.
    fn registered(&mut self, open: &mut RfOpen<'_, '_>);
    /// RF open, the channel just selected: RF's guard again, or the failure
    /// of what the observer ran.
    async fn tuned<'a, 't>(
        &mut self,
        open: RfOpen<'a, 't>,
        timer: &CooperativeTimer<'_>,
    ) -> Result<RfOpen<'a, 't>, Failure>;
}

/// The observer that observes nothing and runs nothing.
#[derive(Default)]
pub(crate) struct Unobserved;

impl BringUpObserver for Unobserved {
    fn before_registration(&mut self, _radio: &mut Radio, _right: &mut PhyStateRight<ChipPhy>) {}

    fn registered(&mut self, _open: &mut RfOpen<'_, '_>) {}

    async fn tuned<'a, 't>(
        &mut self,
        open: RfOpen<'a, 't>,
        _timer: &CooperativeTimer<'_>,
    ) -> Result<RfOpen<'a, 't>, Failure> {
        Ok(open)
    }
}

/// Bring Wi-Fi up in the radio system's order: the PHY's registration over
/// the session's parts, coexistence, power (and the first reset's proof),
/// the tracking due, RX enable and the channel; `observer` shown each step
/// its trait names.
pub(crate) async fn bring_up<'a, 't, O: BringUpObserver>(
    timer: &'a CooperativeTimer<'t>,
    radio: &'a mut Radio,
    right: &'a mut PhyStateRight<ChipPhy>,
    memory: &'a mut MaybeUninit<PhyState>,
    rest: Rest,
    platform: &mut (),
    observer: &mut O,
) -> Result<Brought<'a, 't>, Failure> {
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
    observer.before_registration(radio, right);
    let began = timer.now();
    let registered = register(timer, radio, right, memory, platform).await;
    let register_micros = micros_between(began, timer.now());
    // The registration's waits are kept whether it completed or failed.
    timer.tally().registered();
    let (mut open, register_polls) = registered?;
    observer.registered(&mut open);
    let coexisting = open.radio().enter_coex(coex);
    let (cold, walker) = WifiCold::from_partition(wifi);
    let powered = cold.power_up(open.radio());
    let (mut clocked, first) = powered.enable_clocks(open.radio());
    let powered = {
        let radio = open.radio();
        let observed = radio.observe_power();
        let platform = radio.observe_platform_clocks(&observed.1);
        crate::pair::power_words(observed, platform)
    };
    let dac = FirstDac::default();
    let (mut open, _pass) = track_if_due(open, timer, &dac)?;
    enable_wifi_rx(&mut open);
    let channel = CHANNEL;
    let (open, channel_micros) = apart!(tune(open, &mut clocked, platform, channel, timer, &dac))?;
    let mut open = apart!(observer.tuned(open, timer))?;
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
        pti: events.map(|event| MacCoexPti::from(open.radio().coex_pti(event.coex_event()))),
        tx_power,
        delay_random: seed,
    };
    let mac = MacColdStartConfig {
        handshake_deadline: MAC_COLD_HANDSHAKE_DEADLINE,
        station_address: station,
        access_point_address: ap,
    };
    Ok(Brought {
        open,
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
        held: Held {
            coex: Some(coexisting),
            powered,
        },
    })
}

/// The cold preparation (S5) with the walker's registers lent, then the
/// channel (S6), its temperature read's DAC told to `dac`: the
/// preparation's proof, which the core's opening takes, and the channel's
/// time in microseconds. A failed preparation gives none, and RF's proof
/// does not come back.
#[expect(
    clippy::too_many_arguments,
    reason = "each is one owner the preparation borrows"
)]
pub(crate) async fn prepare<'a, 't>(
    clocked: &mut WifiClocked,
    open: RfOpen<'a, 't>,
    walker: &mut WifiRxDmaRegisters,
    sources: &mut Sources,
    reset: MacBlockReset,
    mac: MacColdStartConfig,
    channel: Ghz2_4Channel,
    timer: &CooperativeTimer<'_>,
    platform: &mut (),
    dac: &FirstDac,
) -> Result<(MacPrepared, RfOpen<'a, 't>, u32), Failure> {
    let (_outcome, prepared) = {
        let mut hal = clocked.cold_mac_hal(walker);
        initialize_wifi_mac(reset, sources, &mut hal, timer, mac)
            .await
            .map_err(|_| (phase::MAC_COLD, 0))?
    };
    let (open, channel_micros) = apart!(tune(open, clocked, platform, channel, timer, dac))?;
    Ok((prepared, open, channel_micros))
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
)
where
    B: Brand<Window = DmaWindow>,
{
    let core = access.wifi_mac_hal().open_core(prepared);
    let (mut ring, start) = RxRing::publish_cold::<LONGEST>(place, parts, core);
    access.wifi_mac_hal().configure_open_promiscuous_receive();
    station_policy(access);
    open_epoch(power_irq);
    let enabled = ring.enable_walker(start);
    access.wifi_mac_hal().start_receive(&enabled);
    (ring, enabled)
}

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
) -> (
    MacBlockReset,
    RxRingParts<B, BYTES, N, WifiRxDmaRegisters>,
    &'p mut MaybeUninit<RxRing<B, BYTES, N, WifiRxDmaRegisters>>,
)
where
    B: Brand<Window = DmaWindow>,
{
    mac_irq.mask_all_mac_interrupts();
    let edge = ring.stop_walker(enabled);
    stop_after_edge(radio, access, clocks_on, ring, edge, cycles)
}

/// The stop after the walker's edge (T2 to T4): the stop request and its
/// hold, the reset after a stop, the release. The reset's proof the next
/// cold preparation takes, every handle back, and the empty place.
pub(crate) fn stop_after_edge<'p, B, const BYTES: usize, const N: usize>(
    radio: &mut Radio,
    access: &mut RadioAccess,
    clocks_on: &WifiClocksOn,
    ring: Occupied<'p, RxRing<B, BYTES, N, WifiRxDmaRegisters>>,
    edge: WalkerEdge,
    cycles: oer_chips_esp32s31_hal::system::cycles::CycleCounter,
) -> (
    MacBlockReset,
    RxRingParts<B, BYTES, N, WifiRxDmaRegisters>,
    &'p mut MaybeUninit<RxRing<B, BYTES, N, WifiRxDmaRegisters>>,
)
where
    B: Brand<Window = DmaWindow>,
{
    let requested = access.wifi_mac_hal().request_stop(edge, &cycles);
    let (reset, stopped) = radio.reset_stopped_wifi_mac_block(clocks_on, requested, WIDTH);
    let (parts, place) = RxRing::release(ring, stopped);
    (reset, parts, place)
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
