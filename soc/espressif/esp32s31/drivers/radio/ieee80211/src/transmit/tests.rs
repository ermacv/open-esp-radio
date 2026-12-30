//! The transmit device over the journal of register accesses, the MAC's
//! queues answered by the HAL's model of them: how an aggregate's frames are
//! linked, what a chain's end reads as, what an anomaly does, and what the MAC's reset ends.

extern crate std;

use crate::over_journal::at_reset;
use core::mem::MaybeUninit;
use oer_ip_espressif_wifi_mac_block::{MacBackoff, with_open};
use std::boxed::Box;
use std::vec::Vec;

use crate::client::ResetMac;
use crate::over_journal::{MacParts, with_mac_parts};
use oer_ip_espressif_wifi_mac_block::transmit::{TxTable, longest_mpdu};
use oer_ip_espressif_wifi_mac_model::transmit::{MacTransmitQueues, QueueIs};
use oer_portable_machine_model::JournalPlaces;
use oer_portable_machine_model::{Access, Direction, JournalLog, Unmarked};
use oer_portable_memory_dma::{
    arena::{Arena, ArenaPlace},
    placed::Placed,
};
use oer_portable_memory_placement::{OfOneTest, zeroed::ZeroedStatic};
use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_contracts_settle::{SettleCounter, SettleLimit};
use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee80211_contracts_lower_mac::PhyRate;
use oer_protocols_ieee80211_contracts_lower_mac::{
    BackoffDraw, Channel, ChannelWidth, CountsFrom, EdcaParameterSet, GroupAt,
    Ieee80211Capabilities, OnChannel, PairwiseAt, Protection, SingleAt, SupportedEdca,
};
use oer_protocols_ieee80211_testing_model::ModelCaps;
use oer_protocols_ieee80211_wire::he::BssColor;
use oer_protocols_ieee80211_wire::ht::MinimumMpduStartSpacing;
use oer_protocols_ieee80211_wire::phy::{
    Dcm, FecCoding, HeGiLtf, HeMcs, HeRate, HtGuardInterval, HtMcs, HtRate, LegacyRate,
    PpduBandwidth, SpatialStreams,
};
use oer_protocols_ieee80211_wire::qos::WmmAccessCategory;
use oer_soc_espressif_esp32s31_hal::layouts::WifiTxMetadataEntry;
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;

/// The placement of these tests' MAC: the journal over the queues' model.
type Journal<'l> = JournalPlaces<'l, MacTransmitQueues<FromFacts>, Unmarked>;

use oer_protocols_ieee80211_contracts_lower_mac::owner::{AccessPoint, Station};

use super::*;

const COUNT: usize = TX_QUEUES;
/// A buffer's octets.
pub(crate) const SIZE: usize = 192;
/// The octets of the bench's buffers.
const PLACE: usize = COUNT * SIZE;
pub(crate) const BYTES: usize = longest_mpdu(SIZE);

/// Buffers held whole, each a frame's room, and the arena they are of.
pub(crate) struct Stock<B: Brand, const PLACE: usize> {
    pub(crate) arena: Arena<B, PLACE>,
    pub(crate) rooms: Vec<TxRoom<B, PLACE, BYTES>>,
}

impl<B, const PLACE: usize> Stock<B, PLACE>
where
    B: Brand<Window = DmaWindow, Place = ArenaPlace<B, PLACE>, Right: OfOneTest>,
{
    /// Every buffer of the brand's place, which is claimed once.
    pub(crate) fn claim() -> Self {
        let (arena, fresh) = Arena::claim(B::Right::right());
        let rooms = fresh
            .into_iter()
            .map(|handle| TxRoom::of(arena.whole(handle)));
        Self {
            arena,
            rooms: rooms.collect(),
        }
    }
}

/// A [`Stock`] of `$count` buffers of a brand of its own.
macro_rules! stock {
    ($count:literal) => {{
        oer_portable_memory_placement::own_series! { Series; }
        oer_portable_memory_dma::arena! {
            Tx: window oer_soc_espressif_esp32s31_hal::layouts::DmaWindow, count $count, size 192, floor 56,
                placed by oer_soc_espressif_esp32s31_hal::dma_static in block "transmit_test",
                for oer_portable_memory_placement::Own<Series>;
        }
        $crate::transmit::tests::Stock::<Tx, { $count * $crate::transmit::tests::SIZE }>::claim()
    }};
}

/// [`bench`] over buffers of its own.
macro_rules! bench {
    ($run:expr) => {
        bench(&mut stock!(5), $run)
    };
}

/// An installation of `N` places over `arena`, for good.
pub(crate) fn installation<B: Brand<Window = DmaWindow>, const PLACE: usize, const N: usize>(
    arena: Arena<B, PLACE>,
) -> Occupied<'static, TxInstallation<B, PLACE, N, BYTES>> {
    let table: &'static ZeroedStatic<TxTable<DmaWindow, N>> =
        Box::leak(Box::new(ZeroedStatic::new()));
    let table = Placed::host(table.try_take().expect("the first take"));
    TxInstallation::claim(Box::leak(Box::new(MaybeUninit::uninit())), arena, table)
}

/// The chain value of these tests: a number the test chooses.
type Chain = u8;

/// A single's publication and an aggregate's.
type OfOne<'c> = SinglePpdu<'c, ModelCaps>;
type Burst<'c> = AggregatePpdu<'c, ModelCaps>;

/// Run `act` with the mint of a channel of 40 MHz, which carries every rate that these tests send at.
pub(crate) fn minting<K: Ieee80211Capabilities, R>(
    act: impl for<'c> FnOnce(&OnChannel<'c, K>) -> R,
) -> R {
    let channel = Channel::ghz2_4(1, ChannelWidth::Mhz40Above).expect("a channel of the band");
    OnChannel::model(channel, act)
}

/// The device of these tests.
type Lent<'a, 'm, M, B> =
    TxDevice<'a, 'm, M, ModelCaps, Ticking, Raised, Chain, B, PLACE, COUNT, BYTES>;

/// A free queue's view of these tests.
type Unlinked<'d, 'a, 'm, M, B> = TxLinks<
    'd,
    'a,
    Starts<'d, 'a, 'm, M>,
    ModelCaps,
    Ticking,
    Raised,
    Chain,
    B,
    PLACE,
    COUNT,
    BYTES,
>;

/// The frame laid at `at` as the book gives it, its room lent.
fn given<B: Brand>(
    rooms: &mut [TxRoom<B, PLACE, BYTES>],
    (at, laid): (Index<COUNT>, TxLaid<BYTES>),
) -> Laid<'_, TxRoom<B, PLACE, BYTES>, TxLaid<BYTES>, COUNT> {
    Laid {
        at,
        laid,
        memory: &mut rooms[at.get()],
    }
}

/// The protection chain `chain` is published with here, which no other of
/// the first twelve has: a publication so names its chain.
fn protection(chain: Chain) -> Protection {
    let rate = [
        LegacyRate::Ofdm6M,
        LegacyRate::Ofdm9M,
        LegacyRate::Ofdm12M,
        LegacyRate::Ofdm18M,
        LegacyRate::Ofdm24M,
        LegacyRate::Ofdm36M,
        LegacyRate::Ofdm48M,
        LegacyRate::Ofdm54M,
    ][usize::from(chain % 8)];
    if chain < 8 {
        Protection::CtsToSelf { rate }
    } else {
        Protection::RtsCts { rate }
    }
}

/// A single at `rate` that its ACK answers.
fn acked<'c>(on: &OnChannel<'c, ModelCaps>, rate: PhyRate) -> OfOne<'c> {
    SingleAt::Acked(on.rate(rate).expect("the port sends it")).in_bss(BssColor::ZERO)
}

/// What the tests send alone, by what answers it.
type Sends = Single<LegacyRate, LegacyRate>;
const ACKED: Sends = Single::Acked(LegacyRate::Ofdm6M);
const UNANSWERED: Sends = Single::Unanswered(LegacyRate::Ofdm6M);

/// An aggregate at `rate` to a recipient of `spacing`.
fn burst<'c>(
    on: &OnChannel<'c, ModelCaps>,
    rate: PhyRate,
    spacing: MinimumMpduStartSpacing,
) -> Burst<'c> {
    let rate = on.rate(rate).expect("the port sends it");
    let rate = on.ampdu_rate(rate).expect("the port aggregates at it");
    AggregatePpdu {
        rate: rate.in_bss(BssColor::ZERO),
        minimum: rate.minimum_subframe(spacing),
    }
}

/// The key of the sealed frames here: the second client's, or for the station its own.
pub(crate) const KEY: ChainKey = ChainKey::Pairwise(PairwiseAt::at(Index::<2>::constant::<1>()));

/// What a frame is laid with that `key` seals, or none.
fn sealed(key: Option<ChainKey>) -> Seal {
    key.map_or(Seal::Open, |_| Seal::Ccmp128)
}

