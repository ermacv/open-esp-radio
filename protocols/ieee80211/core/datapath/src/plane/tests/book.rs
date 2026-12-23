//! The plane over the transmit book and a model of the book's device: the
//! product's path of a frame, from the plane's lay through the book's
//! publication and the device's chain to the settlement that hands the
//! record back to the plane. The model's port lends the rates and the gate
//! alone; the frames go through the book.

use super::*;
use core::marker::PhantomData;
use core::mem::MaybeUninit;
use oer_portable_values_bounded::{Index, Length};
use oer_protocols_ieee80211_contracts_lower_mac::{
    Air as AirOfEnd, BlockAckReport, ByCategory, Contention, HardwareIs, Ieee80211Capabilities,
    InterfaceRole, NoBuffer, PortBase, Ppdu, Publish, Published, QueueNow, Sent, SentOf,
    Settlement, SingleEnd, TxOutcome, TxPort, TxTypes,
};
use oer_protocols_ieee80211_testing_model::StationModel;
use oer_soc_espressif_family_radio_ieee80211_transmit_book::{
    AirIs, Book, Device, DeviceTypes, Ended as ChainEnded, Free, Linked, Port as BookPort,
    Settled as ChainSettled,
};

/// The book's buffers, of `BYTES` octets each.
const BUFFERS: usize = 8;
const BYTES: usize = 256;
/// The engine's queues: a TID each.
const TIDS: usize = 8;
/// A hardware queue an access category.
const QUEUES: usize = 4;

/// The hardware queue of `category`.
fn queue_of(category: WmmAccessCategory) -> Index<QUEUES> {
    Index::new(category as usize).expect("four hardware queues")
}

/// What the peer acknowledged of a chain, by the frames' sequence numbers
/// from zero, a single by the first bit.
#[derive(Clone, Copy, Debug)]
struct Answered(u64);

/// The air of every end in the model.
const AIR: AirOfEnd = AirOfEnd {
    transmissions: NonZeroU16::MIN,
    rate: PhyRate::Legacy(LegacyRate::Ofdm24M),
};

/// How a chain of `ppdu` ended, the peer answering it as `answered` says.
fn ended<S, A>(ppdu: Ppdu<S, A>, Answered(acked): Answered) -> Sent<S, A, (), (), ()> {
    match ppdu {
        Ppdu::Single(plan) => Sent::Single {
            plan,
            outcome: TxOutcome::Ended(if acked & 1 == 1 {
                SingleEnd::Delivered {
                    air: AIR,
                    response: SingleResponse::Ack(()),
                }
            } else {
                SingleEnd::AckTimeout(AIR)
            }),
        },
        Ppdu::Aggregate(plan) => Sent::Aggregate {
            plan,
            outcome: TxOutcome::Ended(if acked == 0 {
                AggregateEnd::AckTimeout(AIR)
            } else {
                AggregateEnd::Delivered {
                    air: AIR,
                    report: BlockAckReport::new(SequenceNumber::ZERO, acked),
                    ack: (),
                }
            }),
        },
    }
}

/// A hardware queue in the model: free, a chain on the air, or a chain
/// ended with what the peer acknowledged. A chain holds the value the book
/// gave it.
enum Queue<C, S, A> {
    Free,
    OnAir(C, Ppdu<S, A>),
    Ended(C, Ppdu<S, A>, Answered),
}

/// The device's model: its buffers' bytes and lengths, its hardware
/// queues, and each chain's frames as they went.
struct Model<C, S, A> {
    buffers: [[u8; BYTES]; BUFFERS],
    lengths: [usize; BUFFERS],
    queues: [Queue<C, S, A>; QUEUES],
    sent: Vec<Vec<Vec<u8>>>,
    /// Each chain's remaining lifetime as it started, in TU.
    lifetimes: Vec<u16>,
}

