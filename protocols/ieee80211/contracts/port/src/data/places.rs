//! The places of the radio's chains: a queue's and a long chain's, each the
//! contract's sum of the states it may be in. A holder lends a place by
//! `&mut`; the place answers the proof of its state ([`QueuePlace::state`],
//! [`LongPlace::state`]), and a transition is the proof's method, which
//! calls the port's sealed primitive and writes the place's next state. No
//! holder takes a right out of a place or puts one back: the contract,
//! which alone builds a right, writes the next state from the last.

use core::marker::PhantomData;

use oer_portable_time::Instant;
use oer_protocols_ieee80211_wire::qos::{Tid, WmmAccessCategory};

use super::{
    AggregatePpdu, Brand, Complete, EndRead, FrameSet, HEADROOM, HeaderLen, Layout, LongChain,
    LongEndOf, LongIn, OneEndOf, Queue, QueueRight, QueueRightOf, Sealed, TransmitPort, TxFacts,
};
use crate::{ByCategory, GateOpen, InterfaceRole, MpduLength, PortRate, RetryPlan, Stopped};

/// How a queue's chain of one goes: its one frame as one MPDU, of a kind
/// that names the response it solicits. A chain of one is never an
/// aggregate.
pub enum OnePpdu<'id, K> {
    /// Acknowledged, by this plan: data, or a frame a role writes to an
    /// individual receiver (a directed Probe Request, EAPOL).
    Acked(RetryPlan<PortRate<'id, K>>),
    /// Individually addressed, soliciting no ACK and saying so, at a rate
    /// that carries one without it.
    NoAck {
        /// Its checked unacknowledged header and its MPDU's length.
        frame: crate::SizedFrame<crate::NoAckHeader, K>,
        /// The rate.
        rate: crate::SupportedNoAck<'id, K>,
    },
    /// Group-addressed, soliciting no response.
    Group {
        /// Its checked group receiver, header and MPDU length.
        frame: crate::SizedFrame<crate::HeaderSpec<oer_protocols_ieee802_wire::GroupAddress>, K>,
        /// The rate.
        rate: PortRate<'id, K>,
    },
    /// A BlockAckReq, soliciting a BlockAck, at a non-HT rate.
    BlockAckRequest {
        /// The peer asked to return its Block Ack state.
        receiver: oer_protocols_ieee802_wire::IndividualAddress,
        /// The address of the requesting transmitter.
        transmitter: oer_protocols_ieee802_wire::Eui48,
        /// The traffic identifier of the agreement.
        tid: Tid,
        /// The first sequence number requested in the window.
        starting_sequence: oer_protocols_ieee80211_wire::sequence::SequenceNumber,
        /// The non-HT rates and retry budget of the request.
        plan: RetryPlan<crate::LegacyPortRate<'id, K>>,
    },
}

