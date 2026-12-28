//! The receiver's receive port over its ring: the keeper as the level task
//! of line 20 (P3), the queues and latches between it and the radio task,
//! and the types the driver crate's operations run over.

use core::sync::atomic::AtomicU32;

use oer_ip_espressif_wifi_mac_block::receive::Standing;
use oer_ip_espressif_wifi_mac_receive_order::{Cursor, Pointer, Stray};
use oer_portable_machine_mmio::LayoutWord;
use oer_portable_memory_dma::arena::{Handle, HandleSet};
use oer_portable_memory_hand_over::{
    Latch,
    exchange::{Answering, Asked, Asking, Exchange},
};
use oer_portable_memory_placement::{Occupied, Right, pinned};
use oer_portable_values_bounded::Index;
use oer_protocols_ieee80211_contracts_lower_mac::Rest as PortRest;
use oer_soc_espressif_esp32s31_composition::Esp32s31;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::{
    self as port, HalRing, Indication, KeeperOutcome, KeeperRecord, Orders, ReceiveQueues,
    server::{KeeperParts, LevelServer},
};
use oer_soc_espressif_esp32s31_hal::layouts::WifiRxDmaDescriptorControl;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::WifiRxDmaRegisters;
use oer_soc_espressif_esp32s31_hal::system::platform::{LinePend, TaskControl};
use oer_soc_espressif_family_interrupt_table::Pend;
use oer_soc_espressif_family_platform_executor::{
    LevelLine, LevelRaise, OwnLevel, Resting, Running as LevelRunning,
};

use crate::image::{
    BYTES, COPY, KeeperTask, OfQuestion, OfQueues, RING, RadioTask, RingRx, WakeToken, WifiIrq,
};

/// The long places a chain is joined into.
pub(crate) const LONG: usize = 2;
/// The words of the ring's state: its standing's four and one a descriptor.
pub(crate) const REPORT: usize = 2 * RING + 6;

/// The ring as the HAL publishes it to the port.
pub(crate) type PortRing = HalRing<RingRx, BYTES, RING, WifiRxDmaRegisters>;
/// The ring as its keeper serves it: the port's, each service stamped.
pub(crate) type KeeperRing = Stamped;
/// The pend of the radio task below the keeper, from the keeper's task: a
/// datum its start carries.
pub(crate) type RadioFromKeeper = Pend<RadioTask, KeeperTask, WakeToken, LinePend<'static, 17>, 0>;
/// The keeper's raise of the radio task below it, made in its future.
pub(crate) type KeeperRaise =
    LevelRaise<Esp32s31, RadioTask, KeeperTask, WakeToken, LinePend<'static, 17>>;

/// The keeper's line's pend by the MAC handler above it, with its witness.
pub(crate) type KeeperPend = Pend<KeeperTask, WifiIrq, RadioTask, LinePend<'static, 20>, 0>;
/// What the keeper is started with.
pub(crate) type KeeperStart =
    port::KeeperStart<KeeperRing, RadioFromKeeper, COPY, COPY, RING, LONG>;
/// What the keeper's end gives back.
pub(crate) type KeeperEnd = port::KeeperEnd<KeeperRing, RadioFromKeeper, COPY, COPY, RING, LONG>;

/// Where the two lie as they cross the level.
pub(crate) type KeeperPlaces =
    port::server::KeeperPlaces<KeeperRing, RadioFromKeeper, COPY, COPY, RING, LONG>;

pub(crate) type KeeperRun = impl core::future::Future<Output = Occupied<'static, KeeperEnd>>;

oer_soc_espressif_family_platform_executor::level_task! {
    pub(crate) KeeperLevel: KeeperTask, Esp32s31 {
        start: Occupied<'static, KeeperStart>,
        future: KeeperRun,
        output: Occupied<'static, KeeperEnd>,
    } = keeper_future;
}

