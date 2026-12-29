//! What the two pair probes do of a run themselves, where a port of the chip has its own: the
//! start (the session asked, the cold preparation, the channel, the core, the publication, the
//! walker) and the stop (the walker's edge, the MAC's halt, its block's reset, the release).

use core::mem::MaybeUninit;

use oer_ip_espressif_wifi_mac_block::TxPowerTable;
use oer_ip_espressif_wifi_mac_block::receive::{RxRing, RxRingParts, WalkerEdge, WalkerEnabled};
use oer_ip_espressif_wifi_mac_block::transmit::Sends;
use oer_portable_memory_dma::arena::Brand;
use oer_portable_memory_hand_over::{QueueNotify, exchange::LetGo};
use oer_portable_memory_placement::Occupied;
use oer_portable_time_contracts_clock::Clock as _;
use oer_protocols_ieee80211_contracts_lower_mac::RegulatedChannel;
use oer_protocols_ieee80211_wire::channel::Ghz2_4Channel;
use oer_protocols_radio_regulatory::{Permitted, QuarterDbm};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::{
    ClosedLine,
    link::{
        Home, Lent, NeedsMac, NoRadio, PortLink, Reset, SessionAsks, StopNeeded, TuneFailed, Tuned,
    },
    powers::ChannelPowers,
    start::{NotReady, prepare},
};
use oer_soc_espressif_esp32s31_drivers_radio_session::PhyTargets;
use oer_soc_espressif_esp32s31_hal::radio::places::{ChipPlaces, RadioPlaces};
use oer_soc_espressif_esp32s31_hal::{
    layouts::DmaWindow,
    radio::ieee80211::{
        client::{HaltedMac, OpenMac, PreparedMac, ResetMac},
        init::MacColdStartConfig,
        registers::WifiRxDmaRegisters,
    },
};

use crate::radio::{self, Identity, READY_WITHIN, RadioTimer, Sources};

/// Where the chip's MAC lies.
type ChipMac = <ChipPlaces as RadioPlaces>::WifiMac;

/// A failure: its phase and its index.
pub(crate) type Failure = (u32, u32);
/// No domain permits the channel.
const CEILING: Failure = (19, 0);

/// What each start of the MAC takes: its cold preparation's inputs and the powers of the pair's
/// channel.
pub(crate) struct Cold {
    sources: Sources,
    mac: MacColdStartConfig,
    pub(crate) powers: HomePowers,
}

impl Cold {
    /// Data alone, no register is touched. The failure of a channel no domain permits.
    pub(crate) fn of(identity: Identity) -> Result<Self, Failure> {
        let (sources, mac) = radio::cold(identity);
        let powers = HomePowers::new()?;
        Ok(Self {
            sources,
            mac,
            powers,
        })
    }
}

/// The powers of the pair's channel, under the probe's own targets (`crate::transmit_targets`).
pub(crate) struct HomePowers {
    channel: Permitted<RegulatedChannel>,
    powers: ChannelPowers<PhyTargets>,
}

impl HomePowers {
    pub(crate) fn new() -> Result<Self, Failure> {
        let channel = radio::permitted(crate::channel::CHANNEL).ok_or(CEILING)?;
        let targets = PhyTargets(crate::transmit_targets());
        Ok(Self {
            channel,
            powers: ChannelPowers::new(targets, radio::power_limits(), channel),
        })
    }

    /// Behind the channel's tuning, under the PHY's `cap` there.
    pub(crate) fn tuned(&mut self, cap: Option<QuarterDbm>) -> &TxPowerTable {
        self.powers.tuned(self.channel, cap);
        self.table()
    }

    /// The table of the frames and of the MAC's own answers.
    pub(crate) const fn table(&self) -> &TxPowerTable {
        self.powers.table()
    }
}

/// The phases a failure names.
pub(crate) mod phase {
    pub(crate) const REGISTER: u32 = 1;
    pub(crate) const MAINTAIN: u32 = 6;
    pub(crate) const CHANNEL: u32 = 8;
    pub(crate) const MAC_COLD: u32 = 10;
    /// The session's wake of RF.
    pub(crate) const WAKE: u32 = 14;
    /// The receive ring's parts.
    pub(crate) const RING: u32 = 11;
}