impl<C, S, A> Model<C, S, A> {
    fn new() -> Self {
        Self {
            buffers: [[0; BYTES]; BUFFERS],
            lengths: [0; BUFFERS],
            queues: core::array::from_fn(|_| Queue::Free),
            sent: Vec::new(),
            lifetimes: Vec::new(),
        }
    }

    /// The chain on `category`'s hardware queue ends, the peer
    /// acknowledging the frames of `acked`.
    fn end(&mut self, category: WmmAccessCategory, acked: u64) {
        let queue = queue_of(category).slot(&mut self.queues);
        let Queue::OnAir(chain, ppdu) = core::mem::replace(queue, Queue::Free) else {
            panic!("a chain is on the air");
        };
        *queue = Queue::Ended(chain, ppdu, Answered(acked));
    }

    /// The bytes of the frame in `buffer`.
    fn frame(&self, buffer: Index<BUFFERS>) -> Vec<u8> {
        buffer.entry(&self.buffers)[..buffer.read(&self.lengths)].to_vec()
    }
}

struct FreeView<'d, C, S, A>(&'d mut Model<C, S, A>, Index<QUEUES>);
struct LinkedView<'d, C, S, A>(
    &'d mut Model<C, S, A>,
    Index<QUEUES>,
    Vec<Index<BUFFERS>>,
    Ppdu<S, A>,
);
struct EndedView<'d, C, S, A>(&'d mut Model<C, S, A>, Index<QUEUES>);

impl<C, S, A> DeviceTypes for Model<C, S, A> {
    type Link<I: InterfaceRole> = ();
    type Ack = ();
    type BlockAck = ();
    type Denial = ();
    type Laid = ();
}

impl<C: Copy, S: Copy, A: Copy> Device<BUFFERS, BYTES, QUEUES, C, S, A> for Model<C, S, A> {
    type Free<'d>
        = FreeView<'d, C, S, A>
    where
        C: 'd,
        S: 'd,
        A: 'd;
    type Ended<'d>
        = EndedView<'d, C, S, A>
    where
        C: 'd,
        S: 'd,
        A: 'd;

    fn air_is(&self, hardware: Index<QUEUES>) -> AirIs<C> {
        match hardware.entry(&self.queues) {
            Queue::Free => AirIs::Free,
            Queue::OnAir(chain, _) => AirIs::Sending(*chain),
            Queue::Ended(chain, ..) => AirIs::Ended(*chain),
        }
    }

    fn free(&mut self, hardware: Index<QUEUES>) -> Option<FreeView<'_, C, S, A>> {
        matches!(hardware.entry(&self.queues), Queue::Free).then(|| FreeView(self, hardware))
    }

    /// A chain on the air ends only by [`Model::end`].
    fn ended(&mut self) -> Option<EndedView<'_, C, S, A>> {
        let hardware = Index::every()
            .into_iter()
            .find(|at: &Index<QUEUES>| matches!(at.entry(&self.queues), Queue::Ended(..)))?;
        Some(EndedView(self, hardware))
    }

    fn lay<I: InterfaceRole>(
        &mut self,
        buffer: Index<BUFFERS>,
        _link: &(),
        write: impl FnOnce(&mut [u8]) -> Length<BYTES>,
    ) {
        let bytes = buffer.slot(&mut self.buffers);
        *bytes = [0; BYTES];
        *buffer.slot(&mut self.lengths) = write(bytes).get();
    }
}

impl<'d, C, S: Copy, A: Copy> Free<BUFFERS, C, S, A> for FreeView<'d, C, S, A> {
    type Linked = LinkedView<'d, C, S, A>;
    type Laid = ();

    fn rewrite(&mut self, buffer: Index<BUFFERS>, write: impl FnOnce(&mut [u8])) {
        let length = buffer.read(&self.0.lengths);
        write(&mut buffer.slot(&mut self.0.buffers)[..length]);
    }