/// The keeper's future: the driver crate's keeper over the HAL's ring, pinned
/// where it is made; each poll of it stamped by the probe.
#[define_opaque(KeeperRun)]
fn keeper_future(start: Occupied<'static, KeeperStart>, own: OwnLevel) -> KeeperRun {
    async move {
        // The keeper's raise of the radio task: made here, from its own level
        // (made by its entry) and the pend its start carries.
        pinned!(mut keeper = port::keep(start, |pend| KeeperRaise::new(own, pend)));
        // `Ready` is handed on, so the keeper is not polled after its end.
        core::future::poll_fn(|cx| {
            let entered = stamps::entered(oer_portable_machine_riscv::cycle32);
            let polled = keeper.as_mut().poll(cx);
            stamps::polled(entered, oer_portable_machine_riscv::cycle32());
            polled
        })
        .await
    }
}

oer_soc_espressif_family_contracts_layout::uncached_static! {
    /// The most units one service took since the last window began: what the ring
    /// held completed at its start. A chain counts as one, though it holds more
    /// places. Written by the keeper, taken by the radio task's window, on hart 0.
    static MOST_TAKEN: AtomicU32 = AtomicU32::new(0), shared, in "most_taken";
}

/// The fewest places of the ring that held no completed unit at a service's
/// start since the last call, and the count begun anew.
pub(crate) fn least_free() -> u8 {
    // ORDERING: Relaxed: the keeper writes it on this hart, and nothing is published with it.
    let most = MOST_TAKEN
        .shared()
        .swap(0, core::sync::atomic::Ordering::Relaxed);
    let ring = u32::try_from(RING).unwrap_or(u32::MAX);
    u8::try_from(ring.saturating_sub(most)).unwrap_or(u8::MAX)
}

/// The port's ring, each of its services stamped for the probe's record, and
/// the probe's question of the ring's state answered before the service that
/// finds it.
pub(crate) struct Stamped {
    ring: PortRing,
    question: StateAnswers,
}

impl Stamped {
    /// The port's ring, stamped, with the answerer's end of the question.
    pub(crate) const fn new(ring: PortRing, question: StateAnswers) -> Self {
        Self { ring, question }
    }

    /// The question of the ring's state, when one is out, answered: before the
    /// service, so that the answer shows what the question found. Out of line:
    /// the keeper's hot entry holds no more of the probe than this call.
    #[cold]
    #[inline(never)]
    fn tell(&mut self) {
        if let Some(reply) = self.question.try_next() {
            let ring = self.ring.ring();
            reply.give(words(ring.standing(), ring.descriptor_controls()));
        }
    }

    /// The ring's place and the answerer's end, given back.
    pub(crate) fn into_parts(
        self,
    ) -> (
        oer_portable_memory_placement::Occupied<'static, crate::image::Ring>,
        StateAnswers,
    ) {
        (self.ring.into_ring(), self.question)
    }
}

impl port::KeeperRing for Stamped {
    type Enabled = <PortRing as port::KeeperRing>::Enabled;
    type Edge = <PortRing as port::KeeperRing>::Edge;
    type Spares = <PortRing as port::KeeperRing>::Spares;
    type Control = <PortRing as port::KeeperRing>::Control;
    const DESCRIPTORS: usize = <PortRing as port::KeeperRing>::DESCRIPTORS;

    fn stop(&mut self, enabled: Self::Enabled) -> Self::Edge {
        self.ring.stop(enabled)
    }

    // As hot as the entry that calls it and the ring's service that it stamps.
    #[oer_portable_memory_hot::uncached]
    fn serve<const L: usize, const LONGEST: usize, const DOWN: usize, const PLACES_: usize>(
        &mut self,
        ends: &mut oer_soc_espressif_family_radio_ieee80211_receive_keeper::Ends<
            'static,
            'static,
            Self::Spares,
            L,
            LONGEST,
            DOWN,
            PLACES_,
        >,
    ) -> port::Service<Self::Control> {
        self.tell();
        let cause = stamps::take_cause();
        let began = oer_portable_machine_riscv::cycle32();
        let spares = ends.spares.resting();
        let service = self.ring.serve(ends);
        // ORDERING: Relaxed: see `least_free`, which takes it on this hart.
        MOST_TAKEN.shared().fetch_max(
            service.served.rebound.saturating_add(service.served.joined),
            core::sync::atomic::Ordering::Relaxed,
        );
        stamps::served(
            cause,
            began,
            oer_portable_machine_riscv::cycle32(),
            spares,
            service.served.rebound,
            service.served.joined,
        );
        service
    }
}

