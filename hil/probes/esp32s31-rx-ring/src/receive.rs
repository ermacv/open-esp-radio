//! The receiver's receive port over its ring: the keeper as the level task
//! of line 20 (P3), the queues and latches between it and the radio task,
//! and the adapters the port crate's operations run over.

use oer_chips_esp32s31_hal::layouts::WifiRxDmaDescriptorControl;
use oer_chips_esp32s31_hal::radio::ieee80211::dma::receive::{NextAt, Standing};
use oer_chips_esp32s31_hal::radio::ieee80211::registers::WifiRxDmaRegisters;
use oer_chips_esp32s31_hal::system::owner::MacInterruptEnable;
use oer_chips_esp32s31_hal::system::platform::{LinePend, TaskControl};
use oer_chips_esp32s31_platform_runtime::Esp32s31;
use oer_chips_esp32s31_radio_ieee80211_port::{
    self as port, HalRing, Indication, KeeperOutcome, KeeperParts, KeeperRecord, Orders, PortEnds,
    RingWords,
};
use oer_chips_family_platform_executor::{Ended, LevelLine, LevelRaise, Resting};
use oer_chips_family_platform_interrupt_table::Pend;
use oer_portable_hand_over::{AffineSpscQueue, AffineSpscTrySendError, Latch, Question};
use oer_portable_memory::arena::Handle;
use oer_portable_receive_keeper::{Down, Ends, Place};
use oer_portable_riscv::OnHart;

use crate::image::{BYTES, COPY, KeeperTask, RING, RadioTask, RingRx, SPARES, WakeToken, WifiIrq};

/// The long places a chain is joined into.
pub(crate) const LONG: usize = 2;
/// The words of the ring's state: its standing's four and one a descriptor.
pub(crate) const REPORT: usize = RING + 4;

/// The ring as its keeper serves it.
pub(crate) type KeeperRing = HalRing<RingRx, BYTES, RING, WifiRxDmaRegisters, RingState>;
/// The keeper's raise of the radio task below it: a pend of its line from
/// the keeper's task.
pub(crate) struct KeeperRaise(
    pub(crate) LevelRaise<Esp32s31, RadioTask, KeeperTask, WakeToken, LinePend<'static, 0, 17>>,
);

impl port::RaisePort for KeeperRaise {
    fn raise(&self) {
        self.0.raise();
    }
}
/// The keeper's line's pend: by the MAC handler above it, with its witness,
/// and by the radio task below it.
pub(crate) type KeeperPend = Pend<KeeperTask, WifiIrq, RadioTask, LinePend<'static, 0, 20>, 0>;
/// What the keeper is started with.
pub(crate) type KeeperStart =
    port::KeeperStart<KeeperRing, KeeperRaise, COPY, COPY, RING, SPARES, LONG, REPORT>;
/// What the keeper's end gives back.
pub(crate) type KeeperEnd =
    port::KeeperEnd<KeeperRing, KeeperRaise, COPY, COPY, RING, SPARES, LONG, REPORT>;

pub(crate) type KeeperRun = impl core::future::Future<Output = KeeperEnd>;

oer_chips_family_platform_executor::level_task! {
    pub(crate) KeeperLevel: KeeperTask, Esp32s31 {
        start: KeeperStart, future: KeeperRun, output: KeeperEnd,
    } = keeper_future;
}

/// The keeper's future: the port crate's keeper over the HAL's ring.
#[define_opaque(KeeperRun)]
fn keeper_future(start: KeeperStart) -> KeeperRun {
    port::keep(start)
}

/// The keeper's line as the port uses it: the level task's line and its
/// pend from the radio task.
pub(crate) struct Line {
    line: LevelLine<KeeperLevel, TaskControl<0>>,
    pend: KeeperPend,
}

impl port::KeeperLine for Line {
    type Hart = OnHart<0>;
    type Resting = Resting<KeeperLevel>;
    type Ended = Ended<KeeperLevel>;
    type Start = KeeperStart;
    type Output = KeeperEnd;

    fn start(&mut self, resting: Self::Resting, start: KeeperStart, hart: &OnHart<0>) {
        self.line.start(resting, start, hart);
    }

    fn pend(&self, hart: &OnHart<0>) {
        self.pend.from_task(hart);
    }

    fn ended(&mut self) -> impl core::future::Future<Output = (Self::Ended, KeeperEnd)> {
        self.line.ended()
    }

