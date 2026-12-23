//! The radio of the two probes, on two levels: the PHY and Wi-Fi's level are the
//! radio's session's, a task of the application's level; the MAC, the receive
//! ring and the transmit half are the port's, the radio level's task. The port
//! asks the session through the link's questions ([`Questions`]). Here lie the
//! split of the radio between the two, the port's start (the cold preparation,
//! the channel, the core, the publication, the walker) and its stop (the walker's
//! edge, the MAC's halt, its block's reset, the release). Shared by the case C
//! sender and the receive ring's probe (`esp32s31-rx-ring`), which includes this
//! file.

use core::mem::MaybeUninit;

use oer_hil_services_radio_pair as service;
use oer_portable_memory_dma::arena::Brand;
use oer_portable_memory_hand_over::QueueNotify;
use oer_portable_memory_placement::Occupied;
use oer_portable_time_contracts_clock::Clock as _;
use oer_portable_time_embassy::EmbassyClock;
use oer_protocols_ieee80211_wire::channel::{ChannelWidth, Ghz2_4Channel};
use oer_protocols_radio_regulatory::{Country, RegulatoryDomain};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::link::{
    Lent, NeedsMac, NoRadio, PortLink, Reset, SessionAsks, StopNeeded, TuneFailed, Tuned,
};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::{Masked, run::PowerEvents};
use oer_soc_espressif_esp32s31_drivers_radio_phy::{
    PhyTxTargetPowerProfile,
    owner::{ChipPhy, PhyStateRight},
};
use oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::TemperatureDevice;
use oer_soc_espressif_esp32s31_hal::{
    layouts::DmaWindow,
    radio::domain::RadioDomain,
    radio::ieee80211::{
        client::{HaltedMac, MacAtRest, OpenMac, PreparedMac, ResetMac, WifiOff},
        dma::receive::{RxRing, RxRingParts, WalkerEdge, WalkerEnabled, measure_words},
        init::{
            MAC_COLD_HANDSHAKE_DEADLINE, MacCoexEvent, MacCoexPti, MacCoexPtiSource,
            MacColdStartConfig, MacDelayEntropy, MacSlowClockCalibration,
            MacSlowClockCalibrationSource, MacTxPowerSource,
        },
        registers::{Chip, WifiRxDmaRegisters},
        tx_queue::TxQueues,
    },
    system::owner::{MacInterruptEnable, MacPowerInterruptRegisters, RadioAccess},
    types::{MacTxPowerEntry, MacTxPowerPair},
};
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::AnalogBus;
use oer_soc_espressif_esp32s31_platform_board as board;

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
pub(crate) type Radio = RadioDomain;
/// The radio level's one timer: TIMG0 T0's deadline, read on the
/// application's clock.
pub(crate) type TaskTimer = oer_soc_espressif_family_platform_executor::LevelTimer<EmbassyClock>;
/// The level's timer beside the settle counter at the adopted CPU
/// rate: what the MAC's cold preparation takes.
pub(crate) type RadioTimer<'t> = oer_soc_espressif_esp32s31_drivers_radio_phy::wait::PhyTimer<
    't,
    TaskTimer,
    oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter,
>;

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
    /// The session's wake of RF.
    pub const WAKE: u32 = 14;
    pub const CEILING: u32 = 19;
}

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
    /// Wi-Fi, off.
    pub(crate) wifi: WifiOff,
    /// The settle counter at the adopted CPU rate.
    pub(crate) cycles: oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter,
}