/// The probe's record of the keeper's run, by its stamps: each poll of the
/// keeper's future from its first statement to its return, each service
/// around the ring's `serve`, and the MAC handler's stamps they are read
/// against. Each word is written by one context and taken by the radio
/// task's window, on hart 0.
pub(crate) mod stamps {
    use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

    use oer_portable_machine_riscv::HartCycles;
    use oer_portable_values_counter::{Reading, Ticks};

    use crate::cells::{Between, Longest, Sum};
    use crate::stamp::{LongStamp, Stamp, held};

    /// The words, all of them: the keeper's service writes them without the cache.
    struct Kept {
        // The MAC handler's: its first entry since the last service, and the last
        // statement of its last entry with a receive cause.
        cause: Stamp,
        exit: Stamp,
        // The first entry with `Auxiliary` alone since the last entry with
        // `RxSuccess`, which the MAC handler alone reaches, and the spans from it to
        // that next entry: minutes may lie between the two.
        auxiliary: LongStamp,
        spans: Between,
        // The last service of the poll in progress: its cycles and units.
        service: Longest,
        rebound: AtomicU32,
        joined: AtomicU32,
        // The record, since the last take.
        serving: AtomicU32,
        units: AtomicU32,
        serving_cycles: Sum,
        exchange_poll: Longest,
        exchange_service: Longest,
        join_poll: Longest,
        join_service: Longest,
        empty: AtomicU32,
        empty_cycles: Sum,
        empty_longest: Longest,
        wait_longest: Longest,
        gaps: Between,
        least_spares: AtomicU32,
    }

    oer_soc_espressif_family_contracts_layout::uncached_static! {
        static KEPT: Kept = Kept {
            cause: Stamp::new(),
            exit: Stamp::new(),
            auxiliary: LongStamp::new(),
            spans: Between::new(),
            service: Longest::new(),
            rebound: AtomicU32::new(0),
            joined: AtomicU32::new(0),
            serving: AtomicU32::new(0),
            units: AtomicU32::new(0),
            serving_cycles: Sum::new(),
            exchange_poll: Longest::new(),
            exchange_service: Longest::new(),
            join_poll: Longest::new(),
            join_service: Longest::new(),
            empty: AtomicU32::new(0),
            empty_cycles: Sum::new(),
            empty_longest: Longest::new(),
            wait_longest: Longest::new(),
            gaps: Between::new(),
            least_spares: AtomicU32::new(u32::MAX),
        }, shared, in "keeper_stamps";
    }

    // ORDERING: Relaxed throughout: each word is the probe's diagnostic,
    // written by the MAC handler (P4) or the keeper (P3) and taken by the
    // radio task (P2) on the same hart, a preemption apart; it publishes no
    // data with it.

    /// The first statement of a MAC handler's entry whose STATUS sample held
    /// `RxSuccess`: the cause of the units the next service serves, kept
    /// until that service takes it. An entry with `Auxiliary` alone stamps
    /// nothing, and a unit an `Auxiliary` entry served before its
    /// `RxSuccess` entry is not timed: the empty service after that entry
    /// takes the stamp.
    pub(crate) fn cause(at: Reading<HartCycles, u64>) {
        let kept = KEPT.shared();
        kept.cause.keep(at.low());
        if let Some(auxiliary) = kept.auxiliary.take() {
            kept.spans.with(held(at.since(auxiliary)));
        }
    }

