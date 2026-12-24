//! The receiver's receive port over its ring: the keeper as the level task
//! of line 20 (P3), the queues and latches between it and the radio task,
//! and the types the driver crate's operations run over.

use oer_portable_machine_mmio::LayoutWord;
use oer_portable_memory_dma::arena::Handle;
use oer_portable_memory_hand_over::{
    AffineSpscQueue, AffineSpscTrySendError, Answerer, Ask, Asked, Asker, Latch, Question,
};
use oer_portable_values_bounded::Index;
use oer_soc_espressif_esp32s31_composition::Esp32s31;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::{
    self as port, HalRing, Indication, KeeperOutcome, KeeperParts, KeeperRecord, Orders, PortEnds,
};
use oer_soc_espressif_esp32s31_hal::layouts::WifiRxDmaDescriptorControl;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::dma::receive::Standing;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::WifiRxDmaRegisters;
use oer_soc_espressif_esp32s31_hal::system::owner::MacInterruptEnable;
use oer_soc_espressif_esp32s31_hal::system::platform::{LinePend, TaskControl};
use oer_soc_espressif_family_interrupt_table::Pend;
use oer_soc_espressif_family_platform_executor::{LevelLine, LevelRaise, OwnLevel, Resting};
use oer_soc_espressif_family_radio_ieee80211_receive_keeper::{Down, Ends, Place};
use oer_soc_espressif_family_radio_ieee80211_receive_list::{Cursor, Pointer, Stray};

use crate::image::{BYTES, COPY, KeeperTask, RING, RadioTask, RingRx, SPARES, WakeToken, WifiIrq};

/// The long places a chain is joined into.
pub(crate) const LONG: usize = 2;
/// The words of the ring's state: its standing's four and one a descriptor.
pub(crate) const REPORT: usize = 2 * RING + 4;

/// The ring as the HAL publishes it to the port.
pub(crate) type PortRing = HalRing<RingRx, BYTES, RING, WifiRxDmaRegisters>;
/// The ring as its keeper serves it: the port's, each service stamped.
pub(crate) type KeeperRing = Stamped;
/// The pend of the radio task below the keeper, from the keeper's task: a
/// datum its start carries.
pub(crate) type RadioFromKeeper =
    Pend<RadioTask, KeeperTask, WakeToken, LinePend<'static, 0, 17>, 0>;
/// The keeper's raise of the radio task below it, made in its future.
pub(crate) type KeeperRaise =
    LevelRaise<Esp32s31, RadioTask, KeeperTask, WakeToken, LinePend<'static, 0, 17>>;

/// The keeper's line's pend by the MAC handler above it, with its witness.
pub(crate) type KeeperPend = Pend<KeeperTask, WifiIrq, RadioTask, LinePend<'static, 0, 20>, 0>;
/// What the keeper is started with.
pub(crate) type KeeperStart =
    port::KeeperStart<KeeperRing, RadioFromKeeper, COPY, COPY, RING, SPARES, LONG>;
/// What the keeper's end gives back.
pub(crate) type KeeperEnd =
    port::KeeperEnd<KeeperRing, RadioFromKeeper, COPY, COPY, RING, SPARES, LONG>;

pub(crate) type KeeperRun<'a> = impl core::future::Future<Output = KeeperEnd>;

oer_soc_espressif_family_platform_executor::level_task! {
    pub(crate) KeeperLevel: KeeperTask, Esp32s31 {
        start: KeeperStart, future<'a>: KeeperRun<'a>, output: KeeperEnd,
    } = keeper_future;
}

/// The keeper's future: the driver crate's keeper over the HAL's ring, pinned
/// where it is made; each poll of it stamped by the probe.
#[define_opaque(KeeperRun)]
fn keeper_future<'a>(
    start: oer_soc_espressif_family_platform_executor::Given<'a, KeeperStart>,
    own: OwnLevel,
) -> KeeperRun<'a> {
    async move {
        // The keeper's raise of the radio task: made here, from its own level
        // (made by its entry) and the pend its start carries.
        let mut keeper =
            core::pin::pin!(port::keep(start.take(), |pend| KeeperRaise::new(own, pend)));
        core::future::poll_fn(|cx| {
            let entered = stamps::entered(oer_portable_machine_riscv::cycle32);
            let polled = keeper.as_mut().poll(cx);
            stamps::polled(entered, oer_portable_machine_riscv::cycle32());
            polled
        })
        .await
    }
}