    fn retire(&mut self, ended: Self::Ended, hart: &OnHart<0>) -> Self::Resting {
        self.line.retire(ended, hart)
    }
}

/// The receive port of the receiver.
pub(crate) type Receive = port::Receive<Line, Handle<RingRx>, COPY, RING, SPARES, LONG, REPORT>;
/// Its keeper at rest.
pub(crate) type AtRest =
    port::AtRest<Line, Handle<RingRx>, KeeperRaise, COPY, COPY, RING, SPARES, LONG, REPORT>;
/// Its keeper running.
pub(crate) type Running<'e> = port::Running<'e, MacInterruptEnable>;
/// What its stop gives back.
pub(crate) type Stopped<'e> = port::Stopped<
    'e,
    MacInterruptEnable,
    Line,
    KeeperRing,
    KeeperRaise,
    COPY,
    COPY,
    RING,
    SPARES,
    LONG,
    REPORT,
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
    pend: KeeperPend,
    raise: KeeperRaise,
    spares: impl Iterator<Item = Handle<RingRx>>,
) -> Result<(Receive, AtRest), Unclaimed> {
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
            Line { line, pend },
            PortEnds {
                down: down_rx,
                spares: spares_up,
                places: places_up,
                orders: order,
                indication: indications,
                question: asker,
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
                raise,
                question: answerer,
            },
            ask,
        ),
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
    outcome: KeeperOutcome<Option<WifiRxDmaDescriptorControl>>,
) -> oer_hil_services_radio_pair::KeeperRecord {
    use oer_chips_family_drivers_receive_list::Anomaly;
    use oer_hil_services_radio_pair::AnomalySeen;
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
            KeeperOutcome::AfterAnomaly(Anomaly::Length { word }) => Some(AnomalySeen::Length {
                word: word.map(|word| word.bits()),
            }),
            KeeperOutcome::AfterAnomaly(Anomaly::DoorbellPending) => {
                Some(AnomalySeen::DoorbellPending)
            }
        },
    }
}

/// The ring's state as the keeper tells it: the standing's four words,
/// then each descriptor's control word.
pub(crate) struct RingState;

/// The words before the descriptors' control words.
const HEAD: usize = 4;
/// An index absent, or `NEXT` zero.
const NONE: u32 = u32::MAX;
/// `NEXT` at another address.
const ELSEWHERE: u32 = u32::MAX - 1;

const _: () = {
    if REPORT != RING + HEAD {
        panic!("a ring's report is its standing's words and one a descriptor")
    }
};

impl RingWords<RING, REPORT> for RingState {
    fn words(standing: Standing, controls: [WifiRxDmaDescriptorControl; RING]) -> [u32; REPORT] {
        let index = |at: usize| u32::try_from(at).unwrap_or(NONE);
        let head = [
            standing.last.map_or(NONE, index),
            match standing.next {
                NextAt::Zero => NONE,
                NextAt::Elsewhere => ELSEWHERE,
                NextAt::Ring(at) => index(at),
            },
            index(standing.tail),
            u32::from(standing.tail_done) | (u32::from(standing.unchanged) << 1),
        ];
        core::array::from_fn(|at| match at.checked_sub(HEAD) {
            None => head.get(at).copied().unwrap_or(NONE),
            Some(descriptor) => controls
                .get(descriptor)
                .map_or(NONE, |control| control.bits()),
        })
    }
}

/// The ring's standing and its descriptors' control words, from the
/// keeper's answer.
pub(crate) fn ring_report(words: [u32; REPORT]) -> (Standing, [WifiRxDmaDescriptorControl; RING]) {
    let word = |at: usize| words.get(at).copied().unwrap_or(NONE);
    let index = |word: u32| usize::try_from(word).ok();
    let flags = word(3);
    let standing = Standing {
        last: match word(0) {
            NONE => None,
            at => index(at),
        },
        next: match word(1) {
            NONE => NextAt::Zero,
            ELSEWHERE => NextAt::Elsewhere,
            at => index(at).map_or(NextAt::Elsewhere, NextAt::Ring),
        },
        tail: index(word(2)).unwrap_or(0),
        tail_done: flags & 1 != 0,
        unchanged: flags & 2 != 0,
    };
    let controls = core::array::from_fn(|at| {
        WifiRxDmaDescriptorControl::from_bits(word(at.saturating_add(HEAD)))
    });
    (standing, controls)
}