    /// The first statement of a MAC handler's entry whose STATUS sample held
    /// `Auxiliary` without `RxSuccess`: kept, if none is, until the next
    /// entry with `RxSuccess`, which takes the span from it.
    pub(crate) fn auxiliary(at: Reading<HartCycles, u64>) {
        let kept = KEPT.shared();
        kept.auxiliary.keep(at);
    }

    /// The cause kept for the service about to begin: taken before its
    /// first count, so that an entry during the service stamps the next.
    pub(crate) fn take_cause() -> Option<Reading<HartCycles>> {
        let kept = KEPT.shared();
        kept.cause.take()
    }

    /// The spans from an entry with `Auxiliary` alone to the next entry
    /// with `RxSuccess` since the last take, emptied.
    pub(crate) fn take_spans() -> oer_hil_services_radio_pair::Spans {
        let kept = KEPT.shared();
        kept.spans.take()
    }

    /// The last statement of a MAC handler's entry with a receive cause, which pends
    /// the keeper: the gap to its poll is short of the counter's word. An entry with none
    /// pends nobody, and the next poll may be minutes away.
    pub(crate) fn exit(at: Reading<HartCycles>) {
        let kept = KEPT.shared();
        kept.exit.set(at);
    }

    /// The keeper's poll's first statement, `now` its reading: the gap from the last
    /// statement of the handler's last entry with a receive cause, if one is kept.
    pub(crate) fn entered(now: impl FnOnce() -> Reading<HartCycles>) -> Reading<HartCycles> {
        let kept = KEPT.shared();
        // The exit first: a handler that enters between the two leaves an exit for the next
        // poll, and never one later than the reading.
        let exit = kept.exit.take();
        let at = now();
        if let Some(exit) = exit {
            kept.gaps.with(at.since(exit));
        }
        kept.service.set(Ticks::ZERO);
        kept.rebound.store(0, Relaxed);
        kept.joined.store(0, Relaxed);
        at
    }

    /// One service, from `began` to `ended`, with `spares` in the keeper's
    /// queue at its start and what it served; `cause` is the stamp taken
    /// before `began` ([`take_cause`]), if one was kept.
    pub(crate) fn served(
        cause: Option<Reading<HartCycles>>,
        began: Reading<HartCycles>,
        ended: Reading<HartCycles>,
        spares: usize,
        rebound: u32,
        joined: u32,
    ) {
        let kept = KEPT.shared();
        kept.service.set(ended.since(began));
        kept.rebound.store(rebound, Relaxed);
        kept.joined.store(joined, Relaxed);
        kept.least_spares
            .fetch_min(u32::try_from(spares).unwrap_or(u32::MAX), Relaxed);
        if let Some(cause) = cause
            && rebound.saturating_add(joined) != 0
        {
            kept.wait_longest.with(began.since(cause));
        }
    }

    /// The keeper's poll that began at `entered` returned at `returned`.
    pub(crate) fn polled(entered: Reading<HartCycles>, returned: Reading<HartCycles>) {
        let kept = KEPT.shared();
        // A handler's exit written during this poll preempted it: the next
        // poll does not follow it, so it is no gap.
        let _preempted = kept.exit.take();
        let poll = returned.since(entered);
        let service = kept.service.get();
        let (rebound, joined) = (kept.rebound.load(Relaxed), kept.joined.load(Relaxed));
        let units = rebound.saturating_add(joined);
        if units == 0 {
            kept.empty.fetch_add(1, Relaxed);
            kept.empty_cycles.with(poll);
            kept.empty_longest.with(poll);
            return;
        }
        kept.serving.fetch_add(1, Relaxed);
        add(&kept.units, units);
        kept.serving_cycles.with(poll);
        let longest = if joined != 0 {
            Some((&kept.join_poll, &kept.join_service))
        } else if rebound == 1 {
            Some((&kept.exchange_poll, &kept.exchange_service))
        } else {
            // More than one unit rebound: counted, no longest of one.
            None
        };
        if let Some((longest_poll, longest_service)) = longest
            && poll > longest_poll.get()
        {
            longest_poll.set(poll);
            longest_service.set(service);
        }
    }