/// How a long chain goes: its first frame as one MPDU, or an aggregate.
pub enum LongPpdu<'id, K> {
    /// The chain's first frame as one MPDU, acknowledged, by this plan.
    Single(RetryPlan<PortRate<'id, K>>),
    /// The longest prefix the rate admits as an A-MPDU; if that prefix is
    /// one frame, that frame as one MPDU by its `alone`.
    Aggregate(AggregatePpdu<'id, K>),
}

impl<K> Clone for OnePpdu<'_, K> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<K> Copy for OnePpdu<'_, K> {}
impl<K> Clone for LongPpdu<'_, K> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<K> Copy for LongPpdu<'_, K> {}

/// A queue's right while a chain is on it: busy on the air, or ended and
/// not yet settled. One variant of the place for both, so that an edge
/// between them writes this alone and what the holder keeps stays where
/// it lies.
enum Flight<B, E> {
    /// The chain is on the air.
    Busy(B),
    /// The chain ended, its end read; not yet settled.
    Ended(E),
}

/// A flight of the port `P`.
type FlightOf<'id, P> =
    Flight<<P as TransmitPort<'id>>::QueueBusy, <P as TransmitPort<'id>>::QueueEnded>;

/// The state of a queue's place, with the port's right of the queue in
/// it. Every edge lends the right it ends to the port's sealed primitive
/// and writes the successor the port answers over it, in this module
/// alone.
enum QueueState<'id, P: TransmitPort<'id>, T> {
    /// Closed: the data is stopped, and the port holds no right of the
    /// queue the place could lend.
    Closed,
    /// Free, its chain of one idle: the queue's idle right.
    Free(P::QueueIdle),
    /// Its chain of one on the air or ended, with what its holder keeps of
    /// that frame.
    One { flight: FlightOf<'id, P>, data: T },
    /// Carried by a long chain on the air or ended.
    Carried(FlightOf<'id, P>),
}

/// A queue's place, of the queue of its category: free with its idle
/// right, its chain of one on the air or ended (with `T`, what its holder
/// keeps of that frame), or carried by a long chain. A holder has no way to
/// the queue or its right but through the place's transitions
/// (`tests/ui/a_queue_stays_in_its_place.rs`).
pub struct QueuePlace<'id, P: TransmitPort<'id>, T = ()> {
    category: WmmAccessCategory,
    state: QueueState<'id, P, T>,
    brand: Brand<'id>,
}

impl<'id, P: TransmitPort<'id>, T> core::fmt::Debug for QueuePlace<'id, P, T> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_struct("QueuePlace")
            .field("category", &self.category)
            .field("now", &self.now())
            .finish()
    }
}

/// What a queue's place is now, read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum QueueIs {
    /// Closed: the data is stopped.
    Closed,
    /// Free, its chain of one idle.
    Free,
    /// Its chain of one on the air.
    One,
    /// Its chain of one ended, not yet settled.
    OneEnded,
    /// Carried by a long chain.
    Carried,
}

/// The proof of a queue's place's state, borrowing the place: its
/// transitions are the proof's.
pub enum QueueNow<'p, 'id, P: TransmitPort<'id>, T> {
    /// Closed: nothing goes until the data's next start opens it.
    Closed,
    /// Free: its chain of one may go, or a long chain may take it.
    Free(FreeQueue<'p, 'id, P, T>),
    /// Its chain of one is on the air.
    One(OneOnAir<'p, 'id, P, T>),
    /// Its chain of one ended.
    OneEnded(OneEnded<'p, 'id, P, T>),
    /// Carried: the long chain gives it back at its settlement.
    Carried,
}

/// A free queue's place.
pub struct FreeQueue<'p, 'id, P: TransmitPort<'id>, T> {
    place: &'p mut QueuePlace<'id, P, T>,
}

/// A queue's place whose chain of one is on the air.
pub struct OneOnAir<'p, 'id, P: TransmitPort<'id>, T> {
    place: &'p mut QueuePlace<'id, P, T>,
}

/// A queue's place whose chain of one ended.
pub struct OneEnded<'p, 'id, P: TransmitPort<'id>, T> {
    place: &'p mut QueuePlace<'id, P, T>,
}

macro_rules! proof_debug {
    ($($proof:ident),*) => {$(
        impl<'id, P: TransmitPort<'id>, T> core::fmt::Debug for $proof<'_, 'id, P, T> {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                f.debug_tuple(stringify!($proof)).field(&*self.place).finish()
            }
        }
    )*};
}
proof_debug!(FreeQueue, OneOnAir, OneEnded);