/// What the port owns of the radio while its MAC is the session's.
pub struct PortParts {
    /// The receive walker's registers.
    pub(crate) walker: WifiRxDmaRegisters,
    /// The MAC bank's enable word.
    pub(crate) mac_irq: MacInterruptEnable,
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

/// The radio's place, for the image's life.
static RADIO_PLACE: static_cell::StaticCell<MaybeUninit<Radio>> = static_cell::StaticCell::new();

/// Split the radio between its two tasks, once an image; `None` the second
/// time. No register is written.
pub(crate) fn split(
    radio: oer_soc_espressif_esp32s31_hal::system::root::RadioHardware,
    mac_irq: MacInterruptEnable,
    power_irq: MacPowerInterruptRegisters,
    identity: Identity,
    cycles: oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter,
) -> Option<(SessionParts, PortParts)> {
    let (radio, partitions) = radio.split(RADIO_PLACE.try_init(MaybeUninit::uninit())?);
    let oer_soc_espressif_esp32s31_hal::system::root::ProtocolPartitions {
        wifi,
        phy: right,
        analog: bus,
        sensor,
    } = partitions;
    let (wifi, walker) = WifiOff::from_partition(wifi);
    Some((
        SessionParts {
            radio,
            right,
            bus,
            sensor,
            wifi,
            cycles,
        },
        PortParts {
            walker,
            mac_irq,
            power_irq,
            identity,
            cycles,
        },
    ))
}

/// The platform values the MAC cold start reads.
///
/// SOURCE: `oer-soc-espressif-esp32s31-drivers-radio-client` `wifi::MacColdSources` and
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
            oer_soc_espressif_esp32s31_drivers_radio_phy::PhyChannelPowerCap::None,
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

/// What each cold start of the MAC takes.
pub(crate) struct Cold {
    pub(crate) sources: Sources,
    pub(crate) mac: MacColdStartConfig,
}

impl Cold {
    /// The inputs of every cold start: data alone, no register is touched. The
    /// failure of a channel no domain permits.
    pub(crate) fn of(identity: Identity) -> Result<Self, Failure> {
        let ceiling = Country::new(*b"DE")
            .ok()
            .and_then(RegulatoryDomain::of)
            .and_then(|domain| {
                domain
                    .permit(
                        oer_protocols_ieee80211_contracts_lower_mac::RegulatedChannel::from(
                            CHANNEL,
                        ),
                    )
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
            pti: events.map(|event| {
                MacCoexPti::from(
                    oer_soc_espressif_esp32s31_hal::radio::coex::CoexPtiTable::VENDOR
                        .pti(event.coex_event()),
                )
            }),
            tx_power,
            delay_random: identity.seed,
        };
        let mac = MacColdStartConfig {
            handshake_deadline: MAC_COLD_HANDSHAKE_DEADLINE,
            station_address: identity.station,
            access_point_address: identity.ap,
        };
        Ok(Self { sources, mac })
    }
}

/// The addresses and the entropy of the session, its data for its life.
#[derive(Clone, Copy)]
pub(crate) struct Identity {
    pub(crate) seed: u32,
    pub(crate) station: [u8; 6],
    pub(crate) ap: [u8; 6],
}

/// The port's questions of the session, in their task's place.
pub(crate) struct Questions<N: 'static> {
    pub(crate) mac: Question<NeedsMac, Lent, N>,
    pub(crate) channel: Question<Ghz2_4Channel, Tuned, N>,
    pub(crate) reset: Question<HaltedMac, Reset, N>,
    pub(crate) home: Question<MacAtRest, (), N>,
    pub(crate) stop: StopNeeded,
}

type Question<Q, A, N> =
    oer_hil_agent::line::Line<'static, Q, A, oer_portable_memory_hand_over::AtomicWaker, N>;

/// How long a start waited for the session, in microseconds.
#[derive(Clone, Copy)]
pub(crate) struct StartWaits {
    /// From the question for the MAC to the MAC.
    pub(crate) lent: u32,
    /// From the question for the channel to its answer.
    pub(crate) channel: u32,
}

impl<N: QueueNotify> Questions<N> {
    pub(crate) const fn new(link: PortLink<N>) -> Self {
        use oer_hil_agent::line::Line;
        let PortLink {
            mac,
            channel,
            reset,
            home,
            stop,
        } = link;
        Self {
            mac: Line::new(mac),
            channel: Line::new(channel),
            reset: Line::new(reset),
            home: Line::new(home),
            stop,
        }
    }