    fn add(word: &AtomicU32, value: u32) {
        let _added = word.try_update(Relaxed, Relaxed, |was| Some(was.saturating_add(value)));
    }

    /// The record since the last take, the record emptied.
    pub(crate) fn take() -> oer_hil_services_radio_pair::KeeperTimes {
        let kept = KEPT.shared();
        let gaps = kept.gaps.take();
        let least = kept.least_spares.swap(u32::MAX, Relaxed);
        oer_hil_services_radio_pair::KeeperTimes {
            serving: kept.serving.swap(0, Relaxed),
            units: kept.units.swap(0, Relaxed),
            serving_cycles: kept.serving_cycles.take().count(),
            exchange: oer_hil_services_radio_pair::Longest {
                poll: kept.exchange_poll.take().count(),
                service: kept.exchange_service.take().count(),
            },
            join: oer_hil_services_radio_pair::Longest {
                poll: kept.join_poll.take().count(),
                service: kept.join_service.take().count(),
            },
            empty: kept.empty.swap(0, Relaxed),
            empty_cycles: kept.empty_cycles.take().count(),
            empty_longest: kept.empty_longest.take().count(),
            wait_longest: kept.wait_longest.take().count(),
            gaps: gaps.count,
            gap_shortest: gaps.shortest,
            gap_longest: gaps.longest,
            least_spares: (least != u32::MAX).then_some(least),
        }
    }
}

/// The keeper's line, as its owner holds it.
pub(crate) type Line = LevelLine<KeeperLevel, TaskControl>;

/// Who serves the receiver's ring: the keeper, on a level of its own.
type Server = LevelServer<Line>;
/// The receive port of the receiver.
pub(crate) type Receive = port::Receive<Server, COPY, RING, LONG>;
/// Its keeper at rest.
pub(crate) type AtRest =
    port::server::AtRest<Line, KeeperRing, RadioFromKeeper, COPY, COPY, RING, LONG>;
/// Its keeper running.
pub(crate) type Running = port::server::KeeperServes<LevelRunning<KeeperLevel>>;

oer_soc_espressif_family_contracts_layout::uncached_static! {
    /// What lies between the keeper and the port, the ring's spares among it, for the image's life.
    static QUEUES: ReceiveQueues<HandleSet<RingRx>, COPY, RING, LONG> = ReceiveQueues::new(),
        for OfQueues, in "receive_queues";
}
/// The long places, in ordinary memory: the keeper copies chains into them.
static PLACES: static_cell::ConstStaticCell<[[u8; COPY]; LONG]> =
    static_cell::ConstStaticCell::new([[0; COPY]; LONG]);
static ORDERS: static_cell::ConstStaticCell<Latch<Orders>> =
    static_cell::ConstStaticCell::new(Latch::new());
static INDICATION: static_cell::ConstStaticCell<Latch<Indication>> =
    static_cell::ConstStaticCell::new(Latch::new());
oer_soc_espressif_family_contracts_layout::uncached_static! {
    /// The question of the ring's state, which the keeper answers in its service. Neither end waits
    /// by it: the keeper looks for a question at its service, and the reader for its answer by a
    /// timer.
    static QUESTION: Exchange<(), [u32; REPORT]> = Exchange::new(), for OfQuestion, in "ring_question";
}

/// Why the port's parts were not claimed: a static claimed twice, or a
/// place with no slot, by its index.
#[derive(Clone, Copy)]
pub(crate) struct Unclaimed(pub(crate) u32);