impl<'id, P: TransmitPort<'id>, T> QueuePlace<'id, P, T> {
    const fn closed(category: WmmAccessCategory) -> Self {
        Self {
            category,
            state: QueueState::Closed,
            brand: PhantomData,
        }
    }

    const fn free(category: WmmAccessCategory, idle: P::QueueIdle) -> Self {
        Self {
            category,
            state: QueueState::Free(idle),
            brand: PhantomData,
        }
    }

    /// The queue's category.
    pub const fn category(&self) -> WmmAccessCategory {
        self.category
    }

    /// What the place is now.
    pub const fn now(&self) -> QueueIs {
        match self.state {
            QueueState::Closed => QueueIs::Closed,
            QueueState::Free(_) => QueueIs::Free,
            QueueState::One {
                flight: Flight::Busy(_),
                ..
            } => QueueIs::One,
            QueueState::One {
                flight: Flight::Ended(_),
                ..
            } => QueueIs::OneEnded,
            QueueState::Carried(_) => QueueIs::Carried,
        }
    }

    /// What its holder keeps of its chain of one on the air or ended.
    pub const fn one(&self) -> Option<&T> {
        match &self.state {
            QueueState::One { data, .. } => Some(data),
            QueueState::Closed | QueueState::Free(_) | QueueState::Carried(_) => None,
        }
    }

    /// The proof of the place's state.
    pub const fn state(&mut self) -> QueueNow<'_, 'id, P, T> {
        match self.state {
            QueueState::Closed => QueueNow::Closed,
            QueueState::Free(_) => QueueNow::Free(FreeQueue { place: self }),
            QueueState::One {
                flight: Flight::Busy(_),
                ..
            } => QueueNow::One(OneOnAir { place: self }),
            QueueState::One {
                flight: Flight::Ended(_),
                ..
            } => QueueNow::OneEnded(OneEnded { place: self }),
            QueueState::Carried(_) => QueueNow::Carried,
        }
    }

    /// The queue, as the contract rebuilds it for a primitive.
    const fn queue(&self) -> Queue<'id> {
        Queue {
            category: self.category,
            brand: PhantomData,
        }
    }

    /// The right as it is, for the port's close, the place left closed;
    /// what the holder kept of a chain of one goes to `kept`. A closed
    /// place has none.
    fn close(&mut self, kept: &mut impl FnMut(T)) -> Option<QueueRightOf<'id, P>> {
        // RIGHTS: the place's right leaves for the port's close, and the
        // place is written closed in its stead.
        let flight = match core::mem::replace(&mut self.state, QueueState::Closed) {
            QueueState::Closed => return None,
            QueueState::Free(idle) => return Some(QueueRight::Idle(idle)),
            QueueState::One { flight, data } => {
                kept(data);
                flight
            }
            QueueState::Carried(flight) => flight,
        };
        Some(match flight {
            Flight::Busy(busy) => QueueRight::Busy(busy),
            Flight::Ended(ended) => QueueRight::Ended(ended),
        })
    }
}

/// The one frame of a queue's chain of one: for `link` of its interface and
/// `tid`, its body by its handle, and its header, written into the headroom
/// the port lends.
pub struct OneFrame<'l, L, M, H> {
    /// The link it is sent on, of its interface.
    pub link: &'l L,
    /// Its traffic identifier.
    pub tid: Tid,
    /// Its body, by its memory's handle.
    pub body: M,
    /// Its header's writer.
    pub header: H,
}

impl<'p, 'id, P: TransmitPort<'id>, T> FreeQueue<'p, 'id, P, T> {
    /// The queue's category.
    pub const fn category(&self) -> WmmAccessCategory {
        self.place.category
    }

    /// Send `frame` in the queue's chain of one, published as `how`;
    /// `data` is what the holder keeps of it until its end. A free chain of
    /// one takes its one frame: nothing is refused.
    pub fn send<I: InterfaceRole, H>(
        self,
        port: &mut P,
        frame: OneFrame<'_, P::Link<I>, P::Memory, H>,
        how: OnePpdu<'id, P::Caps>,
        gate: &GateOpen<'id>,
        now: Instant,
        data: T,
    ) -> OneOnAir<'p, 'id, P, T>
    where
        H: FnOnce(&mut [u8; HEADROOM]) -> HeaderLen,
    {
        let OneFrame {
            link,
            tid,
            body,
            header,
        } = frame;
        let place = self.place;
        let queue = place.queue();
        // RIGHTS: a free view is made of a free place only
        // ([`QueuePlace::state`]); the idle right is lent and its successor
        // written over it.
        if let QueueState::Free(idle) = &place.state {
            port.open_chain(Sealed::new(), &queue, link, tid);
            port.write_frame(Sealed::new(), &queue, body, header);
            let busy = port.publish_one(Sealed::new(), &queue, idle, how, gate, now);
            place.state = QueueState::One {
                flight: Flight::Busy(busy),
                data,
            };
        }
        OneOnAir { place }
    }
}

