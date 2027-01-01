//! A radio of two interfaces, a station and an access point, each with a network of its own: one
//! engine sees both as one.

use core::num::NonZeroU16;
use core::task::{Context, Poll};

use oer_portable_time_values::Duration;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_contracts_lower_mac::FrameRoom;
use oer_protocols_ieee80211_core_datapath::engine::{Peer, Whose};
use oer_protocols_ieee80211_core_datapath::lent::LentData;
use oer_protocols_ieee80211_core_datapath::network::{
    Answer, CopiesFrames, First, Gives, GivesPlaces, Grant, GrantWay, LendsUnit, Receives, Room,
    Sends, TakesGrant,
};
use oer_protocols_ieee80211_core_datapath::queues::QueueSet;
use oer_protocols_ieee80211_wire::data::MsduParts;

/// A network's end that says what the network raised into a set that others fill too.
pub trait Raises<const PEERS: usize> {
    /// Put there what was raised since it was asked last.
    fn raises(&mut self, raised: &mut QueueSet<PEERS>);
}

/// What the task that has the engine holds of its networks: [`Radio`](crate::Radio) of one interface, and
/// [`Both`] of two.
pub trait RadioEnd<B, L, const PEERS: usize, const MSDU: usize>:
    Sends<B, PEERS, MSDU> + Receives<L, PEERS>
{
    /// Ready if a network raised something or answered; if not, `cx` hears of it. It stands until
    /// the engine's next intake.
    fn poll_sends(&mut self, cx: &mut Context<'_>) -> Poll<()>;

    /// Ready if there is room for a received unit again, since the engine asked in vain; if not,
    /// `cx` hears of it. It stands until the engine's next receive round.
    fn poll_receives(&mut self, cx: &mut Context<'_>) -> Poll<()>;
}

/// The networks of a radio that is a station and an access point of `CLIENTS` clients.
///
/// **Whose a peer is the engine's names say** ([`Whose::of`]), so a composition keeps no list of it, and one
/// that names another number of clients than its engine has does not build. Each call goes to the one
/// network whose peer it is of; what has no peer goes to both.
pub struct Both<'p, S, A, const CLIENTS: usize> {
    station: &'p mut S,
    access_point: &'p mut A,
}

impl<'p, S, A, const CLIENTS: usize> Both<'p, S, A, CLIENTS> {
    /// The radio's ends of the two networks, each in its place.
    pub const fn new(station: &'p mut S, access_point: &'p mut A) -> Self {
        Self {
            station,
            access_point,
        }
    }

    /// The end of the station's network, for what is asked of it alone: its counts, and its places to
    /// copy into at its end.
    pub const fn station(&mut self) -> &mut S {
        self.station
    }

    /// The end of the access point's.
    pub const fn access_point(&mut self) -> &mut A {
        self.access_point
    }
}

/// `$call` of the end `$end` of `$both` whose peer `$peer` is.
macro_rules! whose {
    ($both:expr, $peer:expr, |$end:ident| $call:expr) => {
        match Whose::<CLIENTS>::of($peer) {
            Whose::Station(_) => {
                let $end = &mut *$both.station;
                $call
            }
            Whose::AccessPoint(_) => {
                let $end = &mut *$both.access_point;
                $call
            }
        }
    };
}

impl<S, A, L: AsRef<[u8]>, const PEERS: usize, const CLIENTS: usize> Receives<L, PEERS>
    for Both<'_, S, A, CLIENTS>
where
    S: Receives<L, PEERS>,
    A: Receives<L, PEERS>,
{
    fn round_begins(&mut self) {
        self.station.round_begins();
        self.access_point.round_begins();
    }

    /// Of the peer's network alone: a full one holds nothing of the other's.
    fn room(&self, peer: Peer<PEERS>) -> Room {
        match Whose::<CLIENTS>::of(peer) {
            Whose::Station(_) => self.station.room(peer),
            Whose::AccessPoint(_) => self.access_point.room(peer),
        }
    }

    type Cell<'n>
        = Either<S::Cell<'n>, A::Cell<'n>>
    where
        Self: 'n;
    type Places<'n>
        = Either<S::Places<'n>, A::Places<'n>>
    where
        Self: 'n;

    fn give(
        &mut self,
        peer: Peer<PEERS>,
        first: First,
        most: NonZeroU16,
    ) -> Gives<Self::Cell<'_>, Self::Places<'_>> {
        match Whose::<CLIENTS>::of(peer) {
            Whose::Station(_) => match self.station.give(peer, first, most) {
                Gives::Cell(cell) => Gives::Cell(Either::Station(cell)),
                Gives::Places(places) => Gives::Places(Either::Station(places)),
                Gives::NoneYet => Gives::NoneYet,
            },
            Whose::AccessPoint(_) => match self.access_point.give(peer, first, most) {
                Gives::Cell(cell) => Gives::Cell(Either::AccessPoint(cell)),
                Gives::Places(places) => Gives::Places(Either::AccessPoint(places)),
                Gives::NoneYet => Gives::NoneYet,
            },
        }
    }

    fn places(&mut self, peer: Peer<PEERS>, most: NonZeroU16) -> GivesPlaces<Self::Places<'_>> {
        match Whose::<CLIENTS>::of(peer) {
            Whose::Station(_) => match self.station.places(peer, most) {
                GivesPlaces::Places(places) => GivesPlaces::Places(Either::Station(places)),
                GivesPlaces::NoneYet => GivesPlaces::NoneYet,
            },
            Whose::AccessPoint(_) => match self.access_point.places(peer, most) {
                GivesPlaces::Places(places) => GivesPlaces::Places(Either::AccessPoint(places)),
                GivesPlaces::NoneYet => GivesPlaces::NoneYet,
            },
        }
    }
}