/// The rate of the singles of these tests.
pub(crate) const RATE: PhyRate = PhyRate::Legacy(LegacyRate::Ofdm6M);

/// The rate of their aggregates, 52 Mb/s.
fn burst_rate() -> PhyRate {
    PhyRate::Ht(
        HtRate::new(
            HtMcs::new(5).unwrap(),
            PpduBandwidth::Mhz20,
            HtGuardInterval::Normal,
        )
        .unwrap(),
    )
}

/// The least HE rate.
fn he_rate() -> PhyRate {
    PhyRate::He(
        HeRate::new(
            HeMcs::new(0).unwrap(),
            SpatialStreams::new(1).unwrap(),
            PpduBandwidth::Mhz20,
            HeGiLtf::Ltf2xGi800Ns,
            FecCoding::Bcc,
            Dcm::NotUsed,
        )
        .unwrap(),
    )
}

/// The indications raised.
#[derive(Default)]
struct Raised(usize);

impl TxIndication for Raised {
    fn raise(&mut self) {
        self.0 += 1;
    }
}

/// A counter of one cycle a microsecond that moves one at every sample.
#[derive(Default)]
struct Ticking(core::cell::Cell<u32>, core::cell::Cell<u64>);

impl Ticking {
    /// The clock of the bounds goes on by `span`.
    fn pass(&self, span: Duration) {
        self.1.set(self.1.get() + span.as_micros());
    }

    /// The clock is at `at`.
    fn pass_to(&self, at: Instant) {
        self.1.set(at.as_micros());
    }
}

impl Clock for Ticking {
    fn now(&self) -> Instant {
        Instant::from_micros(self.1.get())
    }
}

impl SettleCounter for Ticking {
    type Counter = Self;
    fn cycles(&self, limit: SettleLimit) -> oer_portable_values_counter::Ticks<Self::Counter> {
        oer_portable_values_counter::Ticks::new(limit.micros())
    }
    fn sample(&self) -> oer_portable_values_counter::Reading<Self::Counter> {
        let now = self.0.get();
        self.0.set(now.wrapping_add(1));
        oer_portable_values_counter::Reading::new(now)
    }
}

/// The best effort's contention of the standard's defaults and its
/// lifetime, whole.
fn contention() -> (Contention<ModelCaps>, RemainingLifetime) {
    let set = SupportedEdca::<ModelCaps>::new(EdcaParameterSet::WMM_DEFAULT)
        .expect("the standard's defaults fit");
    let best_effort = WmmAccessCategory::BestEffort;
    (
        set.contention(best_effort, set.least(best_effort), BackoffDraw(0)),
        set.remaining(
            best_effort,
            oer_portable_time_values::Duration::from_micros(0),
        ),
    )
}

/// What a test is lent: the model of the queues and the device's parts.
struct Bench<'a, 'm, M: MacPlaces, B: Brand<Window = DmaWindow>> {
    log: &'a JournalLog<MacTransmitQueues<FromFacts>>,
    queues: &'a MacTransmitQueues<FromFacts>,
    mac: &'a mut TxQueues<'m, M::WifiMac, DmaWindow>,
    /// The MAC at its reset, over the same registers.
    reset: &'a ResetMac<M>,
    installation: &'a mut TxInstallation<B, PLACE, COUNT, BYTES>,
    /// The room of each place's frame, at the place's index.
    rooms: &'a mut Vec<TxRoom<B, PLACE, BYTES>>,
    air: &'a mut TxAir<Chain, COUNT>,
    powers: &'a TxPowerTable,
    counter: &'a Ticking,
    raised: &'a mut Raised,
}

impl<'m, M: MacPlaces, B: Brand<Window = DmaWindow>> Bench<'_, 'm, M, B> {
    /// The device, lent for one call.
    fn device(&mut self) -> Lent<'_, 'm, M, B> {
        TxDevice {
            mac: TxMac::Runs(&mut *self.mac, self.powers),
            parts: TxParts {
                installation: &mut *self.installation,
                air: &mut *self.air,
                counter: self.counter,
                indication: &mut *self.raised,
            },
            sends: PhantomData,
        }
    }

    /// Lay an MPDU of `length` octets in `buffer`, sealed when there is a `key`.
    fn lay<I: InterfaceRole>(
        &mut self,
        buffer: Index<COUNT>,
        key: Option<ChainKey>,
        length: Length<BYTES>,
    ) -> TxLaid<BYTES> {
        let mut rooms = core::mem::take(self.rooms);
        let room = &mut rooms[buffer.get()];
        AsMut::<[u8]>::as_mut(room).fill(0x5a);
        let laid = self.device().lay::<I>(buffer, room, sealed(key), length);
        *self.rooms = rooms;
        laid
    }

    /// Lay an MPDU of 24 octets of `byte` in `buffer` for `I`, sealed by `key`,
    /// link it as the single `sends` and start it on
    /// `queue` as chain `chain`.
    fn send<I: InterfaceRole>(
        &mut self,
        queue: Index<TX_QUEUES>,
        buffer: Index<COUNT>,
        key: Option<ChainKey>,
        sends: Sends,
        chain: Chain,
    ) {
        minting(|on| {
            let ppdu = sends.map(|rate| on.legacy(rate), |rate| on.legacy(rate).any());
            let ppdu = ppdu.in_bss(BssColor::ZERO);
            self.send_ppdu::<I>(queue, buffer, key, ppdu, chain);
        });
    }

    /// [`send`](Self::send) of the publication `ppdu`.
    fn send_ppdu<I: InterfaceRole>(
        &mut self,
        queue: Index<TX_QUEUES>,
        buffer: Index<COUNT>,
        key: Option<ChainKey>,
        ppdu: OfOne<'_>,
        chain: Chain,
    ) {
        let (contention, lifetime) = contention();
        let laid = self.lay::<I>(buffer, key, Length::constant::<24>());
        self.linked(queue, |rooms, free| {
            let frame = given(rooms, (buffer, laid));
            let linked = free.link_single(frame, &ppdu);
            linked.start(chain, protection(chain), key, contention, lifetime);
        });
    }

    /// Lay an MPDU of each length of `frames` in its buffer for `I`, sealed by
    /// `key`, link them in that order as one aggregate to a recipient of
    /// `spacing` and start it on `queue` as chain `chain`.
    fn send_aggregate<I: InterfaceRole, const F: usize>(
        &mut self,
        queue: Index<TX_QUEUES>,
        frames: [(Index<COUNT>, usize); F],
        key: Option<ChainKey>,
        spacing: MinimumMpduStartSpacing,
        chain: Chain,
    ) {
        let laid = frames.map(|(at, length)| {
            let length = Length::new(length).expect("the buffer holds it");
            (at, self.lay::<I>(at, key, length))
        });
        self.start_aggregate(queue, laid, key, spacing, chain);
    }

    /// Link the frames laid as `frames` tells, in that order, as one
    /// aggregate and start it.
    fn start_aggregate<const F: usize>(
        &mut self,
        queue: Index<TX_QUEUES>,
        frames: [(Index<COUNT>, TxLaid<BYTES>); F],
        key: Option<ChainKey>,
        spacing: MinimumMpduStartSpacing,
        chain: Chain,
    ) {
        let (contention, lifetime) = contention();
        let after = |at: usize| frames.get(at + 1).map(|(at, _)| *at);
        self.linked(queue, |rooms, free| {
            minting(|on| {
                let ppdu = burst(on, burst_rate(), spacing);
                let mut linking = free.link_aggregate(given(rooms, frames[0]), after(0), &ppdu);
                for (at, frame) in frames.into_iter().enumerate().skip(1) {
                    linking.frame(given(rooms, frame), after(at));
                }
                let linked = linking.linked();
                linked.start(chain, protection(chain), key, contention, lifetime);
            });
        });
    }

    /// `run` with the rooms and the free view of `queue`.
    fn linked(
        &mut self,
        queue: Index<TX_QUEUES>,
        run: impl FnOnce(&mut [TxRoom<B, PLACE, BYTES>], Unlinked<'_, '_, 'm, M, B>),
    ) {
        let mut rooms = core::mem::take(self.rooms);
        let mut device = self.device();
        run(&mut rooms, device.free(queue).expect("the queue is free"));
        *self.rooms = rooms;
    }

    /// `buffer`'s two counts of empty delimiters, its container's bit and
    /// the buffer it is linked to.
    fn frame(&self, buffer: Index<COUNT>) -> (u8, u8, bool, Option<Index<COUNT>>) {
        let entry = self.rooms[buffer.get()].entry();
        let entry = entry.try_into().expect("an entry's octets");
        let entry = WifiTxMetadataEntry::new(&entry);
        let delimiters = entry.delimiters();
        (
            delimiters.deli_num(),
            delimiters.cbw40_deli_num(),
            entry.control().single(),
            self.installation.next(buffer),
        )
    }

    /// What `run` writes to the MAC.
    fn written(&mut self, run: impl FnOnce(&mut Self)) -> std::vec::Vec<Access> {
        let before = self.log.accesses().len();
        run(self);
        let mut accesses = self.log.accesses().split_off(before);
        accesses.retain(|access| access.direction == Direction::Write);
        accesses
    }

    /// How many registers have been read.
    fn reads(&self) -> usize {
        let accesses = self.log.accesses();
        accesses
            .iter()
            .filter(|access| access.direction == Direction::Read)
            .count()
    }

    /// Where `queue`'s chain stands, as the device says.
    fn air_is(&mut self, queue: Index<TX_QUEUES>) -> AirIs<Chain> {
        let device = self.device();
        device.air_is(queue)
    }

    /// Settle a chain that ended: it tells what went of its own.
    fn end(&mut self) -> Ending {
        self.end_and_rate().0
    }

    /// The same, with the rate that the chain is told to have gone at.
    fn end_and_rate(&mut self) -> (Ending, Option<PhyRate>) {
        let mut device = self.device();
        let Some(ended) = device.ended() else {
            return (Ending::Nothing, None);
        };
        let Some(Settled { chain, sent, .. }) = ended.settle() else {
            return (Ending::Unsettled, None);
        };
        match sent {
            Sent::Single { went, outcome } => {
                assert_eq!(went.protection, protection(chain), "its own chain's");
                (Ending::Settled(chain, outcome), Some(went.single.rate()))
            }
            Sent::Aggregate { went, outcome } => {
                assert_eq!(went.protection, protection(chain), "its own chain's");
                (Ending::Aggregate(chain, outcome), Some(went.rate))
            }
        }
    }
}