impl<'p, 'id, P: TransmitPort<'id>, T> OneOnAir<'p, 'id, P, T> {
    /// The queue's category.
    pub const fn category(&self) -> WmmAccessCategory {
        self.place.category
    }

    /// What the holder keeps of the frame.
    pub const fn data(&self) -> Option<&T> {
        self.place.one()
    }

    /// The frame's end, once it ended: the place ended, and the end read
    /// in place.
    ///
    /// # Errors
    ///
    /// The place, still on the air: the frame has not ended.
    pub fn ended<'a>(
        self,
        port: &'a mut P,
        facts: TxFacts,
        now: Instant,
    ) -> Result<EndRead<'a, OneEnded<'p, 'id, P, T>, OneEndOf<'id, P>>, Self> {
        let place = self.place;
        let queue = place.queue();
        // RIGHTS: an on-air view is made of a place whose chain of one is
        // busy; the busy right is lent and the ended one, its successor,
        // written over it. Nothing changes while the chain is on the air.
        let QueueState::One { flight, .. } = &mut place.state else {
            return Err(Self { place });
        };
        let Flight::Busy(busy) = flight else {
            return Err(Self { place });
        };
        match port.ended_one(Sealed::new(), &queue, busy, facts, now) {
            Some((ended, end)) => {
                *flight = Flight::Ended(ended);
                Ok((OneEnded { place }, end))
            }
            None => Err(Self { place }),
        }
    }
}

impl<'p, 'id, P: TransmitPort<'id>, T> OneEnded<'p, 'id, P, T> {
    /// The queue's category.
    pub const fn category(&self) -> WmmAccessCategory {
        self.place.category
    }

    /// Settle the ended frame: its body goes home and the queue is free
    /// again. What the holder kept of it is read by `kept` once the
    /// settlement is accepted, before the place is free, and ends with
    /// that state; `kept`'s answer comes back.
    ///
    /// # Errors
    ///
    /// The place, on the air again with the queue's busy right: the queue
    /// did not let the chain go, which the hardware must not do. The port
    /// raised its indication; the stop takes the right. `kept` is not
    /// called.
    pub fn settle<R>(
        self,
        port: &mut P,
        home: &mut impl FnMut(P::Memory),
        kept: impl FnOnce(&T) -> R,
    ) -> Result<(FreeQueue<'p, 'id, P, T>, R), OneOnAir<'p, 'id, P, T>> {
        let place = self.place;
        let queue = place.queue();
        // RIGHTS: an ended view is made of a place whose chain of one
        // ended; the ended right is lent and its successor written over
        // the place (idle) or over the flight (busy again).
        let QueueState::One { flight, data } = &mut place.state else {
            return Err(OneOnAir { place });
        };
        let Flight::Ended(ended) = flight else {
            return Err(OneOnAir { place });
        };
        match port.settle_one(Sealed::new(), &queue, ended, home) {
            Ok(idle) => {
                let read = kept(data);
                place.state = QueueState::Free(idle);
                Ok((FreeQueue { place }, read))
            }
            Err(busy) => {
                *flight = Flight::Busy(busy);
                Err(OneOnAir { place })
            }
        }
    }
}

/// The four queues' places, a category each, reached by its category.
pub struct QueuePlaces<'id, P: TransmitPort<'id>, T = ()> {
    places: ByCategory<QueuePlace<'id, P, T>>,
}

impl<'id, P: TransmitPort<'id>, T> core::fmt::Debug for QueuePlaces<'id, P, T> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.debug_list().entries(self.each()).finish()
    }
}