/// What the one network gave, or the other.
#[derive(Debug)]
pub enum Either<S, A> {
    Station(S),
    AccessPoint(A),
}

impl<L, S, A, const PEERS: usize> LendsUnit<L, PEERS> for Either<S, A>
where
    S: LendsUnit<L, PEERS>,
    A: LendsUnit<L, PEERS>,
{
    fn lend(self, data: LentData<L, PEERS>) {
        match self {
            Self::Station(cell) => cell.lend(data),
            Self::AccessPoint(cell) => cell.lend(data),
        }
    }
}

impl<S: CopiesFrames, A: CopiesFrames> CopiesFrames for Either<S, A> {
    fn count(&self) -> u16 {
        match self {
            Self::Station(places) => places.count(),
            Self::AccessPoint(places) => places.count(),
        }
    }

    fn copy(&mut self, msdu: MsduParts<'_>) {
        match self {
            Self::Station(places) => places.copy(msdu),
            Self::AccessPoint(places) => places.copy(msdu),
        }
    }
}

impl<S, A, B, const PEERS: usize, const MSDU: usize> TakesGrant<B, PEERS, MSDU> for Either<S, A>
where
    S: TakesGrant<B, PEERS, MSDU>,
    A: TakesGrant<B, PEERS, MSDU>,
{
    fn grant(self, grant: Grant<B, PEERS, MSDU>) {
        match self {
            Self::Station(way) => way.grant(grant),
            Self::AccessPoint(way) => way.grant(grant),
        }
    }
}

impl<S, A, B: FrameRoom, const PEERS: usize, const MSDU: usize, const CLIENTS: usize>
    Sends<B, PEERS, MSDU> for Both<'_, S, A, CLIENTS>
where
    S: Sends<B, PEERS, MSDU> + Raises<PEERS>,
    A: Sends<B, PEERS, MSDU, Stands = S::Stands> + Raises<PEERS>,
{
    /// The lesser of the two: the engine may have every buffer out for the peers of one.
    const BUFFERS: usize = if S::BUFFERS < A::BUFFERS {
        S::BUFFERS
    } else {
        A::BUFFERS
    };
    /// One task of the network's serves both.
    type Stands = S::Stands;

    fn linked(&mut self, peer: Peer<PEERS>, station: Eui48, sleeps: Duration) {
        whose!(self, peer, |end| end.linked(peer, station, sleeps));
    }

    fn left(&mut self, peer: Peer<PEERS>) {
        whose!(self, peer, |end| end.left(peer));
    }

    fn raised(&mut self) -> QueueSet<PEERS> {
        let mut raised = QueueSet::EMPTY;
        self.station.raises(&mut raised);
        self.access_point.raises(&mut raised);
        raised
    }

    type Way<'n>
        = Either<S::Way<'n>, A::Way<'n>>
    where
        Self: 'n;

    fn way(&mut self, peer: Peer<PEERS>) -> GrantWay<Self::Way<'_>> {
        match Whose::<CLIENTS>::of(peer) {
            Whose::Station(_) => match self.station.way(peer) {
                GrantWay::Free(way) => GrantWay::Free(Either::Station(way)),
                GrantWay::Taken => GrantWay::Taken,
            },
            Whose::AccessPoint(_) => match self.access_point.way(peer) {
                GrantWay::Free(way) => GrantWay::Free(Either::AccessPoint(way)),
                GrantWay::Taken => GrantWay::Taken,
            },
        }
    }

    /// The station's first, each network's in the order of its grants. An intake takes them until
    /// there is none, so neither waits for the other.
    fn answer(&mut self) -> Option<Answer<B, PEERS, MSDU>> {
        self.station.answer().or_else(|| self.access_point.answer())
    }
}

impl<
    S,
    A,
    B: FrameRoom,
    L: AsRef<[u8]>,
    const PEERS: usize,
    const MSDU: usize,
    const CLIENTS: usize,
> RadioEnd<B, L, PEERS, MSDU> for Both<'_, S, A, CLIENTS>
where
    S: RadioEnd<B, L, PEERS, MSDU> + Raises<PEERS>,
    A: RadioEnd<B, L, PEERS, MSDU> + Raises<PEERS> + Sends<B, PEERS, MSDU, Stands = S::Stands>,
{
    fn poll_sends(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        either(
            self.station.poll_sends(cx),
            self.access_point.poll_sends(cx),
        )
    }

    fn poll_receives(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        either(
            self.station.poll_receives(cx),
            self.access_point.poll_receives(cx),
        )
    }
}

/// Ready if one of the two is. Both were asked, so whichever comes wakes the task.
const fn either(one: Poll<()>, other: Poll<()>) -> Poll<()> {
    match (one, other) {
        (Poll::Pending, Poll::Pending) => Poll::Pending,
        (Poll::Ready(()), _) | (_, Poll::Ready(())) => Poll::Ready(()),
    }
}