/// The port's parts, claimed once an image: the statics split, every spare
/// put to rest and every long place at home with the keeper.
pub(crate) fn claim(
    line: LevelLine<KeeperLevel, TaskControl>,
    resting: Resting<KeeperLevel>,
    pend: RadioFromKeeper,
    lies: KeeperPlaces,
    (queues, question): (Right<OfQueues>, Right<OfQuestion>),
    spares: impl Iterator<Item = Handle<RingRx>>,
) -> Result<(Receive, AtRest, StateQuestion), Unclaimed> {
    let (Some(places), Some(orders), Some(indication)) =
        (PLACES.try_take(), ORDERS.try_take(), INDICATION.try_take())
    else {
        return Err(Unclaimed(0));
    };
    let (order, orders_taken) = orders.split();
    let (indicated, indications) = indication.split();
    let (asking, answerer) = QUESTION.take(question).into_mut().split();
    let (ends, port_ends) = ReceiveQueues::open(QUEUES.take(queues), places.each_mut(), spares);
    Ok((
        port::Receive::new(LevelServer::new(line, order, indications), port_ends),
        port::server::AtRest::new(
            resting,
            KeeperParts {
                ends,
                orders: orders_taken,
                indication: indicated,
                pend,
                places: lies,
            },
        ),
        StateQuestion {
            reader: StateReader::May(asking),
            answerer,
        },
    ))
}

/// The keeper's record and outcome in the service's words.
pub(crate) fn record_of(
    record: &KeeperRecord,
    outcome: KeeperOutcome<WifiRxDmaDescriptorControl>,
) -> oer_hil_services_radio_pair::KeeperRecord {
    use oer_hil_services_radio_pair::AnomalySeen;
    use oer_ip_espressif_wifi_mac_receive_order::{Anomaly, LastLost};
    oer_hil_services_radio_pair::KeeperRecord {
        entries: record.entries,
        rebound: record.rebound,
        joined: record.joined,
        longer: record.longer,
        no_spare: record.no_spare,
        no_place: record.no_place,
        down_full: record.down_full,
        blocked: record.blocked,
        anomaly: match outcome {
            KeeperOutcome::Stopped => None,
            KeeperOutcome::AfterAnomaly(Anomaly::Length { word }) => {
                #[expect(
                    clippy::disallowed_methods,
                    reason = "the probe records the anomaly's control word as the hardware held it"
                )]
                let word = word.word();
                Some(AnomalySeen::Length { word })
            }
            KeeperOutcome::AfterAnomaly(Anomaly::DoorbellPending) => {
                Some(AnomalySeen::DoorbellPending)
            }
            KeeperOutcome::AfterAnomaly(Anomaly::Last(LastLost::Zero)) => {
                Some(AnomalySeen::LastZero)
            }
            KeeperOutcome::AfterAnomaly(Anomaly::Last(LastLost::Elsewhere(stray))) => {
                Some(AnomalySeen::LastElsewhere { low: stray.low() })
            }
            KeeperOutcome::AfterAnomaly(Anomaly::Next(stray)) => {
                Some(AnomalySeen::NextElsewhere { low: stray.low() })
            }
        },
    }
}

/// The probe's question of the ring's state at rest: the reader's side, and the
/// answerer's end, which each run's ring carries.
pub(crate) struct StateQuestion {
    pub(crate) reader: StateReader,
    pub(crate) answerer: StateAnswers,
}

/// The keeper's end of the question of the ring's state.
pub(crate) type StateAnswers = Answering<'static, (), [u32; REPORT]>;

