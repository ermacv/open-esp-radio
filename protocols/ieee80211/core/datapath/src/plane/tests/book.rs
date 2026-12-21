//! The plane over the transmit book and a model of the book's device: the
//! product's path of a frame, from the plane's lay through the book's
//! publication and the device's chain to the settlement that hands the
//! record back to the plane. The model's port lends the rates and the gate
//! alone; the frames go through the book.

use super::*;
use core::marker::PhantomData;
use core::mem::MaybeUninit;
use oer_chips_family_radio_ieee80211_transmit_book::{
    AirIs, AirNow, Book, Device, DeviceTypes, Ended as ChainEnded, Free, Linked, Observation,
    OnAir, Port as BookPort, Settled as ChainSettled,
};
use oer_portable_bounded::{Index, Length};
use oer_protocols_ieee80211_contracts_port::{
    Air as AirOfEnd, BlockAckReport, ByCategory, Contention, HardwareIs, Ieee80211Capabilities,
    InterfaceRole, NoBuffer, PortBase, Publish, Published, QueueNow, SentOf, Settlement, SingleEnd,
    TxOutcome, TxPort, TxTypes, Withdrawn,
};
use oer_protocols_ieee80211_testing_model::StationModel;

/// The book's buffers, of `BYTES` octets each.
const BUFFERS: usize = 8;
const BYTES: usize = 256;
/// A hardware queue an access category.
const QUEUES: usize = 4;

/// The hardware queue of `category`.
fn queue_of(category: WmmAccessCategory) -> Index<QUEUES> {
    Index::new(category as usize).expect("four hardware queues")
}

/// What the peer acknowledged of a chain, by the frames' positions: the
/// model's observation of each end.
#[derive(Clone, Copy, Debug)]
struct Answered(u64);

/// The air of every end in the model.
const AIR: AirOfEnd = AirOfEnd {
    transmissions: NonZeroU16::MIN,
    rate: PhyRate::Legacy(LegacyRate::Ofdm24M),
};

impl Observation for Answered {
    type Ack = ();
    type BlockAck = ();
    type Denial = ();

    fn single(self) -> SingleOutcome<(), ()> {
        TxOutcome::Ended(if self.0 & 1 == 1 {
            SingleEnd::Delivered {
                air: AIR,
                response: SingleResponse::Ack(()),
            }
        } else {
            SingleEnd::AckTimeout(AIR)
        })
    }

    fn aggregate(self) -> (AggregateOutcome<(), ()>, FrameSet) {
        let end = if self.0 == 0 {
            AggregateEnd::AckTimeout(AIR)
        } else {
            AggregateEnd::Delivered {
                air: AIR,
                report: BlockAckReport::new(SequenceNumber::ZERO, self.0),
                ack: (),
            }
        };
        (TxOutcome::Ended(end), FrameSet::from_bits(self.0))
    }
}

/// A hardware queue in the model: free, a chain on the air, or a chain
/// ended with what the peer acknowledged. A chain holds the value the book
/// gave it.
enum Queue<C> {
    Free,
    OnAir(C),
    Ended(C, Answered),
}

/// The device's model: its buffers' bytes and lengths, its hardware
/// queues, and each chain's frames as they went.
struct Model<C> {
    buffers: [[u8; BYTES]; BUFFERS],
    lengths: [usize; BUFFERS],
    queues: [Queue<C>; QUEUES],
    sent: Vec<Vec<Vec<u8>>>,
    /// Each chain's remaining lifetime as it started, in TU.
    lifetimes: Vec<u16>,
}

impl<C> Model<C> {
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
        let Queue::OnAir(chain) = core::mem::replace(queue, Queue::Free) else {
            panic!("a chain is on the air");
        };
        *queue = Queue::Ended(chain, Answered(acked));
    }

    /// The bytes of the frame in `buffer`.
    fn frame(&self, buffer: Index<BUFFERS>) -> Vec<u8> {
        buffer.entry(&self.buffers)[..buffer.read(&self.lengths)].to_vec()
    }
}