impl<N: QueueNotify> Questions<N> {
    /// [`Questions::prepared`], what an ended run left of the session's word let go.
    pub(crate) async fn start(
        &mut self,
        walker: &mut WifiRxDmaRegisters,
        cold: &mut Cold,
        timer: &RadioTimer<'_>,
        seen: impl FnOnce(&ResetMac),
    ) -> Result<(PreparedMac, StartWaits), Failure> {
        self.stop.begin();
        self.prepared(walker, cold, timer, seen).await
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

/// What a stop gives back.
pub(crate) struct Stopped<'p, B: Brand<Window = DmaWindow>, const BYTES: usize, const N: usize> {
    /// The MAC at its reset: the transmit half's retirement borrows it, then
    /// the next cold preparation takes it, or it goes back at rest.
    pub(crate) mac: ResetMac,
    /// The ring's parts, every handle back.
    pub(crate) parts: RxRingParts<B, BYTES, N, WifiRxDmaRegisters>,
    /// The ring's place, empty.
    pub(crate) place: &'p mut MaybeUninit<RxRing<B, BYTES, N, WifiRxDmaRegisters>>,
}

/// The stop after the handler's line is closed and the walker's edge: the run's halt, the
/// reset of its block, asked of the session, over which the ring is released.
/// The MAC stays the port's, reset, until it is sent home.
pub(crate) async fn stop_after_edge<
    'p,
    B,
    N: QueueNotify,
    const BYTES: usize,
    const R: usize,
    Q,
    L: ClosedLine,
>(
    questions: &mut Questions<N>,
    run: MacRun<Q>,
    line: &L,
    ring: Occupied<'p, RxRing<B, BYTES, R, WifiRxDmaRegisters>>,
    edge: WalkerEdge<ChipMac>,
    cycles: oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter,
) -> Stopped<'p, B, BYTES, R>
where
    B: Brand<Window = DmaWindow>,
{
    let halted = run.halt(line, edge, &cycles);
    let mac = served(&mut questions.reset, halted).await;
    let (parts, place) = mac.release_ring(ring);
    Stopped { mac, parts, place }
}

/// The port's questions of the session, in their task's place, with the session's own word `S` to
/// it: a port that keeps that itself has taken it out ([`Questions::apart`]).
pub(crate) struct Questions<N: 'static> {
    pub(crate) mac: Question<NeedsMac, Lent, N>,
    pub(crate) channel: Question<Ghz2_4Channel, Tuned, N>,
    pub(crate) reset: Question<HaltedMac, Reset, N>,
    pub(crate) home: Question<Home, (), N>,
    pub(crate) stop: StopNeeded,
}

type Question<Q, A, N> =
    oer_hil_agent::line::Line<'static, Q, A, oer_portable_memory_hand_over::AtomicWaker, N>;

/// The answer to a question that carries the MAC. The session's future was let go with it: it is asked
/// again, since nobody else resets the MAC and has it home. This image's session lives as long as the
/// image, so an end is always there.
pub(crate) async fn served<Q, A, N: QueueNotify>(
    line: &mut Question<Q, A, N>,
    mut question: Q,
) -> A {
    loop {
        match line.call(question).await {
            Ok(answer) => return answer,
            Err(LetGo(back)) => question = back,
        }
    }
}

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
}