    fn link_single(self, (first, ()): (Index<BUFFERS>, ()), plan: &S) -> LinkedView<'d, C, S, A> {
        LinkedView(self.0, self.1, std::vec![first], Ppdu::Single(*plan))
    }

    fn link_aggregate(
        self,
        (first, ()): (Index<BUFFERS>, ()),
        rest: impl Iterator<Item = (Index<BUFFERS>, ())>,
        plan: &A,
    ) -> LinkedView<'d, C, S, A> {
        LinkedView(
            self.0,
            self.1,
            core::iter::once(first)
                .chain(rest.map(|(at, ())| at))
                .collect(),
            Ppdu::Aggregate(*plan),
        )
    }
}

impl<'d, C, S, A> Linked<C> for LinkedView<'d, C, S, A> {
    fn start<K: Ieee80211Capabilities>(
        self,
        chain: C,
        _contention: Contention<K>,
        lifetime: RemainingLifetime,
    ) {
        let Self(model, hardware, frames, ppdu) = self;
        let sent = frames.iter().map(|at| model.frame(*at)).collect();
        model.sent.push(sent);
        model.lifetimes.push(lifetime.time_units().get());
        *hardware.slot(&mut model.queues) = Queue::OnAir(chain, ppdu);
    }
}

impl<'d, C, S, A> ChainEnded<C> for EndedView<'d, C, S, A> {
    type Free = FreeView<'d, C, S, A>;
    type Sent = Sent<S, A, (), (), ()>;

    fn settle(self) -> Option<ChainSettled<FreeView<'d, C, S, A>, C, Self::Sent>> {
        let Self(model, hardware) = self;
        let Queue::Ended(chain, ppdu, answered) =
            core::mem::replace(hardware.slot(&mut model.queues), Queue::Free)
        else {
            panic!("the view is of an ended chain")
        };
        Some(ChainSettled {
            free: FreeView(model, hardware),
            chain,
            sent: ended(ppdu, answered),
        })
    }
}

/// The plans of the plane's chains on the model's capabilities.
type Plans<'id> = (SinglePlan<'id, ModelCaps>, AggregatePlan<'id, ModelCaps>);
/// The device's model carrying the book's value of a chain of the plane's
/// plans.
type Chips<'id> = Model<
    oer_soc_espressif_family_radio_ieee80211_transmit_book::Chain<QueueId<1>>,
    SinglePlan<'id, ModelCaps>,
    AggregatePlan<'id, ModelCaps>,
>;

/// The plane's transmit side: the book and the device lent together, with
/// the capabilities and the layout of the model's installation.
struct Transmit<'a, 'id> {
    book: BookPort<'a, Frame, Chips<'id>, BUFFERS, QUEUES, TIDS>,
    brand: PhantomData<Plans<'id>>,
}

impl<'id> PortBase<'id> for Transmit<'_, 'id> {
    type Caps = ModelCaps;
    type Layout = StationModel;
}

impl TxTypes for Transmit<'_, '_> {
    type Link<I: InterfaceRole> = ();
    type Ack = ();
    type BlockAck = ();
    type Denial = ();
}