struct FreeView<'d, C>(&'d mut Model<C>, Index<QUEUES>);
struct LinkedView<'d, C>(&'d mut Model<C>, Index<QUEUES>, Vec<Index<BUFFERS>>);
/// A chain on the air: it ends only by [`Model::end`].
struct OnAirView<'d, C>(PhantomData<&'d mut Model<C>>);
struct EndedView<'d, C>(&'d mut Model<C>, Index<QUEUES>);

impl<C> DeviceTypes for Model<C> {
    type Link<I: InterfaceRole> = ();
    type Observation = Answered;
}

impl<C: Copy, S, A> Device<BUFFERS, BYTES, QUEUES, C, S, A> for Model<C> {
    type Free<'d>
        = FreeView<'d, C>
    where
        C: 'd;
    type OnAir<'d>
        = OnAirView<'d, C>
    where
        C: 'd;
    type Ended<'d>
        = EndedView<'d, C>
    where
        C: 'd;

    fn air_is(&self, hardware: Index<QUEUES>) -> AirIs<C> {
        match hardware.entry(&self.queues) {
            Queue::Free => AirIs::Free,
            Queue::OnAir(chain) => AirIs::Sending(*chain),
            Queue::Ended(chain, _) => AirIs::Ended(*chain),
        }
    }

    fn air(
        &mut self,
        hardware: Index<QUEUES>,
    ) -> AirNow<FreeView<'_, C>, OnAirView<'_, C>, EndedView<'_, C>> {
        match hardware.entry(&self.queues) {
            Queue::Free => AirNow::Free(FreeView(self, hardware)),
            Queue::OnAir(..) => AirNow::OnAir(OnAirView(PhantomData)),
            Queue::Ended(..) => AirNow::Ended(EndedView(self, hardware)),
        }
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

impl<'d, C, S, A> Free<BUFFERS, C, S, A> for FreeView<'d, C> {
    type Linked = LinkedView<'d, C>;
    type OnAir = OnAirView<'d, C>;

    fn rewrite(&mut self, buffer: Index<BUFFERS>, write: impl FnOnce(&mut [u8])) {
        let length = buffer.read(&self.0.lengths);
        write(&mut buffer.slot(&mut self.0.buffers)[..length]);
    }

    fn link_single(self, first: Index<BUFFERS>, _plan: &S) -> LinkedView<'d, C> {
        LinkedView(self.0, self.1, std::vec![first])
    }

    fn link_aggregate(
        self,
        first: Index<BUFFERS>,
        rest: impl Iterator<Item = Index<BUFFERS>>,
        _plan: &A,
    ) -> LinkedView<'d, C> {
        LinkedView(
            self.0,
            self.1,
            core::iter::once(first).chain(rest).collect(),
        )
    }
}

impl<'d, C> Linked<C> for LinkedView<'d, C> {
    type OnAir = OnAirView<'d, C>;

    fn start<K: Ieee80211Capabilities>(
        self,
        chain: C,
        _contention: Contention<K>,
        lifetime: RemainingLifetime,
    ) -> OnAirView<'d, C> {
        let Self(model, hardware, frames) = self;
        let sent = frames.iter().map(|at| model.frame(*at)).collect();
        model.sent.push(sent);
        model.lifetimes.push(lifetime.time_units().get());
        *hardware.slot(&mut model.queues) = Queue::OnAir(chain);
        OnAirView(PhantomData)
    }
}

impl<'d, C> OnAir for OnAirView<'d, C> {
    type Ended = EndedView<'d, C>;

    fn ended(self) -> Result<EndedView<'d, C>, Self> {
        Err(self)
    }
}

impl<'d, C> ChainEnded<C> for EndedView<'d, C> {
    type Free = FreeView<'d, C>;
    type Observation = Answered;

    fn settle(self) -> Result<ChainSettled<FreeView<'d, C>, C, Answered>, Self> {
        let Self(model, hardware) = self;
        match core::mem::replace(hardware.slot(&mut model.queues), Queue::Free) {
            Queue::Ended(chain, observation) => Ok(ChainSettled {
                free: FreeView(model, hardware),
                chain,
                observation,
            }),
            other => {
                *hardware.slot(&mut model.queues) = other;
                Err(Self(model, hardware))
            }
        }
    }
}