impl<'id, P: TransmitPort<'id>, T> QueuePlaces<'id, P, T> {
    /// The places of the radio's four queues, built once and closed for
    /// the installation's life, with the proof that they are closed. The
    /// four queues are the radio's four, one a category: the installation
    /// has no other.
    pub fn closed(queues: ByCategory<Queue<'id>>) -> (Self, QueuesClosed<'id>) {
        let ByCategory {
            best_effort: Queue { .. },
            background: Queue { .. },
            video: Queue { .. },
            voice: Queue { .. },
        } = queues;
        (
            Self {
                places: ByCategory::from_fn(QueuePlace::closed),
            },
            QueuesClosed { brand: PhantomData },
        )
    }

    /// The data's start: the closed places, as the proof says, each take
    /// their queue's idle right of the opening (`DataPlanePort::lend`).
    pub fn open(&mut self, closed: QueuesClosed<'id>, rights: ByCategory<P::QueueIdle>) {
        let QueuesClosed { .. } = closed;
        // RIGHTS: every place is closed, as the proof says, so no right is
        // written over: each takes its queue's idle right.
        self.places = rights.map(QueuePlace::free);
    }

    /// The reunion of [`QueuePlaces::closed`]: the four queues back from
    /// their closed places, as the proof says.
    pub fn into_queues(self, closed: QueuesClosed<'id>) -> ByCategory<Queue<'id>> {
        let QueuesClosed { brand } = closed;
        self.places.map(|category, _| Queue { category, brand })
    }

    /// The place of the queue of `category`.
    pub const fn at(&self, category: WmmAccessCategory) -> &QueuePlace<'id, P, T> {
        self.places.at(category)
    }

    /// The same, lent.
    pub const fn at_mut(&mut self, category: WmmAccessCategory) -> &mut QueuePlace<'id, P, T> {
        self.places.at_mut(category)
    }

    /// Each place, from the highest priority down.
    pub fn each(&self) -> impl Iterator<Item = &QueuePlace<'id, P, T>> {
        self.places.each().map(|(_, place)| place)
    }

    /// The same, each lent.
    pub fn each_mut(&mut self) -> impl Iterator<Item = &mut QueuePlace<'id, P, T>> {
        self.places.each_mut().map(|(_, place)| place)
    }

    /// The data's stop, which does not wait for the air: each queue's
    /// right as its place holds it, idle, busy or ended, goes to the port's
    /// close, whose closing the radio's stop takes, and every place is left
    /// closed, with the proof. What the holder kept of each chain of one
    /// still on the air or ended goes to `kept`. It cannot refuse.
    pub fn close(
        &mut self,
        port: &mut P,
        mut kept: impl FnMut(T),
    ) -> (<P as crate::RadioPort<'id>>::Closing, QueuesClosed<'id>)
    where
        P: super::DataPlanePort<'id>,
    {
        let rights = ByCategory::from_fn(|category| self.places.at_mut(category).close(&mut kept));
        (
            port.close(Sealed::new(), rights),
            QueuesClosed { brand: PhantomData },
        )
    }
}

/// The proof that the four queues' places are closed: made by their build
/// and by their close, taken by their opening.
#[derive(Debug)]
pub struct QueuesClosed<'id> {
    brand: Brand<'id>,
}

/// The state of a long chain's place.
#[derive(Clone, Copy, Debug)]
enum LongState {
    /// It holds nothing.
    Idle,
    /// Open, holding `frames`.
    Open { frames: u8 },
    /// On the air on the queue of `category`, which it carries: its first
    /// `sent` frames went.
    OnAir {
        sent: u8,
        category: WmmAccessCategory,
    },
    /// Ended on the queue of `category`, not yet settled.
    Ended {
        sent: u8,
        category: WmmAccessCategory,
    },
}

/// A long chain's place, of the marker `M` of its layout's set: idle, open
/// with its frames, or on the air or ended with the queue it carries, whose
/// right stays in that queue's place.
pub struct LongPlace<'id, M, const SLOTS: usize> {
    state: LongState,
    brand: Brand<'id>,
    marker: PhantomData<fn() -> M>,
}

impl<M, const SLOTS: usize> core::fmt::Debug for LongPlace<'_, M, SLOTS> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_struct("LongPlace")
            .field("marker", &core::any::type_name::<M>())
            .field("state", &self.state)
            .finish()
    }
}

/// What a long chain's place is now, read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LongIs {
    /// It holds nothing.
    Idle,
    /// Open, holding this many frames.
    Open(u8),
    /// On the air: its prefix that went, and its queue.
    OnAir(u8, WmmAccessCategory),
    /// Ended: its prefix that went, and its queue.
    Ended(u8, WmmAccessCategory),
}

/// The proof of a long chain's place's state, borrowing the place.
pub enum LongNow<'p, 'id, M, const SLOTS: usize> {
    /// Idle.
    Idle(IdleLong<'p, 'id, M, SLOTS>),
    /// Open.
    Open(OpenLong<'p, 'id, M, SLOTS>),
    /// On the air.
    OnAir(LongOnAir<'p, 'id, M, SLOTS>),
    /// Ended.
    Ended(EndedLong<'p, 'id, M, SLOTS>),
}