/// The most units one service took since the last window began: what the ring
/// held completed at its start. A chain counts as one, though it holds more
/// places. Written by the keeper, taken by the radio task's window, on hart 0.
static MOST_TAKEN: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// The fewest places of the ring that held no completed unit at a service's
/// start since the last call, and the count begun anew.
pub(crate) fn least_free() -> u8 {
    let most = MOST_TAKEN.swap(0, core::sync::atomic::Ordering::Relaxed);
    let ring = u32::try_from(RING).unwrap_or(u32::MAX);
    u8::try_from(ring.saturating_sub(most)).unwrap_or(u8::MAX)
}

/// The port's ring, each of its services stamped for the probe's record, and
/// the probe's question of the ring's state answered before the service that
/// finds it.
pub(crate) struct Stamped {
    ring: PortRing,
    question: Answerer<REPORT>,
}

impl Stamped {
    /// The port's ring, stamped, with the answerer's end of the question.
    pub(crate) const fn new(ring: PortRing, question: Answerer<REPORT>) -> Self {
        Self { ring, question }
    }

    /// The question of the ring's state, when one is out, answered: before the
    /// service, so that the answer shows what the question found. Out of line:
    /// the keeper's hot entry holds no more of the probe than this call.
    #[cold]
    #[inline(never)]
    fn tell(&mut self) {
        if let Some(permit) = self.question.question() {
            let ring = self.ring.ring();
            permit.answer(words(ring.standing(), ring.descriptor_controls()));
        }
    }

    /// The ring's place and the answerer's end, given back.
    pub(crate) fn into_parts(
        self,
    ) -> (
        oer_portable_memory_placement::Occupied<'static, crate::image::Ring>,
        Answerer<REPORT>,
    ) {
        (self.ring.into_ring(), self.question)
    }
}

impl port::KeeperRing for Stamped {
    type Enabled = <PortRing as port::KeeperRing>::Enabled;
    type Edge = <PortRing as port::KeeperRing>::Edge;
    type Buffer = <PortRing as port::KeeperRing>::Buffer;
    type Control = <PortRing as port::KeeperRing>::Control;

    fn stop(&mut self, enabled: Self::Enabled) -> Self::Edge {
        self.ring.stop(enabled)
    }