impl<'id>
    TxPort<
        QueueId<1>,
        Frame,
        SinglePlan<'id, ModelCaps>,
        AggregatePlan<'id, ModelCaps>,
        BYTES,
        BUFFERS,
    > for Transmit<'_, 'id>
{
    fn lay<I: InterfaceRole>(
        &mut self,
        queue: QueueId<1>,
        link: &(),
        record: Frame,
        write: impl FnOnce(&mut [u8]) -> Length<BYTES>,
    ) -> Result<(), NoBuffer> {
        TxPort::<_, _, SinglePlan<'id, ModelCaps>, AggregatePlan<'id, ModelCaps>, BYTES, BUFFERS>::lay::<I>(
            &mut self.book,
            queue,
            link,
            record,
            write,
        )
    }

    fn publish<K: Ieee80211Capabilities>(
        &mut self,
        queue: QueueId<1>,
        publication: &mut impl Publish<
            Frame,
            SinglePlan<'id, ModelCaps>,
            AggregatePlan<'id, ModelCaps>,
            K,
        >,
    ) -> Published {
        self.book.publish(queue, publication)
    }

    fn settle<T: Settlement<Frame>>(
        &mut self,
        ended: impl FnOnce(
            QueueId<1>,
            SentOf<Self, SinglePlan<'id, ModelCaps>, AggregatePlan<'id, ModelCaps>>,
        ) -> T,
    ) -> Option<T> {
        self.book.settle(ended)
    }

    fn queue(&self, queue: QueueId<1>) -> QueueNow<BUFFERS> {
        TxPort::<_, _, SinglePlan<'id, ModelCaps>, AggregatePlan<'id, ModelCaps>, BYTES, BUFFERS>::queue(
            &self.book,
            queue,
        )
    }

    fn air(&self, category: WmmAccessCategory) -> HardwareIs {
        TxPort::<
            QueueId<1>,
            _,
            SinglePlan<'id, ModelCaps>,
            AggregatePlan<'id, ModelCaps>,
            BYTES,
            BUFFERS,
        >::air(&self.book, category)
    }

    fn withdraw(&mut self, queue: QueueId<1>) -> Option<Frame> {
        TxPort::<_, _, SinglePlan<'id, ModelCaps>, AggregatePlan<'id, ModelCaps>, BYTES, BUFFERS>::withdraw(
            &mut self.book,
            queue,
        )
    }
}