/// An idle long chain's place.
pub struct IdleLong<'p, 'id, M, const SLOTS: usize> {
    place: &'p mut LongPlace<'id, M, SLOTS>,
}

/// An open long chain's place, with its frames.
pub struct OpenLong<'p, 'id, M, const SLOTS: usize> {
    place: &'p mut LongPlace<'id, M, SLOTS>,
    frames: u8,
}

/// A long chain's place on the air.
pub struct LongOnAir<'p, 'id, M, const SLOTS: usize> {
    place: &'p mut LongPlace<'id, M, SLOTS>,
    sent: u8,
    category: WmmAccessCategory,
}

/// A long chain's place whose chain ended.
pub struct EndedLong<'p, 'id, M, const SLOTS: usize> {
    place: &'p mut LongPlace<'id, M, SLOTS>,
    sent: u8,
    category: WmmAccessCategory,
}

/// What a long chain's settlement leaves.
pub enum LongSettled<'p, 'id, M, const SLOTS: usize> {
    /// The kept frames stay in their places for the retry.
    Kept(OpenLong<'p, 'id, M, SLOTS>),
    /// The chain holds nothing.
    Idle(IdleLong<'p, 'id, M, SLOTS>),
    /// The queue did not let the chain go, which the hardware must not do:
    /// the chain is on the air again with its queue's busy right, the port
    /// raised its indication, and the stop takes the right.
    OnAir(LongOnAir<'p, 'id, M, SLOTS>),
}

impl<'id, M, const SLOTS: usize> LongPlace<'id, M, SLOTS> {
    /// The place of the idle long chain `chain`.
    pub const fn new(chain: LongChain<'id, M, SLOTS>) -> Self {
        let LongChain { brand, marker } = chain;
        Self {
            state: LongState::Idle,
            brand,
            marker,
        }
    }

    /// What the place is now.
    pub const fn now(&self) -> LongIs {
        match self.state {
            LongState::Idle => LongIs::Idle,
            LongState::Open { frames } => LongIs::Open(frames),
            LongState::OnAir { sent, category } => LongIs::OnAir(sent, category),
            LongState::Ended { sent, category } => LongIs::Ended(sent, category),
        }
    }

    /// The proof of the place's state.
    pub const fn state(&mut self) -> LongNow<'_, 'id, M, SLOTS> {
        match self.state {
            LongState::Idle => LongNow::Idle(IdleLong { place: self }),
            LongState::Open { frames } => LongNow::Open(OpenLong {
                place: self,
                frames,
            }),
            LongState::OnAir { sent, category } => LongNow::OnAir(LongOnAir {
                place: self,
                sent,
                category,
            }),
            LongState::Ended { sent, category } => LongNow::Ended(EndedLong {
                place: self,
                sent,
                category,
            }),
        }
    }

    /// The radio stopped: the place rests, idle. What its chain held is
    /// the port's, ended by the stop's reset; nothing is refused.
    pub const fn rest(&mut self, _stopped: &Stopped<'id>) {
        self.state = LongState::Idle;
    }

    /// The reunion of [`LongPlace::new`]: the long chain back, once the
    /// radio is stopped. Its place is at rest whatever it held: the stop's
    /// reset ended its chain in the port.
    pub const fn into_chain(self, _stopped: &Stopped<'id>) -> LongChain<'id, M, SLOTS> {
        let Self { brand, marker, .. } = self;
        LongChain { brand, marker }
    }

    /// The chain, as the contract rebuilds it for a primitive.
    const fn chain(&self) -> LongChain<'id, M, SLOTS> {
        LongChain {
            brand: PhantomData,
            marker: PhantomData,
        }
    }
}

impl<'p, 'id, M, const SLOTS: usize> IdleLong<'p, 'id, M, SLOTS> {
    /// Open the chain for `link` of the interface `I` and `tid`.
    pub fn open<I: InterfaceRole, P: TransmitPort<'id>>(
        self,
        port: &mut P,
        link: &P::Link<I>,
        tid: Tid,
    ) -> OpenLong<'p, 'id, M, SLOTS>
    where
        M: LongIn<<P::Layout as Layout>::Longs>,
    {
        port.open_chain(Sealed::new(), &self.place.chain(), link, tid);
        self.place.state = LongState::Open { frames: 0 };
        OpenLong {
            place: self.place,
            frames: 0,
        }
    }
}