/// The reader's side of the question of the ring's state.
pub(crate) enum StateReader {
    /// No question is out.
    May(Asking<'static, (), [u32; REPORT]>),
    /// One is, left by a keeper that served nothing more.
    Out(Asked<'static, (), [u32; REPORT]>),
}

/// How often an answer is looked for, a hundred microseconds apart. The keeper
/// stands above the asking task, so its entry has answered before the first
/// look; the rest is for a service that was under way.
const LOOKS: usize = 10;

impl StateReader {
    /// The ring's state, asked of the running keeper: its line pended and its
    /// next service's answer taken. `None` from a keeper that serves nothing
    /// more, after its walk's anomaly.
    pub(crate) async fn read(
        self,
        (receive, running): (&Receive, &Running),
        own: &OwnLevel,
        timer: &crate::radio::RadioTimer<'_>,
    ) -> (Option<[u32; REPORT]>, Self) {
        let mut asked = match self {
            Self::May(asking) => asking.ask(()),
            // An answer to the question left out is of an earlier run.
            Self::Out(asked) => match asked.try_answered() {
                Ok((_, asking)) => asking.ask(()),
                Err(asked) => asked,
            },
        };
        // The keeper is pended by it: its rest says that the port is told.
        let _: PortRest = receive.went_up(running, own.hart());
        for _ in 0..LOOKS {
            match asked.try_answered() {
                Ok((words, asking)) => return (words.ok(), Self::May(asking)),
                Err(out) => asked = out,
            }
            crate::image::wait_micros(timer, 100).await;
        }
        (None, Self::Out(asked))
    }
}

/// The words before the descriptors' control words.
const HEAD: usize = 6;
/// A zero pointer, or an index absent.
const NONE: u32 = u32::MAX;
/// A pointer to another address, beside the address's low twenty bits.
const ELSEWHERE: u32 = 1 << 30;

const _: () = {
    if REPORT != 2 * RING + HEAD {
        panic!("a ring's report is its standing's words and two a descriptor")
    }
};

/// The ring's state as the keeper tells it: the standing's four words, then
/// each descriptor's control word, then each descriptor's seat. The keeper
/// reads each image once, on its own task; the probe's side keeps the numbers
/// and no image.
pub(crate) fn words(
    standing: Standing<RING>,
    controls: [WifiRxDmaDescriptorControl; RING],
) -> [u32; REPORT] {
    let index = |at: usize| u32::try_from(at).unwrap_or(NONE);
    let pointer = |at| match at {
        Pointer::Zero => NONE,
        Pointer::Elsewhere(stray) => ELSEWHERE | stray.low(),
        Pointer::At(at) => index(at.get()),
    };
    let head = [
        pointer(standing.cursor.last),
        pointer(standing.cursor.next),
        index(standing.tail.get()),
        u32::from(standing.tail_done),
        pointer(standing.again.last),
        pointer(standing.again.next),
    ];
    core::array::from_fn(|at| {
        match at.checked_sub(HEAD) {
        None => head.get(at).copied().unwrap_or(NONE),
        Some(descriptor) => match descriptor.checked_sub(RING) {
            None => controls.get(descriptor).map_or(NONE, |control| {
                #[expect(
                    clippy::disallowed_methods,
                    reason = "the probe reports a descriptor's control word as the hardware holds it"
                )]
                control.word()
            }),
            Some(seat) => controls.get(seat).map_or(NONE, |control| {
                crate::seat::seat_word(crate::pair::seat(*control))
            }),
        },
    }
    })
}

/// The ring's standing, its descriptors' control words and their seats,
/// from the keeper's answer.
pub(crate) fn ring_report(
    words: &[u32; REPORT],
) -> (
    Standing<RING>,
    [u32; RING],
    [oer_hil_services_radio_pair::Seat; RING],
) {
    let word = |at: usize| words.get(at).copied().unwrap_or(NONE);
    let index = |word: u32| usize::try_from(word).ok();
    let pointer = |word| match word {
        NONE => Pointer::Zero,
        word => match index(word).map(Index::new) {
            Some(Ok(at)) => Pointer::At(at),
            _ => Pointer::Elsewhere(Stray::new(word & !ELSEWHERE)),
        },
    };
    let standing = Standing {
        cursor: Cursor {
            last: pointer(word(0)),
            next: pointer(word(1)),
        },
        tail: index(word(2))
            .and_then(|at| Index::new(at).ok())
            .unwrap_or(Index::FIRST),
        tail_done: word(3) != 0,
        again: Cursor {
            last: pointer(word(4)),
            next: pointer(word(5)),
        },
    };
    let controls = core::array::from_fn(|at| word(at.saturating_add(HEAD)));
    let seats = core::array::from_fn(|at| {
        crate::seat::seat_of_word(word(at.saturating_add(HEAD).saturating_add(RING)))
    });
    (standing, controls, seats)
}