    // As hot as the entry that calls it and the ring's service that it stamps.
    #[oer_portable_memory_hot::hot(1)]
    fn serve<
        const L: usize,
        const LONGEST: usize,
        const DOWN: usize,
        const SPARES_: usize,
        const PLACES_: usize,
    >(
        &mut self,
        ends: &mut oer_soc_espressif_family_radio_ieee80211_receive_keeper::Ends<
            'static,
            'static,
            Self::Buffer,
            L,
            LONGEST,
            DOWN,
            SPARES_,
            PLACES_,
        >,
    ) -> port::Service<Self::Control> {
        self.tell();
        let cause = stamps::take_cause();
        let began = oer_portable_machine_riscv::cycle32();
        again::look(cause, began.count());
        let spares = ends.spares.len();
        let service = self.ring.serve(ends);
        again::copied(oer_portable_machine_riscv::cycle32().count());
        MOST_TAKEN.fetch_max(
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

/// MEASURE (`tasks/750`, J): a joined unit's first buffer read again after a later `RxSuccess`.
pub(crate) mod again {
    use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

    use oer_hil_services_radio_pair as service;
    use oer_soc_espressif_esp32s31_hal::radio::ieee80211::dma::receive::headers::{
        self, MARK, Marked, WORDS,
    };

    /// 100 us at 320 MHz.
    const LATER: u32 = 32_000;

    static WAITS: AtomicU32 = AtomicU32::new(0);
    static AT: AtomicU32 = AtomicU32::new(0);
    static UNITS: AtomicU32 = AtomicU32::new(0);
    static WORD: [AtomicU32; WORDS] = [const { AtomicU32::new(0) }; WORDS];
    static LAPPED: AtomicU32 = AtomicU32::new(0);
    static LEAST: AtomicU32 = AtomicU32::new(u32::MAX);
    static MOST: AtomicU32 = AtomicU32::new(0);
    static CHANGED: [AtomicU32; WORDS] = [const { AtomicU32::new(0) }; WORDS];

    /// Before a service, which an `RxSuccess` called or not.
    pub(crate) fn look<T>(cause: Option<T>, now: u32) {
        let called = cause.is_some();
        headers::CALLED.store(u32::from(called), Relaxed);
        let buffer = WAITS.load(Relaxed);
        let span = now.wrapping_sub(AT.load(Relaxed));
        if buffer == 0 || !called || span < LATER {
            return;
        }
        WAITS.store(0, Relaxed);
        let header = headers::read(buffer);
        // The first word is the prefix's, which stood at the copy: another unit's now.
        if header.first() != Some(&MARK) {
            LAPPED.fetch_add(1, Relaxed);
            return;
        }
        UNITS.fetch_add(1, Relaxed);
        LEAST.fetch_min(span, Relaxed);
        MOST.fetch_max(span, Relaxed);
        if header.iter().any(|word| *word != MARK) {
            for (to, word) in CHANGED.iter().zip(header) {
                to.store(word, Relaxed);
            }
        }
        for (count, word) in WORD.iter().zip(header) {
            count.fetch_add(u32::from(word == MARK), Relaxed);
        }
    }

    /// After a service: the unit it joined, if it did.
    pub(crate) fn copied(now: u32) {
        let buffer = headers::PENDING.swap(0, Relaxed);
        if buffer != 0 {
            WAITS.store(buffer, Relaxed);
            AT.store(now, Relaxed);
        }
    }

    fn marked(of: &Marked) -> service::Marked16 {
        service::Marked16 {
            units: of.units.swap(0, Relaxed),
            words: of.words.each_ref().map(|word| word.swap(0, Relaxed)),
        }
    }

    pub(crate) fn take() -> service::HeadersSeen {
        service::HeadersSeen {
            singles: marked(&headers::SINGLES),
            joined_before: marked(&headers::BEFORE),
            joined_after: marked(&headers::AFTER),
            again: service::Marked16 {
                units: UNITS.swap(0, Relaxed),
                words: WORD.each_ref().map(|word| word.swap(0, Relaxed)),
            },
            lapped: LAPPED.swap(0, Relaxed),
            least: LEAST.swap(u32::MAX, Relaxed),
            most: MOST.swap(0, Relaxed),
            copied: headers::COPIED.each_ref().map(|word| word.load(Relaxed)),
            changed: CHANGED.each_ref().map(|word| word.swap(0, Relaxed)),
        }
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

    // The MAC handler's: its first entry since the last service, and the last
    // statement of its last entry with a receive cause.
    static CAUSE: Stamp = Stamp::new();
    static EXIT: Stamp = Stamp::new();
    // The first entry with `Auxiliary` alone since the last entry with
    // `RxSuccess`, which the MAC handler alone reaches, and the spans from it to
    // that next entry: minutes may lie between the two.
    static AUXILIARY: LongStamp = LongStamp::new();
    static SPANS: Between = Between::new();
    // The last service of the poll in progress: its cycles and units.
    static SERVICE: Longest = Longest::new();
    static REBOUND: AtomicU32 = AtomicU32::new(0);
    static JOINED: AtomicU32 = AtomicU32::new(0);
    // The record, since the last take.
    static SERVING: AtomicU32 = AtomicU32::new(0);
    static UNITS: AtomicU32 = AtomicU32::new(0);
    static SERVING_CYCLES: Sum = Sum::new();
    static EXCHANGE_POLL: Longest = Longest::new();
    static EXCHANGE_SERVICE: Longest = Longest::new();
    static JOIN_POLL: Longest = Longest::new();
    static JOIN_SERVICE: Longest = Longest::new();
    static EMPTY: AtomicU32 = AtomicU32::new(0);
    static EMPTY_CYCLES: Sum = Sum::new();
    static EMPTY_LONGEST: Longest = Longest::new();
    static WAIT_LONGEST: Longest = Longest::new();
    static GAPS: Between = Between::new();
    static LEAST_SPARES: AtomicU32 = AtomicU32::new(u32::MAX);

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
        CAUSE.keep(at.low());
        if let Some(auxiliary) = AUXILIARY.take() {
            SPANS.with(held(at.since(auxiliary)));
        }
    }

    /// The first statement of a MAC handler's entry whose STATUS sample held
    /// `Auxiliary` without `RxSuccess`: kept, if none is, until the next
    /// entry with `RxSuccess`, which takes the span from it.
    pub(crate) fn auxiliary(at: Reading<HartCycles, u64>) {
        AUXILIARY.keep(at);
    }

    /// The cause kept for the service about to begin: taken before its
    /// first count, so that an entry during the service stamps the next.
    pub(crate) fn take_cause() -> Option<Reading<HartCycles>> {
        CAUSE.take()
    }

    /// The spans from an entry with `Auxiliary` alone to the next entry
    /// with `RxSuccess` since the last take, emptied.
    pub(crate) fn take_spans() -> oer_hil_services_radio_pair::Spans {
        SPANS.take()
    }

    /// The last statement of a MAC handler's entry with a receive cause, which pends
    /// the keeper: the gap to its poll is short of the counter's word. An entry with none
    /// pends nobody, and the next poll may be minutes away.
    pub(crate) fn exit(at: Reading<HartCycles>) {
        EXIT.set(at);
    }

    /// The keeper's poll's first statement, `now` its reading: the gap from the last
    /// statement of the handler's last entry with a receive cause, if one is kept.
    pub(crate) fn entered(now: impl FnOnce() -> Reading<HartCycles>) -> Reading<HartCycles> {
        // The exit first: a handler that enters between the two leaves an exit for the next
        // poll, and never one later than the reading.
        let exit = EXIT.take();
        let at = now();
        if let Some(exit) = exit {
            GAPS.with(at.since(exit));
        }
        SERVICE.set(Ticks::ZERO);
        REBOUND.store(0, Relaxed);
        JOINED.store(0, Relaxed);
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
        SERVICE.set(ended.since(began));
        REBOUND.store(rebound, Relaxed);
        JOINED.store(joined, Relaxed);
        LEAST_SPARES.fetch_min(u32::try_from(spares).unwrap_or(u32::MAX), Relaxed);
        if let Some(cause) = cause
            && rebound.saturating_add(joined) != 0
        {
            WAIT_LONGEST.with(began.since(cause));
        }
    }

    /// The keeper's poll that began at `entered` returned at `returned`.
    pub(crate) fn polled(entered: Reading<HartCycles>, returned: Reading<HartCycles>) {
        // A handler's exit written during this poll preempted it: the next
        // poll does not follow it, so it is no gap.
        let _preempted = EXIT.take();
        let poll = returned.since(entered);
        let service = SERVICE.get();
        let (rebound, joined) = (REBOUND.load(Relaxed), JOINED.load(Relaxed));
        let units = rebound.saturating_add(joined);
        if units == 0 {
            EMPTY.fetch_add(1, Relaxed);
            EMPTY_CYCLES.with(poll);
            EMPTY_LONGEST.with(poll);
            return;
        }
        SERVING.fetch_add(1, Relaxed);
        add(&UNITS, units);
        SERVING_CYCLES.with(poll);
        let longest = if joined != 0 {
            Some((&JOIN_POLL, &JOIN_SERVICE))
        } else if rebound == 1 {
            Some((&EXCHANGE_POLL, &EXCHANGE_SERVICE))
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
        let _added = word.fetch_update(Relaxed, Relaxed, |was| Some(was.saturating_add(value)));
    }

    /// The record since the last take, the record emptied.
    pub(crate) fn take() -> oer_hil_services_radio_pair::KeeperTimes {
        let gaps = GAPS.take();
        let least = LEAST_SPARES.swap(u32::MAX, Relaxed);
        oer_hil_services_radio_pair::KeeperTimes {
            serving: SERVING.swap(0, Relaxed),
            units: UNITS.swap(0, Relaxed),
            serving_cycles: SERVING_CYCLES.take().count(),
            exchange: oer_hil_services_radio_pair::Longest {
                poll: EXCHANGE_POLL.take().count(),
                service: EXCHANGE_SERVICE.take().count(),
            },
            join: oer_hil_services_radio_pair::Longest {
                poll: JOIN_POLL.take().count(),
                service: JOIN_SERVICE.take().count(),
            },
            empty: EMPTY.swap(0, Relaxed),
            empty_cycles: EMPTY_CYCLES.take().count(),
            empty_longest: EMPTY_LONGEST.take().count(),
            wait_longest: WAIT_LONGEST.take().count(),
            gaps: gaps.count,
            gap_shortest: gaps.shortest,
            gap_longest: gaps.longest,
            least_spares: (least != u32::MAX).then_some(least),
        }
    }
}

/// The keeper's line, as its owner holds it.
pub(crate) type Line = LevelLine<KeeperLevel, TaskControl<0>>;

/// The receive port of the receiver.
pub(crate) type Receive = port::Receive<Line, Handle<RingRx>, COPY, RING, SPARES, LONG>;
/// Its keeper at rest.
pub(crate) type AtRest =
    port::AtRest<Line, Handle<RingRx>, RadioFromKeeper, COPY, COPY, RING, SPARES, LONG>;
/// Its keeper running.
pub(crate) type Running<'e> = port::Running<'e, MacInterruptEnable>;
/// What its stop gives back.
pub(crate) type Stopped<'e> = port::Stopped<
    'e,
    MacInterruptEnable,
    Line,
    KeeperRing,
    RadioFromKeeper,
    COPY,
    COPY,
    RING,
    SPARES,
    LONG,
>;

static DOWN: static_cell::ConstStaticCell<
    AffineSpscQueue<Down<'static, Handle<RingRx>, COPY>, RING>,
> = static_cell::ConstStaticCell::new(AffineSpscQueue::new());
static SPARE: static_cell::ConstStaticCell<AffineSpscQueue<Handle<RingRx>, SPARES>> =
    static_cell::ConstStaticCell::new(AffineSpscQueue::new());
static PLACE: static_cell::ConstStaticCell<AffineSpscQueue<Place<'static, COPY>, LONG>> =
    static_cell::ConstStaticCell::new(AffineSpscQueue::new());
/// The long places, in ordinary memory: the keeper copies chains into them.
static PLACES: static_cell::ConstStaticCell<[[u8; COPY]; LONG]> =
    static_cell::ConstStaticCell::new([[0; COPY]; LONG]);
static ORDERS: static_cell::ConstStaticCell<Latch<Orders>> =
    static_cell::ConstStaticCell::new(Latch::new());
static INDICATION: static_cell::ConstStaticCell<Latch<Indication>> =
    static_cell::ConstStaticCell::new(Latch::new());
static QUESTION: static_cell::ConstStaticCell<Question<REPORT>> =
    static_cell::ConstStaticCell::new(Question::new());

/// Why the port's parts were not claimed: a static claimed twice, or a
/// spare or place with no slot, by its index.
#[derive(Clone, Copy)]
pub(crate) struct Unclaimed(pub(crate) u32);

/// The port's parts, claimed once an image: the statics split, every spare
/// and long place sent up to the keeper's queues.
pub(crate) fn claim(
    line: LevelLine<KeeperLevel, TaskControl<0>>,
    resting: Resting<KeeperLevel>,
    pend: RadioFromKeeper,
    spares: impl Iterator<Item = Handle<RingRx>>,
) -> Result<(Receive, AtRest, StateQuestion), Unclaimed> {
    let (
        Some(down),
        Some(spare),
        Some(place),
        Some(places),
        Some(orders),
        Some(indication),
        Some(question),
    ) = (
        DOWN.try_take(),
        SPARE.try_take(),
        PLACE.try_take(),
        PLACES.try_take(),
        ORDERS.try_take(),
        INDICATION.try_take(),
        QUESTION.try_take(),
    )
    else {
        return Err(Unclaimed(0));
    };
    let (down_tx, down_rx) = down.split();
    let (spares_up, spares_rx) = spare.split();
    let (places_up, places_rx) = place.split();
    let (order, orders_taken) = orders.split();
    let (indicated, indications) = indication.split();
    let (asker, answerer, ask) = question.split();
    for handle in spares {
        spares_up
            .try_send(handle)
            .map_err(|AffineSpscTrySendError(_)| Unclaimed(1))?;
    }
    for long in places.iter_mut() {
        places_up
            .try_send(long)
            .map_err(|AffineSpscTrySendError(_)| Unclaimed(2))?;
    }
    Ok((
        port::Receive::new(
            line,
            PortEnds {
                down: down_rx,
                spares: spares_up,
                places: places_up,
                orders: order,
                indication: indications,
            },
        ),
        port::AtRest::new(
            resting,
            KeeperParts {
                ends: Ends {
                    down: down_tx,
                    spares: spares_rx,
                    places: places_rx,
                },
                orders: orders_taken,
                indication: indicated,
                pend,
            },
        ),
        StateQuestion {
            reader: StateReader {
                asker,
                asking: Asking::May(ask),
            },
            answerer,
        },
    ))
}

/// Every unit still down after a stop given back up unread, by its reader:
/// its buffer as a spare, its long place as a place.
pub(crate) fn give_back_down(receive: &Receive) -> Result<(), Unclaimed> {
    while let Ok(down) = receive.ends.down.try_receive() {
        match down {
            Down::Rebound { buffer, .. } => receive
                .ends
                .spares
                .try_send(buffer)
                .map_err(|AffineSpscTrySendError(_)| Unclaimed(3))?,
            Down::Joined { place, .. } => receive
                .ends
                .places
                .try_send(place)
                .map_err(|AffineSpscTrySendError(_)| Unclaimed(4))?,
        }
    }
    Ok(())
}

/// The keeper's record and outcome in the service's words.
pub(crate) fn record_of(
    record: &KeeperRecord,
    outcome: KeeperOutcome<WifiRxDmaDescriptorControl>,
) -> oer_hil_services_radio_pair::KeeperRecord {
    use oer_hil_services_radio_pair::AnomalySeen;
    use oer_soc_espressif_family_radio_ieee80211_receive_list::{Anomaly, LastLost};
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
    pub(crate) answerer: Answerer<REPORT>,
}

/// The reader's side of the question of the ring's state.
pub(crate) struct StateReader {
    asker: Asker<REPORT>,
    asking: Asking,
}

/// Whether a question may be asked.
enum Asking {
    /// None is out.
    May(Ask),
    /// One is, left by a keeper that served nothing more.
    Out(Asked),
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
        receive: &Receive,
        own: &OwnLevel,
        timer: &crate::radio::RadioTimer<'_>,
    ) -> (Option<[u32; REPORT]>, Self) {
        let Self { mut asker, asking } = self;
        let mut asked = match asking {
            Asking::May(ask) => asker.ask(ask),
            // An answer to the question left out is of an earlier run.
            Asking::Out(asked) => match asker.answer(asked) {
                Ok((_, ask)) => asker.ask(ask),
                Err(asked) => asked,
            },
        };
        receive.pend(own.hart());
        for _ in 0..LOOKS {
            match asker.answer(asked) {
                Ok((words, ask)) => {
                    let asking = Asking::May(ask);
                    return (Some(words), Self { asker, asking });
                }
                Err(out) => asked = out,
            }
            crate::image::wait_micros(timer, 100).await;
        }
        let asking = Asking::Out(asked);
        (None, Self { asker, asking })
    }
}

/// The words before the descriptors' control words.
const HEAD: usize = 4;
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
        index(standing.tail),
        u32::from(standing.tail_done) | (u32::from(standing.unchanged) << 1),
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
    let flags = word(3);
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
        tail: index(word(2)).unwrap_or(0),
        tail_done: flags & 1 != 0,
        unchanged: flags & 2 != 0,
    };
    let controls = core::array::from_fn(|at| word(at.saturating_add(HEAD)));
    let seats = core::array::from_fn(|at| {
        crate::seat::seat_of_word(word(at.saturating_add(HEAD).saturating_add(RING)))
    });
    (standing, controls, seats)
}