/// A frame's place in an open long chain, borrowed for one write.
#[must_use = "a place is written once"]
pub struct FramePlace<'a, 'p, 'id, P, M, const SLOTS: usize> {
    port: &'a mut P,
    open: &'a mut OpenLong<'p, 'id, M, SLOTS>,
}

impl<'p, 'id, M, const SLOTS: usize> OpenLong<'p, 'id, M, SLOTS> {
    /// The frames it holds.
    pub const fn frames(&self) -> u8 {
        self.frames
    }

    /// The next frame's place of `length`, or [`Complete`] when its
    /// descriptors are full.
    ///
    /// # Errors
    ///
    /// The chain's descriptors are full.
    pub fn place<'a, P: TransmitPort<'id>>(
        &'a mut self,
        port: &'a mut P,
        length: MpduLength<P::Caps>,
    ) -> Result<FramePlace<'a, 'p, 'id, P, M, SLOTS>, Complete>
    where
        M: LongIn<<P::Layout as Layout>::Longs>,
    {
        port.place_frame(Sealed::new(), &self.place.chain(), self.frames, length)?;
        Ok(FramePlace { port, open: self })
    }

    /// Withdraw its frames: each body goes home, and the chain is idle.
    pub fn withdraw<P: TransmitPort<'id>>(
        self,
        port: &mut P,
        home: &mut impl FnMut(P::Memory),
    ) -> IdleLong<'p, 'id, M, SLOTS>
    where
        M: LongIn<<P::Layout as Layout>::Longs>,
    {
        port.withdraw_chain(Sealed::new(), &self.place.chain(), home);
        self.place.state = LongState::Idle;
        IdleLong { place: self.place }
    }

    /// Publish the chain on the free queue `queue` as `how` says: a single
    /// MPDU its first frame; an aggregate the longest prefix of its frames
    /// the rate admits, one frame at least. The others stay in their places
    /// with no attempt spent. The queue's place is carried, with its busy
    /// right, until the settlement.
    pub fn publish<T, P: TransmitPort<'id>>(
        self,
        queue: FreeQueue<'_, 'id, P, T>,
        port: &mut P,
        how: LongPpdu<'id, P::Caps>,
        gate: &GateOpen<'id>,
        now: Instant,
    ) -> LongOnAir<'p, 'id, M, SLOTS>
    where
        M: LongIn<<P::Layout as Layout>::Longs>,
    {
        let category = queue.place.category;
        let chain = self.place.chain();
        // RIGHTS: a free view is made of a free place only; the idle right
        // is lent and the busy one, its successor, written over it.
        let sent = match &queue.place.state {
            QueueState::Free(idle) => {
                let (sent, busy) = port.publish_long(Sealed::new(), &chain, idle, how, gate, now);
                queue.place.state = QueueState::Carried(Flight::Busy(busy));
                sent
            }
            QueueState::Closed | QueueState::One { .. } | QueueState::Carried(_) => 0,
        };
        self.place.state = LongState::OnAir { sent, category };
        LongOnAir {
            place: self.place,
            sent,
            category,
        }
    }
}

impl<'id, P: TransmitPort<'id>, M: LongIn<<P::Layout as Layout>::Longs>, const SLOTS: usize>
    FramePlace<'_, '_, 'id, P, M, SLOTS>
{
    /// Write the frame: the body by its handle, in place, the header once
    /// into the headroom the port lends.
    pub fn write(self, body: P::Memory, header: impl FnOnce(&mut [u8; HEADROOM]) -> HeaderLen) {
        let Self { port, open } = self;
        port.write_frame(Sealed::new(), &open.place.chain(), body, header);
        open.frames = open.frames.saturating_add(1);
        open.place.state = LongState::Open {
            frames: open.frames,
        };
    }
}

impl<'p, 'id, M, const SLOTS: usize> LongOnAir<'p, 'id, M, SLOTS> {
    /// The queue it is on.
    pub const fn category(&self) -> WmmAccessCategory {
        self.category
    }