impl<N: QueueNotify> Questions<N> {
    /// The port's start up to its core's opening: the MAC asked for, `seen` as
    /// it was lent, its cold preparation (S5) with the walker's registers lent,
    /// then the channel (S6). A failure sent the MAC home by its block's reset.
    pub(crate) async fn prepared(
        &mut self,
        walker: &mut WifiRxDmaRegisters,
        cold: &mut Cold,
        timer: &RadioTimer<'_>,
        seen: impl FnOnce(&ResetMac),
    ) -> Result<(PreparedMac, StartWaits), Failure> {
        let began = timer.now();
        let mac = self
            .mac
            .call(NeedsMac)
            .await
            .unwrap_or(Err(NoRadio::LetGo))
            .map_err(|failed| match failed {
                NoRadio::Registration => (phase::REGISTER, 0),
                NoRadio::Wake => (phase::WAKE, 0),
                NoRadio::Tracking => (phase::MAINTAIN, 0),
                NoRadio::LetGo => (phase::REGISTER, 1),
            })?;
        let lent = micros_between(began, timer.now());
        seen(&mac);
        let prepared = match prepare(
            mac,
            walker,
            &mut cold.sources,
            cold.mac,
            (timer, READY_WITHIN),
        )
        .await
        {
            Ok(prepared) => prepared,
            Err((mac, why)) => {
                let mac = served(&mut self.reset, mac).await;
                served(&mut self.home, Home::NotReady(mac.into())).await;
                return Err((
                    phase::MAC_COLD,
                    match why {
                        NotReady::NoEdge => 0,
                        NotReady::Clock => 1,
                    },
                ));
            }
        };
        let began = timer.now();
        match self.channel.call(crate::channel::CHANNEL).await {
            Ok(Ok(cap)) => {
                cold.powers.tuned(cap);
            }
            Ok(Err(TuneFailed)) | Err(LetGo(_)) => {
                let mac = served(&mut self.reset, prepared.give_up()).await;
                served(&mut self.home, Home::Ended(mac.into())).await;
                return Err((phase::CHANNEL, 1));
            }
        }
        let channel = micros_between(began, timer.now());
        Ok((prepared, StartWaits { lent, channel }))
    }
}

/// The station's receive policy under which a frame addressed to the
/// station is taken and acknowledged whatever its BSSID: the HAL's scan
/// transition with the broadcast BSSID.
fn station_policy<Q>(access: &mut OpenMac<ChipPlaces, Q>) {
    let broadcast = oer_ip_espressif_wifi_mac_block::MacBssid::new([0xff; 6]);
    access.mac_mut().receive_as_station(broadcast);
    access.mac_mut().receive_as_scanning_station();
}

/// The MAC's run of either image: the port's.
pub(crate) type MacRun<Q = Sends> =
    oer_soc_espressif_esp32s31_drivers_radio_ieee80211::run::MacRun<ChipPlaces, Q>;

/// A run begun: the MAC's run, the ring in its place and its walker's start.
pub(crate) type Begun<'p, B, const BYTES: usize, const N: usize, Q> = (
    MacRun<Q>,
    Occupied<'p, RxRing<B, BYTES, N, WifiRxDmaRegisters>>,
    WalkerEnabled<ChipMac>,
);

/// The receive ring's start over a prepared MAC (S7 to S10): the core
/// opened with the channel's `powers`, `sending` what the image makes of the open MAC's right to its queues,
/// the cold publication, the open receive, the walker, the MAC's interrupt banks and its receive. The ring is sized for units of
/// `LONGEST` bytes. The line of the MAC's handler, where an image has one, is closed until its port
/// opens it.
pub(crate) fn begin<'p, B, const BYTES: usize, const N: usize, const LONGEST: usize, Q>(
    (prepared, powers): (PreparedMac, &TxPowerTable),
    sending: impl FnOnce(OpenMac) -> OpenMac<ChipPlaces, Q>,
    place: &'p mut MaybeUninit<RxRing<B, BYTES, N, WifiRxDmaRegisters>>,
    parts: RxRingParts<B, BYTES, N, WifiRxDmaRegisters>,
) -> Begun<'p, B, BYTES, N, Q>
where
    B: Brand<Window = DmaWindow>,
{
    let mut open = sending(prepared.open(powers));
    let (mut ring, start) = open.publish_ring::<LONGEST, _, _, _, _>(place, parts);
    open.mac_mut().open_promiscuous_receive();
    open.mac_mut().close_promiscuous_receive();
    station_policy(&mut open);
    let enabled = ring.enable_walker(start);
    let run = MacRun::start(open, &enabled);
    (run, ring, enabled)
}

/// The microseconds from `began` to `ended`, saturated.
pub(crate) fn micros_between(
    began: oer_portable_time_values::Instant,
    ended: oer_portable_time_values::Instant,
) -> u32 {
    ended.saturating_duration_since(began).record_micros()
}