    /// The port's start up to its core's opening: the MAC asked for, `seen` as
    /// it was lent, its cold preparation (S5) with the walker's registers lent,
    /// then the channel (S6). A failure gave the MAC back at rest: nothing of
    /// it was started.
    pub(crate) async fn start(
        &mut self,
        walker: &mut WifiRxDmaRegisters,
        cold: &mut Cold,
        timer: &RadioTimer<'_>,
        seen: impl FnOnce(&ResetMac),
    ) -> Result<(PreparedMac, StartWaits), Failure> {
        self.stop.begin();
        let began = timer.now();
        let mac = self
            .mac
            .call(NeedsMac)
            .await
            .map_err(|failed| match failed {
                NoRadio::Registration => (phase::REGISTER, 0),
                NoRadio::Wake => (phase::WAKE, 0),
                NoRadio::Tracking => (phase::MAINTAIN, 0),
            })?;
        let lent = micros_between(began, timer.now());
        seen(&mac);
        let prepared = match mac
            .prepare(walker, &mut cold.sources, timer, cold.mac)
            .await
        {
            Ok((prepared, _outcome)) => prepared,
            Err((mac, _error)) => {
                self.home.call(mac).await;
                return Err((phase::MAC_COLD, 0));
            }
        };
        let began = timer.now();
        if let Err(TuneFailed) = self.channel.call(CHANNEL).await {
            self.home.call(prepared.into()).await;
            return Err((phase::CHANNEL, 1));
        }
        let channel = micros_between(began, timer.now());
        Ok((prepared, StartWaits { lent, channel }))
    }