    /// The frames of the prefix that went; the others stay in their places
    /// with no attempt spent.
    pub const fn sent(&self) -> FrameSet {
        FrameSet::prefix(self.sent)
    }

    /// How many went: what went is always a prefix.
    pub const fn went(&self) -> u8 {
        self.sent
    }

    /// The chain's end, once it ended: the place ended, and the end read
    /// in place. The busy right is the place's of its queue in `queues`.
    ///
    /// # Errors
    ///
    /// The place, still on the air: the chain has not ended.
    pub fn ended<'a, T, P: TransmitPort<'id>>(
        self,
        port: &'a mut P,
        queues: &mut QueuePlaces<'id, P, T>,
        facts: TxFacts,
        now: Instant,
    ) -> Result<EndRead<'a, EndedLong<'p, 'id, M, SLOTS>, LongEndOf<'id, P>>, Self>
    where
        M: LongIn<<P::Layout as Layout>::Longs>,
    {
        let Self {
            place,
            sent,
            category,
        } = self;
        let chain = place.chain();
        // RIGHTS: a long chain on the air carries its queue busy; the busy
        // right is lent and the ended one, its successor, written over it,
        // with the chain's own state beside. Nothing changes while the
        // chain is on the air.
        let QueueState::Carried(flight) = &mut queues.at_mut(category).state else {
            return Err(Self {
                place,
                sent,
                category,
            });
        };
        let Flight::Busy(busy) = flight else {
            return Err(Self {
                place,
                sent,
                category,
            });
        };
        match port.ended_long(Sealed::new(), &chain, busy, sent, facts, now) {
            Some((ended, end)) => {
                *flight = Flight::Ended(ended);
                place.state = LongState::Ended { sent, category };
                Ok((
                    EndedLong {
                        place,
                        sent,
                        category,
                    },
                    end,
                ))
            }
            None => Err(Self {
                place,
                sent,
                category,
            }),
        }
    }
}

impl<'p, 'id, M, const SLOTS: usize> EndedLong<'p, 'id, M, SLOTS> {
    /// The queue it went on.
    pub const fn category(&self) -> WmmAccessCategory {
        self.category
    }

    /// The frames of the prefix that went.
    pub const fn sent(&self) -> FrameSet {
        FrameSet::prefix(self.sent)
    }

    /// Settle the ended chain: the frames of `keep` stay in their places
    /// for a retry, every other body goes home, and its queue's place is
    /// free again with its idle right.
    pub fn settle<T, P: TransmitPort<'id>>(
        self,
        port: &mut P,
        keep: FrameSet,
        home: &mut impl FnMut(P::Memory),
        queues: &mut QueuePlaces<'id, P, T>,
    ) -> LongSettled<'p, 'id, M, SLOTS>
    where
        M: LongIn<<P::Layout as Layout>::Longs>,
    {
        let Self {
            place,
            sent,
            category,
        } = self;
        let chain = place.chain();
        let queue = queues.at_mut(category);
        // RIGHTS: an ended long chain's queue holds its ended right; it is
        // lent and its successor written over the place (idle) or over the
        // flight (busy again).
        let settled = match &mut queue.state {
            QueueState::Carried(flight) => match flight {
                Flight::Ended(ended) => {
                    match port.settle_chain(Sealed::new(), &chain, ended, sent, keep, home) {
                        Ok((kept, idle)) => {
                            queue.state = QueueState::Free(idle);
                            Some(kept)
                        }
                        Err(busy) => {
                            *flight = Flight::Busy(busy);
                            None
                        }
                    }
                }
                Flight::Busy(_) => None,
            },
            QueueState::Closed | QueueState::Free(_) | QueueState::One { .. } => None,
        };
        match settled {
            Some(0) => {
                place.state = LongState::Idle;
                LongSettled::Idle(IdleLong { place })
            }
            Some(kept) => {
                place.state = LongState::Open { frames: kept };
                LongSettled::Kept(OpenLong {
                    place,
                    frames: kept,
                })
            }
            None => {
                place.state = LongState::OnAir { sent, category };
                LongSettled::OnAir(LongOnAir {
                    place,
                    sent,
                    category,
                })
            }
        }
    }
}