/// The plans of the plane's chains on the model's capabilities.
type Plans<'id> = (SinglePlan<'id, ModelCaps>, AggregatePlan<'id, ModelCaps>);
/// The device's model carrying the book's value of a chain of the plane's
/// plans.
type Chips<'id> = Model<
    oer_chips_family_radio_ieee80211_transmit_book::Chain<
        SinglePlan<'id, ModelCaps>,
        AggregatePlan<'id, ModelCaps>,
    >,
>;

/// The plane's transmit side: the book and the device lent together, with
/// the capabilities and the layout of the model's installation.
struct Transmit<'a, 'id> {
    book: BookPort<'a, Frame<1>, Chips<'id>, BUFFERS, QUEUES>,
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
        WmmAccessCategory,
        Frame<1>,
        SinglePlan<'id, ModelCaps>,
        AggregatePlan<'id, ModelCaps>,
        BYTES,
        BUFFERS,
    > for Transmit<'_, 'id>
{
    fn lay<I: InterfaceRole>(
        &mut self,
        queue: WmmAccessCategory,
        link: &(),
        record: Frame<1>,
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
        queue: WmmAccessCategory,
        publication: &mut impl Publish<
            Frame<1>,
            SinglePlan<'id, ModelCaps>,
            AggregatePlan<'id, ModelCaps>,
            K,
        >,
    ) -> Published {
        self.book.publish(queue, publication)
    }

    fn settle<T: Settlement<Frame<1>>>(
        &mut self,
        ended: impl FnOnce(
            WmmAccessCategory,
            SentOf<Self, SinglePlan<'id, ModelCaps>, AggregatePlan<'id, ModelCaps>>,
        ) -> T,
    ) -> Option<T> {
        self.book.settle(ended)
    }

    fn queue(&self, queue: WmmAccessCategory) -> QueueNow<BUFFERS> {
        TxPort::<_, _, SinglePlan<'id, ModelCaps>, AggregatePlan<'id, ModelCaps>, BYTES, BUFFERS>::queue(
            &self.book,
            queue,
        )
    }

    fn withdraw(
        &mut self,
        queue: WmmAccessCategory,
        chosen: impl FnMut(&Frame<1>) -> bool,
    ) -> Withdrawn<Frame<1>> {
        TxPort::<_, _, SinglePlan<'id, ModelCaps>, AggregatePlan<'id, ModelCaps>, BYTES, BUFFERS>::withdraw(
            &mut self.book,
            queue,
            chosen,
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
    installed(|Installed { port: model, gate }| {
        let single = model.rate(PhyRate::Legacy(LegacyRate::Ofdm24M)).unwrap();
        let aggregate = model.ampdu_rate(model.rate(ht()).unwrap()).unwrap();
        let mut rates = World::rates(single, aggregate);
        let mut place = MaybeUninit::uninit();
        let book =
            Book::<Frame<1>, BUFFERS, QUEUES>::place(&mut place, ByCategory::from_fn(queue_of));
        let mut device = Chips::new();
        let mut tx = Transmit {
            book: BookPort {
                book,
                device: &mut device,
            },
            brand: PhantomData,
        };
        let mut plane = DataPlane::new();
        plane.link(link(LinkProtection::Open));
        plane.aggregate_rate(Some(AggregateRate {
            rate: ht(),
            max_subframes: 8,
            max_length: 65_535,
        }));
        plane.agreement(BE, Some(TxWindow::new(SequenceNumber::ZERO, 8)));
        // The link's lifetime is 100 ms (100 000 µs). The first MSDU is
        // admitted at 1 µs, the second 40 TU later; the chain starts 60 TU
        // after the first, its retry 90 TU after it.
        let tu = |units: u64| Instant::from_micros(1 + units * 1024);
        let mut sequences = [SequenceCounter::new(SequenceNumber::ZERO); 8];
        for tag in 1..=2 {
            let now = tu(if tag == 1 { 0 } else { 40 });
            let mut numbers =
                TxNumbers::new(SequenceCounter::new(SequenceNumber::ZERO), Some(sequences));
            let intake = plane.intake(
                &mut tx,
                &(),
                Offered {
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
        assert_eq!(tx.queue(BEST_EFFORT).laid.get(), 2, "the book holds both");

        let gate = gate.open_gate().unwrap();
        assert_eq!(
            plane.publish(
                &mut tx,
                gate,
                tu(60),
                &mut rates,
                &mut (),
                &mut crate::model::FixedDraws
            ),
            Publishing::Went
        );
        assert_eq!(tx.queue(BEST_EFFORT).hardware, HardwareIs::Sending);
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
        assert_eq!(settled.of.map(|(_, tid)| tid), Some(BE));
        assert_eq!(
            told.settled
                .map(|settled| (settled.acknowledged, settled.retried)),
            Some((1, 1))
        );
        assert_eq!(tx.queue(BEST_EFFORT).laid.get(), 1, "the kept frame waits");
        assert_eq!(tx.queue(BEST_EFFORT).hardware, HardwareIs::Free);

        // It goes again alone, marked Retry, under its own number.
        assert_eq!(
            plane.publish(
                &mut tx,
                gate,
                tu(90),
                &mut rates,
                &mut (),
                &mut crate::model::FixedDraws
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
        assert_eq!(tx.queue(BEST_EFFORT).laid.get(), 0, "the book is empty");
    });
}

/// A partial BlockAck that acknowledges the third frame of three: the two
/// before it are kept, neighbours, and stay at the front in the order they
/// went; an MSDU laid after the settlement follows them, and the next
/// aggregate carries the three in that order under their own numbers.
#[test]
fn two_frames_kept_before_an_acknowledged_one_go_again_first_in_their_order() {
    installed(|Installed { port: model, gate }| {
        let single = model.rate(PhyRate::Legacy(LegacyRate::Ofdm24M)).unwrap();
        let aggregate = model.ampdu_rate(model.rate(ht()).unwrap()).unwrap();
        let mut rates = World::rates(single, aggregate);
        let mut place = MaybeUninit::uninit();
        let book =
            Book::<Frame<1>, BUFFERS, QUEUES>::place(&mut place, ByCategory::from_fn(queue_of));
        let mut device = Chips::new();
        let mut tx = Transmit {
            book: BookPort {
                book,
                device: &mut device,
            },
            brand: PhantomData,
        };
        let mut plane = DataPlane::new();
        plane.link(link(LinkProtection::Open));
        plane.aggregate_rate(Some(AggregateRate {
            rate: ht(),
            max_subframes: 8,
            max_length: 65_535,
        }));
        plane.agreement(BE, Some(TxWindow::new(SequenceNumber::ZERO, 8)));
        let now = Instant::from_micros(1);
        let mut sequences = [SequenceCounter::new(SequenceNumber::ZERO); 8];
        let mut lay = |plane: &mut DataPlane<ModelCaps>, tx: &mut _, tag: u8| {
            let mut numbers =
                TxNumbers::new(SequenceCounter::new(SequenceNumber::ZERO), Some(sequences));
            let intake = plane.intake(
                tx,
                &(),
                Offered {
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
        let gate = gate.open_gate().unwrap();
        assert_eq!(
            plane.publish(
                &mut tx,
                gate,
                now,
                &mut rates,
                &mut (),
                &mut crate::model::FixedDraws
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
        assert_eq!(tx.queue(BEST_EFFORT).laid.get(), 3);

        assert_eq!(
            plane.publish(
                &mut tx,
                gate,
                now,
                &mut rates,
                &mut (),
                &mut crate::model::FixedDraws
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

        tx.book.device.end(BEST_EFFORT, 0b111);
        let _ = plane
            .completed(&mut tx, now, &mut rates, &mut Told::default())
            .unwrap();
        assert_eq!(tx.queue(BEST_EFFORT).laid.get(), 0, "the book is empty");
    });
}