    /// Until the session needs a stop.
    pub(crate) async fn stop_needed(&mut self) {
        // The session pends this task's line at its raise, so its poll comes.
        core::future::poll_fn(|_| match self.stop.take() {
            Some(SessionAsks::Stop) => core::task::Poll::Ready(()),
            None => core::task::Poll::Pending,
        })
        .await;
    }
}

/// The microseconds from `began` to `ended`, saturated.
pub(crate) fn micros_between(
    began: oer_portable_time_values::Instant,
    ended: oer_portable_time_values::Instant,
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

/// The MAC's run of either image: the port's, its power bank open while it
/// lives. No line of either image routes the power source.
pub(crate) type MacRun<'e, Q = TxQueues> =
    oer_soc_espressif_esp32s31_drivers_radio_ieee80211::run::MacRun<
        'e,
        MacPowerInterruptRegisters,
        Chip,
        Q,
    >;

/// The power bank, masked.
pub(crate) type PowerMasked<'e> = Masked<'e, MacPowerInterruptRegisters>;

/// A run begun: the MAC's run, the ring in its place and its walker's start.
pub(crate) type Begun<'p, 'e, B, const BYTES: usize, const N: usize, Q> = (
    MacRun<'e, Q>,
    Occupied<'p, RxRing<B, BYTES, N, WifiRxDmaRegisters>>,
    WalkerEnabled,
);

/// The receive ring's start over a prepared MAC (S7 to S10): the core
/// opened, `sending` what the image makes of the open MAC's right to its queues,
/// the cold publication, the open receive, the power bank with the station's
/// TBTT, the walker, the MAC's receive. The ring is sized for units of `LONGEST` bytes. The MAC bank's
/// mask is its enable word's holder's: the receiver's port publishes it after
/// its keeper's start, the sender around its start.
pub(crate) fn begin<'p, 'e, B, const BYTES: usize, const N: usize, const LONGEST: usize, Q>(
    prepared: PreparedMac,
    sending: impl FnOnce(OpenMac) -> OpenMac<Chip, Q>,
    power: PowerMasked<'e>,
    place: &'p mut MaybeUninit<RxRing<B, BYTES, N, WifiRxDmaRegisters>>,
    parts: RxRingParts<B, BYTES, N, WifiRxDmaRegisters>,
) -> Begun<'p, 'e, B, BYTES, N, Q>
where
    B: Brand<Window = DmaWindow>,
{
    let mut open = sending(prepared.open());
    let (mut ring, start) = RxRing::publish_cold::<LONGEST, _>(place, parts, &mut open);
    open.wifi_mac_hal().configure_open_promiscuous_receive();
    station_policy(open.access());
    let power = power.publish(PowerEvents::StationTbtt);
    let enabled = ring.enable_walker(start);
    let run = MacRun::start(open, power, &enabled);
    (run, ring, enabled)
}

/// What a stop gives back.
pub(crate) struct Stopped<'p, 'e, B: Brand<Window = DmaWindow>, const BYTES: usize, const N: usize>
{
    /// MEASURE.
    pub(crate) residue: oer_hil_services_radio_pair::Residue,
    /// The MAC at its reset: the transmit half's retirement borrows it, then
    /// the next cold preparation takes it, or it goes back at rest.
    pub(crate) mac: ResetMac,
    /// The ring's parts, every handle back.
    pub(crate) parts: RxRingParts<B, BYTES, N, WifiRxDmaRegisters>,
    /// The ring's place, empty.
    pub(crate) place: &'p mut MaybeUninit<RxRing<B, BYTES, N, WifiRxDmaRegisters>>,
    /// The power bank, masked.
    pub(crate) power: PowerMasked<'e>,
}

/// The stop after the MAC bank's mask and the walker's edge: the run's halt, the
/// reset of its block, asked of the session, over which the ring is released.
/// The MAC stays the port's, reset, until it is sent home.
pub(crate) async fn stop_after_edge<
    'p,
    'e,
    B,
    N: QueueNotify,
    const BYTES: usize,
    const R: usize,
    Q,
>(
    questions: &mut Questions<N>,
    run: MacRun<'e, Q>,
    bank: &Masked<'_, MacInterruptEnable>,
    ring: Occupied<'p, RxRing<B, BYTES, R, WifiRxDmaRegisters>>,
    edge: WalkerEdge,
    cycles: oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter,
) -> Stopped<'p, 'e, B, BYTES, R>
where
    B: Brand<Window = DmaWindow>,
{
    use oer_portable_time_contracts_settle::SettleCounter as _;
    let mut ring = ring;
    let (halted, power) = run.halt(bank, edge, &cycles);
    ring.measure_fill();
    let before = ring.measure_changed();
    let mac = questions.reset.call(halted).await;
    let words = measure_words();
    let wait = |millis: u32| {
        let began = cycles.sample();
        while cycles.sample().wrapping_sub(began) < millis.wrapping_mul(320_000) {}
    };
    let at_once = ring.measure_changed();
    wait(1);
    let soon = ring.measure_changed();
    wait(19);
    let late = ring.measure_changed();
    let later = measure_words();
    ring.measure_spoil();
    let [_, spoiled] = ring.measure_changed();
    let (parts, place) = RxRing::release(ring, &mac);
    let [released, ..] = measure_words();
    let changed = [before, at_once, soon, late];
    Stopped {
        residue: oer_hil_services_radio_pair::Residue {
            stops: 1,
            unlike: 0,
            words,
            later,
            released,
            spoiled,
            descriptors: changed.map(|[descriptors, _]| descriptors),
            buffers: changed.map(|[_, buffers]| buffers),
        },
        mac,
        parts,
        place,
        power,
    }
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
/// The radio level's end while it owes one command's result: answering gives
/// the end back.
pub(crate) type Done<'e, Q, A, N> = oer_portable_memory_hand_over::exchange::Reply<
    'e,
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

/// The owner's part of a restart, after the radio level's task answered
/// the end: the end taken, a late pend of the still enabled line, the
/// retirement, the control's pend while the line is disabled when asked,
/// the second start with what the end gave back, and the task's polls
/// counted after a settle of a millisecond each.
pub(crate) async fn restart<H, S: 'static, K>(
    line: &mut oer_soc_espressif_family_platform_executor::LevelLine<H, K>,
    hart: &oer_portable_machine_riscv::OnHart<0>,
    pend: impl Fn(&oer_portable_machine_riscv::OnHart<0>),
    polls: &core::sync::atomic::AtomicU32,
    disabled: service::DisabledPend,
) -> service::LevelRestarted
where
    H: oer_soc_espressif_family_platform_executor::level::LevelHost<Start = S, Output = S>,
    K: oer_soc_espressif_family_interrupt_table::TaskLineControl<0>,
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
    use oer_portable_time_contracts_clock::Timer as _;
    if let Some(at) = EmbassyClock
        .now()
        .checked_add(oer_portable_time_values::Duration::from_millis(1))
    {
        EmbassyClock.wait_until(at).await;
    }
}