/// Two MSDUs laid by the plane go in one aggregate through the book and
/// the device, their bytes the plane's MPDUs; the first acknowledged leaves
/// the book, the second is kept, marked Retry where it lies and sent again
/// alone, and its acknowledgement empties the book. Each chain starts with
/// the largest remaining lifetime among its frames: the newer frame's.
#[test]
fn msdus_go_from_the_plane_through_the_book_and_their_records_come_back() {
    installed(
        |Installed {
             port: model,
             mut gate,
         }| {
            let single = model.rate(PhyRate::Legacy(LegacyRate::Ofdm24M)).unwrap();
            let aggregate = model.ampdu_rate(model.rate(ht()).unwrap()).unwrap();
            let mut rates = World::rates(single, aggregate);
            let mut place = MaybeUninit::uninit();
            let book = Book::<Frame, (), BUFFERS, QUEUES, TIDS>::place(
                &mut place,
                ByCategory::from_fn(queue_of),
            );
            let mut device = Chips::new();
            let mut tx = Transmit {
                book: BookPort {
                    book,
                    device: &mut device,
                },
                brand: PhantomData,
            };
            let open = link(LinkProtection::Open);
            let mut plane = DataPlane::new(open.bss);
            plane.link(ACCESS_POINT_PEER, open.peer, EIGHT);
            plane.agreement(
                QueueId::of_tid(BE),
                Some(TxWindow::new(SequenceNumber::ZERO, 8)),
            );
            // The link's lifetime is 100 ms (100 000 µs). The first MSDU is
            // admitted at 1 µs, the second 40 TU later; the chain starts 60 TU
            // after the first, its retry 90 TU after it.
            let tu = |units: u64| Instant::from_micros(1 + units * 1024);
            let mut sequences = [SequenceCounter::new(SequenceNumber::ZERO); 8];
            for tag in 1..=2 {
                let now = tu(if tag == 1 { 0 } else { 40 });
                let mut numbers =
                    TxNumbers::new(SequenceCounter::new(SequenceNumber::ZERO), Some(sequences));
                let intake = plane.intake::<Station, _, _, _, _>(
                    &mut tx,
                    |_| true,
                    &(),
                    Offered {
                        peer: ACCESS_POINT_PEER,
                        frame: &ethernet(tag, PAYLOAD),
                        priority: BE,
                        now,
                    },
                    &mut numbers,
                    None::<&mut InstalledCcmpTxKey<TestKey>>,
                );
                assert_eq!(intake, Intake::Taken(BE));
                sequences = numbers.into_parts().1.unwrap();
            }
            assert_eq!(
                tx.queue(QueueId::of_tid(BE)).laid.get(),
                2,
                "the book holds both"
            );

            let gate = &open_view(&mut gate);
            assert_eq!(
                plane.publish(
                    &mut tx,
                    gate,
                    |_| true,
                    QueueSet::first,
                    Starting {
                        now: tu(60),
                        rates: &mut rates,
                        draws: &mut crate::model::FixedDraws,
                    },
                    &mut (),
                ),
                Publishing::Went
            );
            assert_eq!(tx.air(BEST_EFFORT), HardwareIs::Sending);
            let chain = tx.book.device.sent.last().unwrap().clone();
            assert_eq!(chain.len(), 2, "one aggregate of both");
            assert_eq!(
                tx.book.device.lifetimes,
                [78],
                "the aggregate starts with its newer frame's 100 000 - 20 × 1 024 µs rounded up, \
             not the older's 38 TU"
            );
            for (frame, (tag, number)) in chain.iter().zip([(1, 0), (2, 1)]) {
                // A QoS data frame, its number, LLC/SNAP and the MSDU's body.
                assert_eq!(frame[0], 0x88);
                assert_eq!(sequence(frame), number);
                assert!(!retried(frame));
                assert_eq!(frame.len(), OPEN_FRONT + PAYLOAD);
                assert_eq!(frame[OPEN_FRONT..], ethernet(tag, PAYLOAD)[14..]);
            }

            // The peer acknowledges the first: it leaves; the second is kept.
            tx.book.device.end(BEST_EFFORT, 0b01);
            let mut told = Told::default();
            let settled = plane
                .completed(&mut tx, tu(60), &mut rates, &mut told)
                .unwrap();
            assert_eq!(settled.queue.tid(), BE);
            assert_eq!(
                told.settled
                    .map(|settled| (settled.acknowledged, settled.retried)),
                Some((1, 1))
            );
            assert_eq!(
                tx.queue(QueueId::of_tid(BE)).laid.get(),
                1,
                "the kept frame waits"
            );
            assert_eq!(tx.air(BEST_EFFORT), HardwareIs::Free);

            // It goes again alone, marked Retry, under its own number.
            assert_eq!(
                plane.publish(
                    &mut tx,
                    gate,
                    |_| true,
                    QueueSet::first,
                    Starting {
                        now: tu(90),
                        rates: &mut rates,
                        draws: &mut crate::model::FixedDraws,
                    },
                    &mut (),
                ),
                Publishing::Went
            );
            let again = tx.book.device.sent.last().unwrap().clone();
            assert_eq!(again.len(), 1);
            assert!(retried(&again[0]));
            assert_eq!(sequence(&again[0]), 1);
            assert_eq!(again[0][OPEN_FRONT..], chain[1][OPEN_FRONT..]);
            assert_eq!(
                tx.book.device.lifetimes,
                [78, 48],
                "its retry starts with what the frame has left: 100 000 - 50 × 1 024 µs rounded up"
            );

            tx.book.device.end(BEST_EFFORT, 0b1);
            let _ = plane
                .completed(&mut tx, tu(90), &mut rates, &mut Told::default())
                .unwrap();
            assert_eq!(
                tx.queue(QueueId::of_tid(BE)).laid.get(),
                0,
                "the book is empty"
            );
        },
    );
}