/// What asking a queue's end found.
#[derive(Debug, Eq, PartialEq)]
enum Ending {
    /// No end to settle.
    Nothing,
    Unsettled,
    Settled(Chain, TxSingleOutcome),
    Aggregate(Chain, TxAggregateOutcome),
}

/// `run` over a bench: the MAC opened on the journal, an installation over
/// the four buffers of `stock`, the device's place built from the opening's rights. The
/// place is retired at the MAC's reset after `run`.
fn bench<B: Brand<Window = DmaWindow>, R>(
    stock: &mut Stock<B, PLACE>,
    run: impl FnOnce(&mut Bench<'_, '_, Journal<'_>, B>) -> R,
) -> R {
    let log = JournalLog::new(MacTransmitQueues::new(
        oer_soc_espressif_esp32s31_testing_models::regions::wifi_mac::REGION,
        // The device decides nothing by them.
        oer_ip_espressif_wifi_mac_model::transmit::Unrecorded::ZERO,
        FromFacts,
    ));
    let log = &log;
    with_open(
        log,
        oer_soc_espressif_esp32s31_testing_models::regions::wifi_mac::Instance,
        |mac| {
            let mut mac = mac.transmit();
            let reset = with_mac_parts(log, |MacParts { access, .. }| at_reset(access));
            let mut installation = installation(stock.arena);
            let mut place = MaybeUninit::uninit();
            let mut air = TxAir::build(&mut place);
            let powers = TxPowerTable::new(
                [oer_ip_espressif_wifi_mac_block::TxPowerPair {
                    primary: oer_ip_espressif_wifi_mac_block::TxPowerIndex::new(0),
                    alternate: oer_ip_espressif_wifi_mac_block::TxPowerIndex::new(0),
                }; oer_ip_espressif_wifi_mac_block::TX_POWER_ENTRY_COUNT],
            );
            let counter = Ticking::default();
            let mut raised = Raised::default();
            let result = run(&mut Bench {
                log,
                queues: log.answers(),
                mac: &mut mac,
                reset: &reset,
                installation: &mut installation,
                rooms: &mut stock.rooms,
                air: &mut air,
                powers: &powers,
                counter: &counter,
                raised: &mut raised,
            });
            TxAir::retire(air, &reset);
            result
        },
    )
}

pub(crate) mod suite;

const QUEUE: Index<TX_QUEUES> = Index::constant::<0>();
const FIRST: Index<COUNT> = Index::constant::<0>();

/// The model's name of [`QUEUE`].
const MODEL_QUEUE: MacTxQueueIndex = MacTxQueueIndex::Zero;

#[test]
fn an_acked_single_is_delivered_once_at_its_publications_rate_and_frees_its_queue() {
    bench!(|bench| {
        bench.send::<Station>(QUEUE, FIRST, None, ACKED, 7);
        assert_eq!(bench.queues.is(MODEL_QUEUE), QueueIs::Published);
        assert_eq!(bench.air_is(QUEUE), AirIs::Sending(7));
        assert_eq!(bench.end(), Ending::Nothing, "no completion, no edge");
        bench.queues.take_on_air(MODEL_QUEUE);
        bench.queues.end(MODEL_QUEUE);
        let (Ending::Settled(7, outcome), rate) = bench.end_and_rate() else {
            panic!("the chain settles")
        };
        let TxOutcome::Ended(SingleEnd::Delivered(response)) = outcome else {
            panic!("delivered: {outcome:?}")
        };
        assert_eq!(rate, Some(PhyRate::Legacy(LegacyRate::Ofdm6M)));
        assert!(matches!(response, SingleResponse::Ack(_)));
        assert_eq!(
            bench.queues.is(MODEL_QUEUE),
            QueueIs::Idle,
            "its completion taken"
        );
        assert_eq!(bench.air_is(QUEUE), AirIs::Free);
        assert_eq!(bench.raised.0, 0);
    });
}

/// Whether an ACK answered.
fn is_acked(outcome: TxSingleOutcome) -> bool {
    matches!(
        outcome,
        TxOutcome::Ended(SingleEnd::Delivered(SingleResponse::Ack(_)))
    )
}

/// Asked with chains out on all the queues and none ended, the device reads
/// two words, one of the completions and one of the timeouts; with no chain
/// out it reads none.
#[test]
fn asking_what_ended_reads_two_words_for_all_the_queues() {
    bench!(|bench| {
        let before = bench.reads();
        assert_eq!(bench.end(), Ending::Nothing);
        assert_eq!(bench.reads(), before, "no chain out: the MAC is not asked");
        for (chain, queue) in (0..).zip(Index::<TX_QUEUES>::every()) {
            let buffer = queue.read(&Index::<COUNT>::array());
            bench.send::<Station>(queue, buffer, None, ACKED, chain);
        }
        let before = bench.reads();
        assert_eq!(bench.end(), Ending::Nothing);
        assert_eq!(bench.reads() - before, 2);
    });
}

/// Three chains whose ends are up at once, the first an anomaly: it settles
/// nothing, and the calls after it answer the others, a completion and a
/// timeout.
#[test]
fn an_anomaly_does_not_hide_the_other_queues_ends() {
    bench!(|bench| {
        let queues = [QUEUE, Index::constant::<1>(), Index::constant::<2>()];
        for (chain, queue) in (0..).zip(queues) {
            let buffer = queue.read(&Index::<COUNT>::array());
            bench.send::<Station>(queue, buffer, None, ACKED, chain);
        }
        let refused = status(4, 16);
        bench.queues.take_on_air(MODEL_QUEUE);
        bench.queues.end_with(MODEL_QUEUE, refused.0, refused.1);
        bench.queues.take_on_air(MacTxQueueIndex::One);
        bench.queues.end(MacTxQueueIndex::One);
        bench.queues.time_out(MacTxQueueIndex::Two);
        assert_eq!(bench.end(), Ending::Unsettled);
        let Ending::Settled(1, outcome) = bench.end() else {
            panic!("the second queue's completion")
        };
        assert!(is_acked(outcome));
        assert_eq!(bench.raised.0, 1);
        assert_eq!(bench.end(), Ending::Settled(2, TxOutcome::Withdrawn));
        assert_eq!(bench.end(), Ending::Nothing, "the first is held");
    });
}

/// Two queues in one slot: the one whose chain went keeps it, the other gives its chain back as
/// one that contention kept, its queue free for the next, and nothing of the first is touched.
#[test]
fn a_chain_that_lost_its_slot_to_another_queue_comes_back_unsent() {
    bench!(|bench| {
        let (winner, loser) = (QUEUE, Index::constant::<2>());
        bench.send::<Station>(winner, FIRST, None, ACKED, 1);
        let second = loser.read(&Index::<COUNT>::array());
        bench.send::<Station>(loser, second, None, ACKED, 2);
        bench.queues.take_on_air(MODEL_QUEUE);
        bench.queues.collide(MacTxQueueIndex::Two);
        assert_eq!(
            bench.end(),
            Ending::Settled(2, TxOutcome::Ended(SingleEnd::ContentionLimit))
        );
        assert_eq!(bench.queues.is(MacTxQueueIndex::Two), QueueIs::Idle);
        assert_eq!(bench.air_is(loser), AirIs::Free);
        assert_eq!(bench.end(), Ending::Nothing, "given once");
        assert_eq!(bench.air_is(winner), AirIs::Sending(1));
        assert_eq!(bench.queues.is(MODEL_QUEUE), QueueIs::OnAir);
        assert_eq!(bench.raised.0, 0, "no anomaly");
        // The queue takes the next chain, which goes.
        bench.send::<Station>(loser, second, None, ACKED, 3);
        bench.queues.take_on_air(MacTxQueueIndex::Two);
        bench.queues.end(MacTxQueueIndex::Two);
        let Ending::Settled(3, outcome) = bench.end() else {
            panic!("the next chain of the queue ends")
        };
        assert!(is_acked(outcome));
        assert_eq!(bench.air_is(winner), AirIs::Sending(1));
    });
}

/// A view of an end let go loses no completion: the MAC holds the end
/// until its settlement takes it.
#[test]
fn an_end_read_and_not_settled_is_given_again() {
    bench!(|bench| {
        bench.send::<Station>(QUEUE, FIRST, None, ACKED, 8);
        bench.queues.take_on_air(MODEL_QUEUE);
        bench.queues.end(MODEL_QUEUE);
        for _ in 0..2 {
            let mut device = bench.device();
            assert!(device.ended().is_some());
        }
        assert_eq!(bench.air_is(QUEUE), AirIs::Sending(8));
        assert!(matches!(bench.end(), Ending::Settled(8, _)));
        assert_eq!(bench.end(), Ending::Nothing, "settled once");
    });
}

#[test]
fn a_frame_soliciting_nothing_is_delivered_unsolicited() {
    bench!(|bench| {
        bench.send::<AccessPoint>(QUEUE, FIRST, None, UNANSWERED, 1);
        bench.queues.take_on_air(MODEL_QUEUE);
        bench.queues.end(MODEL_QUEUE);
        let Ending::Settled(1, outcome) = bench.end() else {
            panic!("settles")
        };
        assert!(matches!(
            outcome,
            TxOutcome::Ended(SingleEnd::Delivered(SingleResponse::Unsolicited))
        ));
    });
}

/// The status and detail of a completion, as the model takes them.
fn status(status: u32, detail: u32) -> (U32<4>, U32<8>) {
    (U32::field::<0>(status), U32::field::<0>(detail))
}

/// The outcome of a single whose completion carries `status` and `detail`, the indications raised and
/// the RTS errors counted that no dictionary names.
fn ended_with<B: Brand<Window = DmaWindow>>(
    stock: &mut Stock<B, PLACE>,
    code: (U32<4>, U32<8>),
) -> (Ending, usize, u32) {
    bench(stock, |bench| {
        let before = bench.air.counts().rts_unnamed;
        bench.send::<Station>(QUEUE, FIRST, Some(KEY), ACKED, 3);
        bench.queues.take_on_air(MODEL_QUEUE);
        bench.queues.end_with(MODEL_QUEUE, code.0, code.1);
        let ending = bench.end();
        let unnamed = bench.air.counts().rts_unnamed.wrapping_sub(before);
        (ending, bench.raised.0, unnamed)
    })
}

#[test]
fn each_completion_reads_as_its_dictionarys_end() {
    let ack_timeout = TxOutcome::Ended(SingleEnd::AckTimeout);
    let collision = TxOutcome::Ended(SingleEnd::ContentionLimit);
    let cts = TxOutcome::Ended(SingleEnd::CtsTimeout);
    let key = TxOutcome::Indeterminate(IndeterminateCause::KeyRefused);
    let cut = TxOutcome::Indeterminate(IndeterminateCause::Aborted);
    let cases = [
        ("ACK timeout", status(5, 0), ack_timeout),
        ("CTS timeout", status(2, 0), cts),
        ("RTS error, collision", status(1, 1), collision),
        ("RTS error, key", status(1, 0xc0), key),
        ("RTS error, unnamed", status(1, 0x40), collision),
        ("TX error 0: CTS timeout", status(4, 0), cts),
        ("TX error 1: collision", status(4, 1), collision),
        ("TX error 2: ACK timeout", status(4, 2), ack_timeout),
        ("TX error 3: collision", status(4, 3), collision),
        ("TX error 4: cut by the stop", status(4, 4), cut),
        ("TX error 5: collision", status(4, 5), collision),
        ("TX error 0xc0: key", status(4, 0xc0), key),
        (
            "TX error unnamed: ACK timeout",
            status(4, 0x77),
            ack_timeout,
        ),
    ];
    let mut stock = stock!(5);
    for (name, code, expected) in cases {
        let (ending, raised, unnamed) = ended_with(&mut stock, code);
        let Ending::Settled(3, outcome) = ending else {
            panic!("{name}: settles, found {ending:?}")
        };
        assert_eq!(outcome, expected, "{name}");
        assert_eq!(raised, 0, "{name}: no indication");
        let counted = u32::from(code == status(1, 0x40));
        assert_eq!(
            unnamed, counted,
            "{name}: an unnamed RTS error alone is counted"
        );
    }
}

#[test]
fn what_the_hardware_must_not_give_raises_one_indication_and_holds_the_chain() {
    let mut stock = stock!(5);
    for (name, code) in [
        ("status 3", status(3, 0)),
        ("status 6", status(6, 0)),
        ("TX error 16: refused before the air", status(4, 16)),
        ("TX error 24: refused before the air", status(4, 24)),
    ] {
        bench(&mut stock, |bench| {
            bench.send::<Station>(QUEUE, FIRST, Some(KEY), ACKED, 9);
            bench.queues.take_on_air(MODEL_QUEUE);
            bench.queues.end_with(MODEL_QUEUE, code.0, code.1);
            assert_eq!(bench.end(), Ending::Unsettled, "{name}: nothing settles");
            assert_eq!(bench.raised.0, 1, "{name}: one indication");
            assert_eq!(
                bench.air_is(QUEUE),
                AirIs::Sending(9),
                "{name}: the chain is held"
            );
            assert!(
                matches!(
                    bench.air.anomaly(),
                    Some(TxAnomalyRecord {
                        queue: QUEUE,
                        observed: TxAnomaly::Completion(_),
                    })
                ),
                "{name}: the diagnostic"
            );
            assert_eq!(bench.end(), Ending::Nothing, "{name}: still nothing");
            assert_eq!(bench.raised.0, 1, "{name}: raised once");
            // The MAC's reset ends it aborted.
            bench.air.ended_by_reset(bench.reset);
            let Ending::Settled(9, outcome) = bench.end() else {
                panic!("{name}: the reset's end settles")
            };
            assert_eq!(
                outcome,
                TxOutcome::Indeterminate(IndeterminateCause::Aborted),
                "{name}"
            );
            assert!(bench.air.anomaly().is_some(), "{name}: the record stays");
        });
    }
}

/// The diagnostic keeps the last anomaly with its queue; the queue of the
/// earlier one still holds its chain.
#[test]
fn the_diagnostic_is_the_last_anomaly_and_decides_nothing() {
    bench!(|bench| {
        let second = Index::<TX_QUEUES>::constant::<1>();
        assert_eq!(bench.air.anomaly(), None);
        bench.send::<Station>(QUEUE, FIRST, None, ACKED, 1);
        bench.send::<Station>(second, Index::constant::<1>(), None, ACKED, 2);
        let refused = status(4, 16);
        bench.queues.take_on_air(MODEL_QUEUE);
        bench.queues.end_with(MODEL_QUEUE, refused.0, refused.1);
        assert_eq!(bench.end(), Ending::Unsettled);
        assert_eq!(bench.air.anomaly().unwrap().queue, QUEUE);
        bench.queues.take_on_air(MacTxQueueIndex::One);
        bench
            .queues
            .end_with(MacTxQueueIndex::One, refused.0, refused.1);
        assert_eq!(bench.end(), Ending::Unsettled);
        assert_eq!(bench.air.anomaly().unwrap().queue, second);
        assert_eq!(bench.end(), Ending::Nothing, "the first is still held");
        assert_eq!(bench.raised.0, 2, "one indication each");
    });
}

#[test]
fn a_single_sent_without_its_block_ack_is_not_answered() {
    let snr = MacAckLevel::from_bits_model(27);
    let tx = MacTxCompletionObservation::new_model(MacTxCompletionStatus::Success)
        .with_ack_level_model(snr);
    assert_eq!(read(tx.status()), Read::End(EndIs::Sent));
    let end = |block_ack| {
        outcome(
            EndIs::Sent,
            answered(&MacTxBlockAckCompletion { tx, block_ack }),
        )
    };
    assert_eq!(
        end(None),
        TxOutcome::Ended(SingleEnd::AckTimeout),
        "none came"
    );
    assert_eq!(
        end(Some(MacTxBlockAck {
            starting_sequence: U32::ZERO,
            bitmap: 0b1
        })),
        TxOutcome::Ended(SingleEnd::Delivered(SingleResponse::BlockAck {
            report: BlockAckReport::new(SequenceNumber::ZERO, 0b1),
            ack: ResponseSnr(snr),
        })),
        "the one that came"
    );
}

/// A BlockAckReq's end is what the MAC's status says, as an aggregate's is: a BlockAck that the
/// queue's words hold beside another status answers nothing.
///
/// SOURCE: `BLOB_LMAC_TX_COMPLETE_STATUS_DISPATCH_20261221`: the vendor's handler is the status's.
#[test]
fn a_block_ack_beside_another_status_answers_no_request() {
    let tx = MacTxCompletionObservation::new_model(MacTxCompletionStatus::AckTimeout);
    let came = MacTxBlockAckCompletion {
        tx,
        block_ack: Some(MacTxBlockAck {
            starting_sequence: U32::ZERO,
            bitmap: 0b1,
        }),
    };
    for (is, expected) in [
        (EndIs::AckTimeout, SingleEnd::AckTimeout),
        (EndIs::CtsTimeout, SingleEnd::CtsTimeout),
        (EndIs::NotSent, SingleEnd::ContentionLimit),
    ] {
        assert_eq!(outcome(is, answered(&came)), TxOutcome::Ended(expected));
    }
}

#[test]
fn a_timeout_edge_before_the_air_took_the_chain_takes_it_back() {
    bench!(|bench| {
        bench.send::<Station>(QUEUE, FIRST, None, ACKED, 4);
        bench.queues.time_out(MODEL_QUEUE);
        let Ending::Settled(4, outcome) = bench.end() else {
            panic!("the abort ends it")
        };
        assert_eq!(outcome, TxOutcome::Withdrawn);
        assert_eq!(bench.queues.is(MODEL_QUEUE), QueueIs::Idle, "disabled");
        assert_eq!(bench.raised.0, 0);
    });
}

/// Whether a chain ended, as the port's transmit fact says it.
fn has_ended<M: MacPlaces, B: Brand<Window = DmaWindow>>(bench: &mut Bench<'_, '_, M, B>) -> bool {
    bench.device().has_ended() == Signal::Raised
}

/// A chain that waits and whose queue raises no edge is taken back at its lifetime and a TU, no
/// sooner: the port names that instant, and says the fact at it.
#[test]
fn a_chain_without_an_edge_is_taken_back_at_its_bound() {
    bench!(|bench| {
        bench.counter.pass(Duration::from_millis(7));
        bench.send::<Station>(QUEUE, FIRST, None, ACKED, 4);
        let (_, lifetime) = contention();
        let whole = u64::from(lifetime.time_units().get() + 1) * 1_024;
        let due = bench
            .counter
            .now()
            .saturating_add(Duration::from_micros(whole));
        assert_eq!(bench.air.deadline(), Some(due));
        bench.counter.pass(Duration::from_micros(whole - 1));
        assert!(!has_ended(bench));
        assert_eq!(bench.end(), Ending::Nothing);
        bench.counter.pass(Duration::from_micros(1));
        assert!(has_ended(bench));
        assert_eq!(bench.end(), Ending::Settled(4, TxOutcome::Withdrawn));
        assert_eq!(bench.queues.is(MODEL_QUEUE), QueueIs::Idle, "disabled");
        assert_eq!(bench.air.deadline(), None);
        let missed = TxCounts {
            edge_missed: 1,
            ..TxCounts::default()
        };
        assert_eq!(bench.air.counts(), missed);
        assert_eq!(bench.raised.0, 0);
    });
}

/// The gate closes over a chain that waits, one on the air and one that has its end: the first
/// comes back at once, the second has its end from the air, and the third is told as it went.
#[test]
fn a_closing_gate_takes_back_what_waits_alone() {
    bench!(|bench| {
        let queues = [QUEUE, Index::constant::<1>(), Index::constant::<2>()];
        for (chain, queue) in (0..).zip(queues) {
            let buffer = queue.read(&Index::<COUNT>::array());
            bench.send::<Station>(queue, buffer, None, ACKED, chain);
        }
        bench.queues.take_on_air(MacTxQueueIndex::One);
        bench.queues.take_on_air(MacTxQueueIndex::Two);
        bench.queues.end(MacTxQueueIndex::Two);
        bench.air.gate_closes();
        assert!(has_ended(bench));
        let Ending::Settled(2, outcome) = bench.end() else {
            panic!("the MAC's own end is the first")
        };
        assert!(is_acked(outcome));
        assert_eq!(bench.end(), Ending::Settled(0, TxOutcome::Withdrawn));
        assert_eq!(bench.end(), Ending::Unsettled, "the second is on the air");
        assert_eq!(bench.end(), Ending::Nothing, "and is asked once");
        assert!(!has_ended(bench));
        bench.queues.end(MacTxQueueIndex::One);
        let Ending::Settled(1, outcome) = bench.end() else {
            panic!("it has its end")
        };
        assert!(is_acked(outcome));
        let closed = TxCounts {
            gate_closed: 1,
            ..TxCounts::default()
        };
        assert_eq!(bench.air.counts(), closed);
        assert_eq!(bench.raised.0, 0);
    });
}

/// A chain found on the air has its end from there. Without one in the longest exchange there is,
/// however often it was looked at, the hardware did what it must not: the radio is stopped.
#[test]
fn a_chain_on_the_air_without_an_end_stops_the_radio() {
    let mut stock = stock!(5);
    for ends in [true, false] {
        bench(&mut stock, |bench| {
            bench.send::<Station>(QUEUE, FIRST, None, ACKED, 4);
            bench.queues.take_on_air(MODEL_QUEUE);
            let due = bench.air.deadline().expect("it is bound");
            bench.counter.pass_to(due);
            assert_eq!(bench.end(), Ending::Unsettled);
            let due = bench.air.deadline().expect("it is bound still");
            bench.counter.pass(Duration::from_millis(5));
            bench.queues.time_out(MODEL_QUEUE);
            assert_eq!(bench.end(), Ending::Unsettled);
            assert_eq!(bench.air.deadline(), Some(due), "an edge moves nothing");
            bench.counter.pass_to(due);
            if ends {
                bench.queues.end(MODEL_QUEUE);
                assert!(matches!(bench.end(), Ending::Settled(4, _)));
                assert_eq!(bench.raised.0, 0);
                return;
            }
            assert_eq!(bench.end(), Ending::Unsettled);
            assert_eq!(bench.raised.0, 1);
            let record = TxAnomalyRecord {
                queue: QUEUE,
                observed: TxAnomaly::NoEnd,
            };
            assert_eq!(bench.air.anomaly(), Some(record));
            assert_eq!(bench.air.deadline(), None, "the reset's from now on");
            assert_eq!(bench.end(), Ending::Nothing);
            bench.air.ended_by_reset(bench.reset);
            let cut = TxOutcome::Indeterminate(IndeterminateCause::Aborted);
            assert_eq!(bench.end(), Ending::Settled(4, cut));
        });
    }
}

#[test]
fn a_queue_is_disabled_by_its_abort_and_not_behind_a_completion() {
    bench!(|bench| {
        bench.send::<Station>(QUEUE, FIRST, None, ACKED, 4);
        let before = bench.queues.disables(MODEL_QUEUE);
        bench.queues.time_out(MODEL_QUEUE);
        assert!(matches!(
            bench.end(),
            Ending::Settled(4, TxOutcome::Withdrawn)
        ));
        assert_eq!(
            bench.queues.disables(MODEL_QUEUE) - before,
            1,
            "the abort's disable alone"
        );
        // The MAC ends a completed chain itself: no write of the queue's control.
        bench.send::<Station>(QUEUE, FIRST, None, ACKED, 5);
        let before = bench.queues.disables(MODEL_QUEUE);
        bench.queues.take_on_air(MODEL_QUEUE);
        bench.queues.end(MODEL_QUEUE);
        assert!(matches!(bench.end(), Ending::Settled(5, _)));
        assert_eq!(bench.queues.disables(MODEL_QUEUE) - before, 0);
    });
}

#[test]
fn a_timeout_edge_once_the_air_took_the_chain_leaves_it_to_its_completion() {
    bench!(|bench| {
        bench.send::<Station>(QUEUE, FIRST, None, ACKED, 5);
        bench.queues.take_on_air(MODEL_QUEUE);
        bench.queues.time_out(MODEL_QUEUE);
        assert_eq!(bench.end(), Ending::Unsettled, "on the air");
        assert_eq!(bench.end(), Ending::Nothing, "its edge is acknowledged");
        assert_eq!(bench.air_is(QUEUE), AirIs::Sending(5));
        bench.queues.end(MODEL_QUEUE);
        let Ending::Settled(5, outcome) = bench.end() else {
            panic!("its completion ends it")
        };
        assert!(is_acked(outcome));
    });
}

/// Nothing is out while no queue has a chain the hardware may hold; one that waits for the air or is
/// on it ends, and is out until it is settled.
#[test]
fn nothing_is_out_only_when_no_queue_holds_a_chain() {
    bench!(|bench| {
        assert!(matches!(bench.air.out(), AirOut::Nothing(_)));
        bench.send::<Station>(QUEUE, FIRST, None, ACKED, 7);
        assert!(matches!(bench.air.out(), AirOut::Ends));
        bench.queues.take_on_air(MODEL_QUEUE);
        assert!(matches!(bench.air.out(), AirOut::Ends), "on the air");
        bench.queues.end(MODEL_QUEUE);
        assert!(matches!(bench.end(), Ending::Settled(7, _)));
        assert!(matches!(bench.air.out(), AirOut::Nothing(_)));
    });
}

#[test]
fn the_reset_ends_every_chain_not_settled_aborted() {
    bench!(|bench| {
        let second = Index::<TX_QUEUES>::constant::<1>();
        bench.send::<Station>(QUEUE, FIRST, None, ACKED, 1);
        bench.send::<Station>(second, Index::constant::<1>(), None, ACKED, 2);
        bench.queues.take_on_air(MacTxQueueIndex::One);
        bench.queues.end(MacTxQueueIndex::One);
        // The second's end is seen and not settled: the MAC alone holds it,
        // and its reset clears it.
        {
            let mut device = bench.device();
            assert!(device.ended().is_some());
        }
        bench.air.ended_by_reset(bench.reset);
        assert_eq!(bench.air_is(QUEUE), AirIs::Ended(1));
        assert_eq!(bench.air_is(second), AirIs::Ended(2));
        let Ending::Settled(1, first) = bench.end() else {
            panic!("settles")
        };
        assert_eq!(first, TxOutcome::Indeterminate(IndeterminateCause::Aborted));
        let Ending::Settled(2, second) = bench.end() else {
            panic!("settles")
        };
        assert_eq!(
            second,
            TxOutcome::Indeterminate(IndeterminateCause::Aborted)
        );
    });
}

/// A start writes the queue as the program of its publication does with the
/// head's interface, the entry of the chain's key and the publication's lifetime and
/// contention. An open chain names entry 0.
#[test]
fn a_start_programs_the_heads_interface_its_keys_entry_and_the_publications_values() {
    let (contention, lifetime) = contention();
    let settings = |interface, entry| MacTxQueueSettings {
        timeout: MacTxTimeout::time_units(lifetime.time_units()),
        scheduler_priority: Pti::from_bits(U32::constant::<1>()),
        packet_priority: Pti::from_bits(U32::constant::<1>()),
        priority_count: MacTxPtiCount::from_bits(U32::constant::<1>()),
        aifsn: MacAifsn::slots(contention.aifsn),
        backoff: MacBackoff::slots(contention.backoff.field::<{ MacBackoff::WIDTH }>()),
        interface,
        key: MacTxKey::entry(MacKeyEntryIndex::new(entry).expect("an entry of the table")),
    };
    let first = ChainKey::Pairwise(PairwiseAt::at(Index::<1>::FIRST));
    let group = ChainKey::Group(GroupAt::at(Index::<2>::constant::<1>()));
    bench!(|bench| {
        let end = |bench: &mut Bench<'_, '_, _, _>| {
            bench.queues.take_on_air(MODEL_QUEUE);
            bench.queues.end(MODEL_QUEUE);
            assert!(matches!(bench.end(), Ending::Settled(1, _)));
        };
        // The words' other fields are what a chain before left in them: one and the same before
        // each that is compared.
        let before = |bench: &mut Bench<'_, '_, _, _>| {
            bench.send::<Station>(QUEUE, FIRST, None, ACKED, 1);
            end(bench);
        };
        let mut words = Vec::new();
        for (role, key, entry) in [
            (VifRole::AccessPoint, Some(KEY), 9),
            (VifRole::Station, None, 0),
            (VifRole::AccessPoint, Some(group), 3),
            (VifRole::Station, Some(first), 4),
            (VifRole::AccessPoint, None, 0),
            (VifRole::Station, Some(group), 1),
        ] {
            before(bench);
            let written = bench.written(|bench| match role {
                VifRole::Station => {
                    bench.send::<Station>(QUEUE, FIRST, key, ACKED, 1);
                }
                VifRole::AccessPoint => {
                    bench.send::<AccessPoint>(QUEUE, FIRST, key, ACKED, 1);
                }
            });
            end(bench);
            let psdu = TxPsdu::<BYTES>::of(Length::constant::<24>(), mic(sealed(key)));
            let program = minting(|on| {
                let ppdu = acked(on, RATE);
                program::single(ppdu, psdu).program(
                    protection(1),
                    settings(interface(role), entry),
                    bench.powers,
                )
            });
            before(bench);
            let expected = bench.written(|bench| {
                bench
                    .mac
                    .start_chain_tx(MODEL_QUEUE, bench.installation, FIRST, program);
            });
            assert_eq!(written, expected, "{role:?} {key:?}");
            assert!(
                !words.contains(&written),
                "the interface and the entry are in the words"
            );
            words.push(written);
        }
    });
}

/// A draw that counts from its start is written with the slots that the MAC has counted by then: 170 us behind the
/// read of the end, 234 behind the MAC's wait for the answer, and 22 slots of 9 us without the AIFS of 37. Where another
/// sent since that end the MAC counts anew behind it, and the draw is written alone, and so behind the MAC's reset.
#[test]
fn a_draw_that_counts_from_its_start_is_written_with_what_has_passed() {
    #[derive(Clone, Copy)]
    enum Behind {
        ItsEnd,
        /// Another's shortest frame lies between the end and the start.
        Another,
        Reset,
    }
    let set = SupportedEdca::<ModelCaps>::new(EdcaParameterSet::WMM_DEFAULT)
        .expect("the standard's defaults fit");
    let best_effort = WmmAccessCategory::BestEffort;
    let failed = set.widened(best_effort, set.least(best_effort));
    let drawn = |window, draw, counts| Contention {
        counts,
        ..set.contention(best_effort, window, BackoffDraw(draw))
    };
    bench!(|bench| {
        let mut written = |contention: Contention<ModelCaps>, behind: Behind| {
            bench.send::<Station>(QUEUE, FIRST, None, ACKED, 1);
            bench.queues.take_on_air(MODEL_QUEUE);
            match behind {
                Behind::Reset => {
                    bench.queues.reset();
                    bench.air.ended_by_reset(bench.reset);
                }
                Behind::ItsEnd | Behind::Another => bench.queues.end(MODEL_QUEUE),
            }
            assert!(matches!(bench.end(), Ending::Settled(1, _)));
            bench.counter.pass(Duration::from_micros(170));
            if let Behind::Another = behind {
                bench.queues.another_sends(28);
            }
            let written = bench.written(|bench| {
                let laid = bench.lay::<Station>(FIRST, None, Length::constant::<24>());
                minting(|on| {
                    let ppdu = acked(on, RATE);
                    bench.linked(QUEUE, |rooms, free| {
                        let linked = free.link_single(given(rooms, (FIRST, laid)), &ppdu);
                        let (_, lifetime) = self::contention();
                        linked.start(1, protection(1), None, contention, lifetime);
                    });
                });
            });
            bench.queues.take_on_air(MODEL_QUEUE);
            bench.queues.end(MODEL_QUEUE);
            assert!(matches!(bench.end(), Ending::Settled(1, _)));
            written
        };
        let repeat = written(drawn(failed, 5, CountsFrom::Start), Behind::ItsEnd);
        let wide = set.widened(best_effort, failed);
        assert_eq!(
            repeat,
            written(drawn(wide, 22 + 5, CountsFrom::Idle), Behind::ItsEnd)
        );
        let alone = written(drawn(failed, 5, CountsFrom::Idle), Behind::ItsEnd);
        assert_ne!(repeat, alone);
        for behind in [Behind::Reset, Behind::Another] {
            assert_eq!(alone, written(drawn(failed, 5, CountsFrom::Start), behind));
        }
        // What was sent before the end is none of the next start's.
        assert_eq!(
            repeat,
            written(drawn(failed, 5, CountsFrom::Start), Behind::ItsEnd)
        );
    });
}

/// An HE single goes in the S-MPDU container, which its entry names before
/// the queue is started; the same buffer's next frame at a non-HT rate in
/// the plain one.
#[test]
fn a_singles_entry_names_its_formats_container() {
    bench!(|bench| {
        for (chain, rate, s_mpdu) in [(1, he_rate(), true), (2, RATE, false)] {
            minting(|on| {
                let ppdu = acked(on, rate);
                bench.send_ppdu::<Station>(QUEUE, FIRST, None, ppdu, chain);
            });
            assert_eq!(bench.frame(FIRST), (0, 0, s_mpdu, None), "{rate:?}");
            bench.queues.take_on_air(MODEL_QUEUE);
            bench.queues.end(MODEL_QUEUE);
            let (Ending::Settled(ended, outcome), at) = bench.end_and_rate() else {
                panic!("the chain settles")
            };
            assert_eq!(ended, chain);
            assert!(matches!(outcome, TxOutcome::Ended(SingleEnd::Delivered(_))));
            assert_eq!(at, Some(rate));
        }
    });
}

/// The spacing of the aggregates below: 52 octets at their rate.
const SPACING: MinimumMpduStartSpacing = MinimumMpduStartSpacing::Us8;

/// Three frames in buffers of no order. The first, 34 octets with its FCS,
/// takes 40 with its delimiter and padding and so three empty delimiters;
/// the second, 61, passes the minimum; the last takes nothing after it. The
/// program holds the sum, 52 + 68 + 32, and the frames.
#[test]
fn an_aggregate_is_linked_in_the_books_order_and_told_whole_to_its_program() {
    bench!(|bench| {
        let [a, b, c] = [2, 0, 3].map(|at| Index::<COUNT>::new(at).expect("a buffer"));
        let frames = [(a, 30), (b, 57), (c, 24)];
        let send = |bench: &mut Bench<'_, '_, _, _>| {
            bench.send_aggregate::<AccessPoint, 3>(QUEUE, frames, None, SPACING, 9);
        };
        send(bench);
        assert_eq!(bench.frame(a), (3, 3, false, Some(b)));
        assert_eq!(bench.frame(b), (0, 0, false, Some(c)));
        assert_eq!(bench.frame(c), (0, 0, false, None));
        assert_eq!(bench.queues.is(MODEL_QUEUE), QueueIs::Published);
        assert_eq!(bench.queues.publications(MODEL_QUEUE), 1);
        assert_eq!(bench.air_is(QUEUE), AirIs::Sending(9));
        assert_programmed(bench, send, (a, MacInterface::AccessPoint, 0), (152, 3), 9);
    });
}

/// The chain `chain` on [`QUEUE`] ended and sent again by `send`: the start
/// writes what the program of an aggregate of `octets` and `count` frames
/// does, headed by the buffer, the interface and the key's entry of `head`.
fn assert_programmed<M: MacPlaces, B: Brand<Window = DmaWindow>>(
    bench: &mut Bench<'_, '_, M, B>,
    send: impl Fn(&mut Bench<'_, '_, M, B>),
    (head, interface, entry): (Index<COUNT>, MacInterface, usize),
    (octets, count): (u32, usize),
    chain: Chain,
) {
    let end = |bench: &mut Bench<'_, '_, M, B>| {
        bench.queues.take_on_air(MODEL_QUEUE);
        bench.queues.end(MODEL_QUEUE);
        assert!(matches!(bench.end(), Ending::Aggregate(ended, _) if ended == chain));
    };
    end(bench);
    let written = bench.written(&send);
    end(bench);
    let (contention, lifetime) = contention();
    let rest = Length::<{ COUNT - 1 }>::new(count - 1).expect("the buffers hold them");
    let key = MacKeyEntryIndex::new(entry).expect("an entry of the table");
    let ampdu = Ampdu {
        octets: PsduOctets::new(octets),
        count: MacTxDescriptorCount::of_head_and(rest),
    };
    let program = minting(|on| {
        let ppdu = burst(on, burst_rate(), SPACING);
        let settings = settings(contention, lifetime, interface, key, None);
        program::burst(&ppdu)
            .of(ampdu)
            .program(protection(chain), settings, bench.powers)
    });
    let expected = bench.written(|bench| {
        bench
            .mac
            .start_chain_tx(MODEL_QUEUE, bench.installation, head, program);
    });
    assert_eq!(written, expected);
}

/// A stopped radio's device settles the chain that the MAC's reset ended, and says that there is
/// one until it is settled. It has no free queue, and asks the MAC for nothing.
#[test]
fn a_stopped_radios_device_settles_and_starts_nothing() {
    bench!(|bench| {
        let stopped = |bench: &mut Bench<'_, '_, _, _>| {
            let mut device = bench.device();
            device.mac = TxMac::Stopped;
            let said = device.has_ended();
            let free = device.free(QUEUE).is_some();
            let settled = device
                .ended()
                .and_then(Ended::settle)
                .map(|settled| settled.chain);
            (said, free, settled)
        };
        bench.send::<Station>(QUEUE, FIRST, None, ACKED, 7);
        assert_eq!(bench.device().has_ended(), Signal::Quiet, "on its way");
        bench.air.ended_by_reset(bench.reset);
        let before = bench.log.accesses().len();
        assert_eq!(stopped(bench), (Signal::Raised, false, Some(7)));
        assert_eq!(stopped(bench), (Signal::Quiet, false, None));
        assert_eq!(bench.log.accesses().len(), before, "no register is touched");
    });
}

/// A chain made ready behind another touches no register, and starts as one that is published there and
/// then, word for word. What the MAC says of the one ahead is read whole before the first of them, for
/// they are the same queue's.
#[test]
fn a_ready_chain_starts_as_a_published_one_behind_all_that_is_said_of_the_first() {
    bench!(|bench| {
        let second = Index::constant::<1>();
        let end = |bench: &mut Bench<'_, '_, _, _>| {
            bench.queues.take_on_air(MODEL_QUEUE);
            bench.queues.end(MODEL_QUEUE);
        };
        let send = |bench: &mut Bench<'_, '_, _, _>| {
            bench.send::<AccessPoint>(QUEUE, second, Some(KEY), ACKED, 8);
        };
        bench.send::<Station>(QUEUE, FIRST, None, ACKED, 7);
        end(bench);
        assert!(matches!(bench.end(), Ending::Settled(7, _)));
        let before = bench.log.accesses().len();
        send(bench);
        let published = bench.log.accesses().split_off(before);
        end(bench);
        assert!(matches!(bench.end(), Ending::Settled(8, _)));

        bench.send::<Station>(QUEUE, FIRST, None, ACKED, 7);
        let laid = bench.lay::<AccessPoint>(second, Some(KEY), Length::constant::<24>());
        let mut rooms = core::mem::take(bench.rooms);
        let before = bench.log.accesses().len();
        minting(|on| {
            let mut device = bench.device();
            let behind = device.behind(QUEUE).expect("a chain is out");
            let linked = behind.link_single(given(&mut rooms, (second, laid)), &acked(on, RATE));
            linked.rest(8, protection(8), Some(KEY));
            assert_eq!(device.ready_is(QUEUE), Some(8));
        });
        *bench.rooms = rooms;
        assert_eq!(bench.log.accesses().len(), before, "no register is touched");
        assert_eq!(bench.air_is(QUEUE), AirIs::Sending(7));

        end(bench);
        let (contention, lifetime) = contention();
        let log = bench.log;
        let mut device = bench.device();
        let settled = device.ended().and_then(Ended::settle).expect("it ended");
        let read = log.accesses().len();
        assert_eq!(settled.chain, 7);
        assert!(matches!(
            settled.sent,
            Sent::Single { outcome, .. } if is_acked(outcome)
        ));
        settled
            .next
            .expect("one is ready")
            .start(contention, lifetime);
        let started = log.accesses().split_off(read);
        assert!(
            started == published,
            "the start alone, and no word of the end"
        );
        assert_eq!(bench.air_is(QUEUE), AirIs::Sending(8));
        assert_eq!(bench.device().ready_is(QUEUE), None);
        end(bench);
        assert!(matches!(bench.end(), Ending::Settled(8, _)));
    });
}

/// The transmit fact stands from a chain's end to its settlement, however often it is asked.
#[test]
fn an_ended_chain_is_said_until_it_is_settled() {
    bench!(|bench| {
        assert_eq!(bench.device().has_ended(), Signal::Quiet);
        assert_eq!(
            bench.reads(),
            0,
            "with nothing on the air the MAC is not asked"
        );
        bench.send::<Station>(QUEUE, FIRST, None, ACKED, 7);
        bench.queues.take_on_air(MODEL_QUEUE);
        assert_eq!(bench.device().has_ended(), Signal::Quiet);
        bench.queues.end(MODEL_QUEUE);
        for _ in 0..2 {
            assert_eq!(bench.device().has_ended(), Signal::Raised);
        }
        assert!(matches!(bench.end(), Ending::Settled(7, _)));
        assert_eq!(bench.device().has_ended(), Signal::Quiet);
    });
}

/// A protected frame's MIC is in its subframe: 44 octets, the MIC's eight
/// and the FCS's four, sixty with the delimiter.
#[test]
fn an_aggregates_length_holds_the_mic_the_mac_appends() {
    bench!(|bench| {
        let second = Index::constant::<1>();
        let send = |bench: &mut Bench<'_, '_, _, _>| {
            let frames = [(FIRST, 44), (second, 44)];
            bench.send_aggregate::<Station, 2>(QUEUE, frames, Some(KEY), SPACING, 1);
        };
        send(bench);
        assert_eq!(bench.frame(FIRST), (0, 0, false, Some(second)));
        assert_programmed(bench, send, (FIRST, MacInterface::Station, 4), (120, 2), 1);
    });
}

/// A frame that waits is lent while a chain is on the air, as long as it was laid
/// and not the room its MIC and FCS go in; the MAC is written nothing, and the
/// frame on the air is as it was.
#[test]
fn a_waiting_frame_is_lent_at_its_length_while_a_chain_is_on_the_air() {
    bench!(|bench| {
        let second = Index::constant::<1>();
        bench.send::<Station>(QUEUE, FIRST, None, ACKED, 7);
        bench.queues.take_on_air(MODEL_QUEUE);
        let laid = {
            let length = Length::constant::<30>();
            bench.lay::<Station>(second, None, length)
        };
        let written = bench.written(|bench| {
            let mut rooms = core::mem::take(bench.rooms);
            bench
                .device()
                .rewrite((second, laid), &mut rooms[1], |mpdu| {
                    assert_eq!(mpdu, [0x5a; 30]);
                    mpdu.fill(0xa5);
                });
            *bench.rooms = rooms;
        });
        assert!(written.is_empty());
        let rewritten = bench.rooms[1].octets();
        assert_eq!(rewritten[..30], [0xa5; 30]);
        assert!(!rewritten[30..].contains(&0xa5));
        assert_eq!(bench.rooms[0].octets()[..24], [0x5a; 24]);
        assert_eq!(bench.air_is(QUEUE), AirIs::Sending(7));
    });
}

/// Frames that go again without a lay between are linked anew: nothing of
/// the chain they went in is left in an entry or a link word, whether a
/// frame becomes the last of an aggregate or goes alone.
#[test]
fn a_kept_frame_is_linked_anew_without_the_delimiters_and_the_link_it_had() {
    bench!(|bench| {
        let second = Index::constant::<1>();
        let laid = {
            [FIRST, second].map(|at| {
                let length = Length::constant::<24>();
                (at, bench.lay::<Station>(at, None, length))
            })
        };
        let end = |bench: &mut Bench<'_, '_, _, _>, chain| {
            bench.queues.take_on_air(MODEL_QUEUE);
            bench.queues.end(MODEL_QUEUE);
            assert!(matches!(bench.end(), Ending::Aggregate(ended, _) if ended == chain));
        };
        bench.start_aggregate(QUEUE, laid, None, SPACING, 1);
        assert_eq!(bench.frame(FIRST), (5, 5, false, Some(second)));
        assert_eq!(bench.frame(second), (0, 0, false, None));
        end(bench, 1);

        let [first, last] = laid;
        bench.start_aggregate(QUEUE, [last, first], None, SPACING, 2);
        assert_eq!(bench.frame(second), (5, 5, false, Some(FIRST)));
        assert_eq!(bench.frame(FIRST), (0, 0, false, None));
        end(bench, 2);

        let (contention, lifetime) = contention();
        bench.linked(QUEUE, |rooms, free| {
            minting(|on| {
                let alone = acked(on, RATE);
                free.link_single(given(rooms, last), &alone).start(
                    3,
                    protection(3),
                    None,
                    contention,
                    lifetime,
                );
            });
        });
        assert_eq!(bench.frame(second), (0, 0, false, None));
    });
}

/// An aggregate's ends through the queue: a completion no BlockAck answered,
/// a timeout edge before the air took it, an anomaly the reset ends.
#[test]
fn an_aggregate_ends_as_its_queue_says() {
    bench!(|bench| {
        let frames = [(FIRST, 24), (Index::constant::<1>(), 24)];
        let send = |bench: &mut Bench<'_, '_, _, _>, chain| {
            bench.send_aggregate::<Station, 2>(QUEUE, frames, None, SPACING, chain);
        };
        send(bench, 1);
        bench.queues.take_on_air(MODEL_QUEUE);
        bench.queues.end(MODEL_QUEUE);
        assert_eq!(
            bench.end(),
            Ending::Aggregate(1, TxOutcome::Ended(AggregateEnd::AckTimeout))
        );
        assert_eq!(bench.air_is(QUEUE), AirIs::Free);

        send(bench, 2);
        bench.queues.time_out(MODEL_QUEUE);
        assert_eq!(bench.end(), Ending::Aggregate(2, TxOutcome::Withdrawn));
        assert_eq!(bench.air_is(QUEUE), AirIs::Free);

        send(bench, 3);
        let refused = status(4, 16);
        bench.queues.take_on_air(MODEL_QUEUE);
        bench.queues.end_with(MODEL_QUEUE, refused.0, refused.1);
        assert_eq!(bench.end(), Ending::Unsettled);
        assert_eq!(bench.raised.0, 1);
        bench.air.ended_by_reset(bench.reset);
        assert_eq!(
            bench.end(),
            Ending::Aggregate(3, TxOutcome::Indeterminate(IndeterminateCause::Aborted))
        );
    });
}

/// An aggregate that loses its slot to another queue comes back unsent, its queue free for the
/// next, and the winner keeps its chain.
#[test]
fn an_aggregate_that_lost_its_slot_to_another_queue_comes_back_unsent() {
    bench!(|bench| {
        let (winner, loser) = (QUEUE, Index::constant::<2>());
        bench.send::<Station>(winner, FIRST, None, ACKED, 1);
        let frames = [(Index::constant::<1>(), 24), (Index::constant::<2>(), 24)];
        bench.send_aggregate::<Station, 2>(loser, frames, None, SPACING, 2);
        bench.queues.take_on_air(MODEL_QUEUE);
        bench.queues.collide(MacTxQueueIndex::Two);
        assert_eq!(
            bench.end(),
            Ending::Aggregate(2, TxOutcome::Ended(AggregateEnd::ContentionLimit))
        );
        assert_eq!(bench.queues.is(MacTxQueueIndex::Two), QueueIs::Idle);
        assert_eq!(bench.air_is(loser), AirIs::Free);
        assert_eq!(bench.end(), Ending::Nothing, "given once");
        assert_eq!(bench.air_is(winner), AirIs::Sending(1));
        assert_eq!(bench.raised.0, 0, "no anomaly");
    });
}

/// Every kind of end reads as an aggregate's; only a chain that went out and
/// whose BlockAck came is delivered, with its window.
#[test]
fn an_aggregate_is_delivered_by_its_block_ack_alone() {
    let snr = MacAckLevel::from_bits_model(27);
    let tx = MacTxCompletionObservation::new_model(MacTxCompletionStatus::Success)
        .with_ack_level_model(snr);
    let came = Some(MacTxBlockAck {
        starting_sequence: U32::constant::<4_093>(),
        bitmap: 0b1011,
    });
    let end = |is, block_ack| aggregate_outcome(is, &MacTxBlockAckCompletion { tx, block_ack });
    let lost = TxOutcome::Ended(AggregateEnd::AckTimeout);
    assert_eq!(
        end(EndIs::Sent, came),
        TxOutcome::Ended(AggregateEnd::Delivered {
            report: BlockAckReport::new(
                SequenceNumber::new(4_093).expect("a sequence number"),
                0b1011
            ),
            ack: ResponseSnr(snr),
        })
    );
    assert_eq!(end(EndIs::Sent, None), lost);
    assert_eq!(end(EndIs::AckTimeout, came), lost);
    assert_eq!(
        end(EndIs::CtsTimeout, came),
        TxOutcome::Ended(AggregateEnd::CtsTimeout)
    );
    assert_eq!(
        end(EndIs::NotSent, came),
        TxOutcome::Ended(AggregateEnd::ContentionLimit)
    );
    assert_eq!(
        end(EndIs::KeyRefused, came),
        TxOutcome::Indeterminate(IndeterminateCause::KeyRefused)
    );
    assert_eq!(
        end(EndIs::Aborted, came),
        TxOutcome::Indeterminate(IndeterminateCause::Aborted)
    );
}

/// The level of a response over the noise that the driver takes reads as a signed number of dB,
/// below that noise too.
#[test]
fn the_ratio_of_a_response_is_signed() {
    for (level, db) in [(0xe6, 70), (0xa0, 0), (0x8b, -21)] {
        let snr = ResponseSnr(MacAckLevel::from_bits_model(level));
        let sample = SnrSample::Measured(Snr::new(db));
        assert_eq!(AckSnr::snr_sample(&snr), sample);
        assert_eq!(BlockAckSnr::snr_sample(&snr), sample);
    }
}