/// A partial BlockAck that acknowledges the third frame of three: the two
/// before it are kept, neighbours, and stay at the front in the order they
/// went; an MSDU laid after the settlement follows them, and the next
/// aggregate carries the three in that order under their own numbers.
#[test]
fn two_frames_kept_before_an_acknowledged_one_go_again_first_in_their_order() {
    installed(
        |Installed {
             port: model,
             mut gate,
         }| {
            let single = model.rate(PhyRate::Legacy(LegacyRate::Ofdm24M)).unwrap();
            let aggregate = model.ampdu_rate(model.rate(ht()).unwrap()).unwrap();
            let mut rates = World::rates(single, aggregate);
            let mut place = MaybeUninit::uninit();
            let book = Book::<Frame, (), BUFFERS, QUEUES, TIDS>::place(
                &mut place,
                ByCategory::from_fn(queue_of),
            );
            let mut device = Chips::new();
            let mut tx = Transmit {
                book: BookPort {
                    book,
                    device: &mut device,
                },
                brand: PhantomData,
            };
            let open = link(LinkProtection::Open);
            let mut plane = DataPlane::new(open.bss);
            plane.link(ACCESS_POINT_PEER, open.peer, EIGHT);
            plane.agreement(
                QueueId::of_tid(BE),
                Some(TxWindow::new(SequenceNumber::ZERO, 8)),
            );
            let now = Instant::from_micros(1);
            let mut sequences = [SequenceCounter::new(SequenceNumber::ZERO); 8];
            let mut lay = |plane: &mut DataPlane<ModelCaps, 1>, tx: &mut _, tag: u8| {
                let mut numbers =
                    TxNumbers::new(SequenceCounter::new(SequenceNumber::ZERO), Some(sequences));
                let intake = plane.intake::<Station, _, _, _, _>(
                    tx,
                    |_| true,
                    &(),
                    Offered {
                        peer: ACCESS_POINT_PEER,
                        frame: &ethernet(tag, PAYLOAD),
                        priority: BE,
                        now,
                    },
                    &mut numbers,
                    None::<&mut InstalledCcmpTxKey<TestKey>>,
                );
                assert_eq!(intake, Intake::Taken(BE));
                sequences = numbers.into_parts().1.unwrap();
            };
            for tag in 1..=3 {
                lay(&mut plane, &mut tx, tag);
            }
            let gate = &open_view(&mut gate);
            assert_eq!(
                plane.publish(
                    &mut tx,
                    gate,
                    |_| true,
                    QueueSet::first,
                    Starting {
                        now,
                        rates: &mut rates,
                        draws: &mut crate::model::FixedDraws,
                    },
                    &mut (),
                ),
                Publishing::Went
            );
            let chain = tx.book.device.sent.last().unwrap().clone();
            assert_eq!(chain.len(), 3, "one aggregate of the three");

            // The peer acknowledges the third alone: the first two are kept.
            tx.book.device.end(BEST_EFFORT, 0b100);
            let mut told = Told::default();
            let _ = plane
                .completed(&mut tx, now, &mut rates, &mut told)
                .unwrap();
            assert_eq!(
                told.settled
                    .map(|settled| (settled.acknowledged, settled.retried)),
                Some((1, 2))
            );
            lay(&mut plane, &mut tx, 4);
            assert_eq!(tx.queue(QueueId::of_tid(BE)).laid.get(), 3);

            assert_eq!(
                plane.publish(
                    &mut tx,
                    gate,
                    |_| true,
                    QueueSet::first,
                    Starting {
                        now,
                        rates: &mut rates,
                        draws: &mut crate::model::FixedDraws,
                    },
                    &mut (),
                ),
                Publishing::Went
            );
            let again = tx.book.device.sent.last().unwrap().clone();
            let seen: Vec<(u16, bool)> = again
                .iter()
                .map(|frame| (sequence(frame), retried(frame)))
                .collect();
            assert_eq!(seen, [(0, true), (1, true), (3, false)]);
            assert_eq!(again[0][OPEN_FRONT..], chain[0][OPEN_FRONT..]);
            assert_eq!(again[1][OPEN_FRONT..], chain[1][OPEN_FRONT..]);
            assert_eq!(again[2][OPEN_FRONT..], ethernet(4, PAYLOAD)[14..]);

            // Its numbers are 0, 1 and 3.
            tx.book.device.end(BEST_EFFORT, 0b1011);
            let _ = plane
                .completed(&mut tx, now, &mut rates, &mut Told::default())
                .unwrap();
            assert_eq!(
                tx.queue(QueueId::of_tid(BE)).laid.get(),
                0,
                "the book is empty"
            );
        },
    );
}
