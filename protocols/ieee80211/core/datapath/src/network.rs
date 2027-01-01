//! The contract with the network: what crosses between the engine and the network
//! that sends and receives through it, on another task or another hart.
//!
//! What waits to be sent lies in the network's storage alone. The network says for
//! which peer and user priority something may wait ([`Sends::raised`]); the engine
//! chooses who goes next and lends a buffer of its port ([`Grant`]); the network writes
//! there the oldest work it has for that peer and those priorities, and gives the
//! buffer back ([`Answer`]). So the work is chosen when its buffer is there, its
//! generated octets are written once and its stored data is copied once, by the
//! network, where the hardware reads them.
//!
//! **Acceptance.** A work is the network's until its answer says that it was written.
//! From then on the frame is the engine's, and its loss is a
//! [`DataEvent`](crate::events::DataEvent).
//!
//! **A bit is taken by a grant.** The network raises a bit whenever a work becomes ready,
//! as often as it likes, and says with each frame written whether more waits. Either sets
//! the bit; the first grant for it clears it, and nothing else but the end of the link. "No
//! more" clears none: a work raised just after it was said would be lost.
//!
//! **Each grant has one answer, given in the call that takes the grant from its lane.**
//! Between the two there is no wait: a grant that a dropped future held would be a buffer
//! lost until the retirement, which would then never end. A grant that nobody has taken
//! lies in its lane, where the next run or the stop finds it. A network that stops answers
//! every grant it holds, unused.
//!
//! **Two promises of the network's about its answers.** The engine asks for neither at run time.
//! - *It answers its oldest grant within a time*, which its composition states beside the number of
//!   buffers that are lent at once: below the shortest chain that a category sends. A network that is later
//!   holds that category for every peer until it answers, and loses no frame.
//! - *It has read every unit that it was lent before a grant before it answers that grant.* So an
//!   answer that no more waits for a peer speaks of those units' frames too.
//!
//! **Two promises of the engine's about its order** ([`Sends`]). A network whose two ends lie on two
//! tasks knows of a link later than the engine does, and stands on them: a buffer that it is lent
//! is never for a link behind one that it has not read.
//! - *An intake takes the answers, then what was raised, then grants.* No buffer is granted with an
//!   answer taken since the last [`Sends::raised`].
//! - *Behind [`Sends::linked`] an intake runs before the next change of that peer.*

use core::marker::PhantomData;
use core::num::NonZeroU16;

use oer_portable_time_values::Duration;
use oer_portable_values_bounded::Length;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee802_wire::ethernet::HEADER_LEN as ETHERNET_HEADER_LEN;
use oer_protocols_ieee80211_contracts_lower_mac::FrameRoom;
use oer_protocols_ieee80211_wire::data::MsduParts;
use oer_protocols_ieee80211_wire::qos::Priorities;

use crate::engine::Peer;
use crate::lent::LentData;
use crate::queues::QueueSet;

/// The network's receive half: what it takes of received frames, `L` a received unit
/// the port lends, for the engine of `PEERS` peers.
///
/// Each frame is given with the peer it is from, as [`Sends::linked`] named it: a radio of
/// two interfaces has a network each, and the header of a frame to a group does not say
/// which one it came to.
pub trait Receives<L, const PEERS: usize> {
    /// A receive round begins: what the network raised of its room is taken here, and the round
    /// asks for room after it. So room that is made during the round raises
    /// again, and what was raised stands no longer than to the next round, whether or not
    /// anything waits for the network.
    ///
    /// **When the network raises**: its room grew since an answer that gave less than was asked for
    /// ([`Self::room`], [`Self::give`], [`Self::places`]), whatever it gave. A frame may wait behind "some" too: one
    /// that is not lent, where there is a cell alone. So the network marks that it was asked before it reads its
    /// room; an answer that gives all takes the mark away, and so does
    /// raising. An application that reads what it was given costs the radio no wake. Each
    /// network answers for itself.
    fn round_begins(&mut self);

    /// The cell for one unit, borrowed until the unit lies in it.
    type Cell<'n>: LendsUnit<L, PEERS>
    where
        Self: 'n;

    /// Places to copy frames into, borrowed until they were.
    type Places<'n>: CopiesFrames
    where
        Self: 'n;

    /// Whether the network of `peer` has room for a received frame, what it was given before this counted. It is asked
    /// before a unit is taken to go there.
    fn room(&self, peer: Peer<PEERS>) -> Room;

    /// A cell for one unit of `most` MSDUs, or places to copy them into, whichever comes `first` where it has both.
    ///
    /// **What was asked for and not given arms the wake** ([`Self::round_begins`]), and so do fewer places than were
    /// asked for: whoever goes on with the rest needs no second question. While the network holds a lent unit, the
    /// binding counts it against its lend limit, which leaves the ring its reserve.
    fn give(
        &mut self,
        peer: Peer<PEERS>,
        first: First,
        most: NonZeroU16,
    ) -> Gives<Self::Cell<'_>, Self::Places<'_>>;

    /// Places to copy into for `most` MSDUs of a unit that goes in no other way: one that came in fragments, one that
    /// the port cannot lend, and the rest of one that was begun.
    fn places(&mut self, peer: Peer<PEERS>, most: NonZeroU16) -> GivesPlaces<Self::Places<'_>>;
}

/// Whether a network has room for a received frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Room {
    /// A cell for a unit, a place to copy into, or both.
    Some,
    /// Neither. The network wakes who asked once there is one.
    NoneYet,
}

/// What is taken first where a network has both.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum First {
    Cell,
    Places,
}

/// What a network gives for a unit.
#[derive(Debug)]
pub enum Gives<C, P> {
    /// The unit is lent.
    Cell(C),
    /// So many of its MSDUs are copied.
    Places(P),
    /// Nothing: it wakes who asked once it has something.
    NoneYet,
}

/// What a network gives for frames that are copied alone.
#[derive(Debug)]
pub enum GivesPlaces<P> {
    Places(P),
    /// None: it wakes who asked once it has one.
    NoneYet,
}

/// The cell for one unit, which is vacant for as long as this lives. Let go, it stays the network's.
pub trait LendsUnit<L, const PEERS: usize> {
    /// Lend `data` in place: one MSDU, or an A-MSDU, whose MSDUs the network reads where
    /// they lie. It comes home when the network drops it.
    fn lend(self, data: LentData<L, PEERS>);
}

/// Places for so many frames.
pub trait CopiesFrames {
    /// How many there are, one at the least.
    fn count(&self) -> u16;

    /// Copy `msdu` into the next, in this call: what it lies in goes back behind it.
    ///
    /// **It is copied once**: into a block of the network's own storage, which its end here holds
    /// already.
    fn copy(&mut self, msdu: MsduParts<'_>);
}

/// The cell and the places of a network that takes nothing: there is none.
#[derive(Debug)]
pub enum TakesNone {}

impl<L, const PEERS: usize> LendsUnit<L, PEERS> for TakesNone {
    fn lend(self, _: LentData<L, PEERS>) {
        match self {}
    }
}

impl CopiesFrames for TakesNone {
    fn count(&self) -> u16 {
        match *self {}
    }

    fn copy(&mut self, _: MsduParts<'_>) {
        match *self {}
    }
}

/// Where the network runs, of two: [`BelowTheLevel`] or [`OnItsOwnHart`]. The composition knows, which places the
/// network's task, and says it by the type ([`Sends::Stands`]).
pub trait Stands: sealed::Stands + 'static {
    /// What a chain that is not whole does on a free air while the network holds buffers of its queue.
    const PARTIAL: Partial;
    /// What the radio is woken for that lacked a cell for a unit and a place to copy it into.
    const BOTH_LACKED: BothLacked;
}

/// What wakes the radio that lacked a cell for a unit and a place to copy it into ([`Stands::BOTH_LACKED`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BothLacked {
    /// A cell alone. The places that came meanwhile are found in the pass that it brings.
    ACell,
    /// Whichever comes first.
    Either,
}

/// What a chain of best effort or background that is not whole does on a free air while the network holds buffers of
/// its queue ([`Stands::PARTIAL`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Partial {
    /// It waits until it is whole or the buffers have come back.
    Waits,
    /// It goes.
    Goes,
}

/// The network runs on the hart of the data's level, which preempts it. A chain's end that falls into its
/// turn finds the few frames that are written. A chain of them costs the hart a pass and brings the next one
/// the same way, so what is not whole waits: the hart is what bounds the rate, and not the air.
///
/// What is of it stays on its hart:
///
/// ```compile_fail,E0277
/// fn crosses<T: Send>() {}
/// crosses::<oer_protocols_ieee80211_core_datapath::network::BelowTheLevel>();
/// ```
pub struct BelowTheLevel(PhantomData<*const ()>);

/// The network runs on another hart than the data's level, and writes while a chain is on the air. What
/// lies goes at once: the air would stand idle for a turn that costs the radio's hart nothing.
pub struct OnItsOwnHart(());

impl Stands for BelowTheLevel {
    const PARTIAL: Partial = Partial::Waits;
    /// The network gives its places at the head of a turn and tells of its cells in it: two passes where one brings all.
    const BOTH_LACKED: BothLacked = BothLacked::ACell;
}

impl Stands for OnItsOwnHart {
    const PARTIAL: Partial = Partial::Goes;
    /// The radio copies while the network reads.
    const BOTH_LACKED: BothLacked = BothLacked::Either;
}

mod sealed {
    pub trait Stands {}
    impl Stands for super::BelowTheLevel {}
    impl Stands for super::OnItsOwnHart {}
}

/// The network's transmit half, `B` a buffer the port lends, for the engine of `PEERS`
/// peers and frames of at most `MSDU` octets behind their Ethernet header. It has room
/// for every buffer that can be out ([`Self::BUFFERS`]), and gives each a way before it is lent.
pub trait Sends<B, const PEERS: usize, const MSDU: usize> {
    /// The most buffers that it has room for at once: every one that was granted and whose answer
    /// was not taken, those of links that ended among them. An engine that lends more does not
    /// build ([`Holds`]).
    const BUFFERS: usize;

    /// Where it runs.
    type Stands: Stands;

    /// `peer` has a link from now on, to `station`: an access point's client, or the
    /// station's access point, to which everything goes whatever its destination; or an
    /// access point's group, whose `station` is the broadcast address and to which every
    /// frame to a group address goes. The network raises what waits for it.
    ///
    /// An intake runs behind it before this peer changes again.
    ///
    /// The peer may sleep for as long as `sleeps` before it takes a frame, and what waits for it is
    /// not given up sooner (IEEE Std 802.11-2024, 11.2.3.10): a client's Listen Interval, zero for
    /// an access point and for the group.
    fn linked(&mut self, peer: Peer<PEERS>, station: Eui48, sleeps: Duration);

    /// `peer`'s link ended. What waits for it is the network's to end, and a frame
    /// written in a buffer granted before is laid nowhere.
    fn left(&mut self, peer: Peer<PEERS>);

    /// Put what was raised since the last call into `into`, all of it, beside what lies there: a bit a peer and the user
    /// priority the network asks for. One for a peer without a link is dropped.
    ///
    /// An intake asks it behind the answers that it took, and before it grants.
    fn raised(&mut self, into: &mut QueueSet<PEERS>);

    /// The way of one buffer, borrowed until it goes there.
    type Way<'n>: TakesGrant<B, PEERS, MSDU>
    where
        Self: 'n;

    /// The way of a buffer for `peer`. It is asked before the port lends one, so without a way the buffer stays where
    /// it is and what was raised stands: the next intake asks again.
    fn way(&mut self, peer: Peer<PEERS>) -> GrantWay<Self::Way<'_>>;

    /// The next answer, in the order of the grants.
    fn answer(&mut self) -> Option<Answer<B, PEERS, MSDU>>;
}

/// The way of a buffer to the network.
#[derive(Debug)]
pub enum GrantWay<W> {
    Free(W),
    /// Every cell is taken. No network that has room for [`Sends::BUFFERS`] says so while no more are out.
    Taken,
}

/// The way of one buffer, free for as long as this lives. Let go, it stays the network's.
pub trait TakesGrant<B, const PEERS: usize, const MSDU: usize> {
    /// A buffer for the oldest work of a peer and of any of the priorities.
    fn grant(self, grant: Grant<B, PEERS, MSDU>);
}

/// The way to a network that is granted nothing: there is none.
#[derive(Debug)]
pub enum NoWay {}

impl<B, const PEERS: usize, const MSDU: usize> TakesGrant<B, PEERS, MSDU> for NoWay {
    fn grant(self, _: Grant<B, PEERS, MSDU>) {
        match self {}
    }
}

/// That the network `N` has room for the `LENT` buffers that its engine has out at once: a constant
/// alone, so what does not hold does not build.
pub struct Holds<N, B, const PEERS: usize, const MSDU: usize, const LENT: usize>(
    PhantomData<(N, B)>,
);

impl<N, B, const PEERS: usize, const MSDU: usize, const LENT: usize> Holds<N, B, PEERS, MSDU, LENT>
where
    N: Sends<B, PEERS, MSDU>,
{
    /// It has.
    pub const PROVEN: () = {
        if N::BUFFERS < LENT {
            panic!(
                "the network has room for every buffer the engine has out at once: LENT <= BUFFERS"
            );
        }
    };
}

/// The network's end of the data path: both halves.
pub trait Network<B, L, const PEERS: usize, const MSDU: usize>:
    Receives<L, PEERS> + Sends<B, PEERS, MSDU>
{
}

impl<N, B, L, const PEERS: usize, const MSDU: usize> Network<B, L, PEERS, MSDU> for N where
    N: Receives<L, PEERS> + Sends<B, PEERS, MSDU>
{
}

/// How many frames wait yet for the peer and the priorities of a grant as its frame is written, those
/// among them for which buffers are out already.
///
/// It is what the network counts at no cost, and says how many buffers to lend. One too many comes back
/// unused; what was not counted is told by a later answer. Of nought nothing waits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct More(u8);

impl More {
    /// None waits.
    pub const NONE: Self = Self(0);

    /// So many wait, or more.
    pub const fn of(frames: u8) -> Self {
        Self(frames)
    }

    /// How many.
    pub const fn frames(self) -> u8 {
        self.0
    }
}

/// One buffer of the port, lent for the next frame of a peer: whoever holds it writes
/// the frame there and answers.
///
/// The priorities are a set, since several the network asks for may go one way: admission
/// control lowers one to another, and an older peer has one queue for all eight. The
/// network takes the oldest among them.
#[must_use = "a grant that is let go without its answer is a buffer lost until the \
              installation's retirement, which waits for it and never ends"]
#[derive(Debug)]
pub struct Grant<B, const PEERS: usize, const MSDU: usize> {
    peer: Peer<PEERS>,
    priorities: Priorities,
    buffer: B,
}

impl<B: FrameRoom, const PEERS: usize, const MSDU: usize> Grant<B, PEERS, MSDU> {
    pub(crate) const fn new(peer: Peer<PEERS>, priorities: Priorities, buffer: B) -> Self {
        Self {
            peer,
            priorities,
            buffer,
        }
    }

    /// Whom the frame goes to.
    pub const fn peer(&self) -> Peer<PEERS> {
        self.peer
    }

    /// The priorities it may be of.
    pub const fn priorities(&self) -> Priorities {
        self.priorities
    }

    /// Where the frame is written: its Ethernet header, then `MSDU` octets of payload.
    /// The payload lies where it is sent from. The header the engine reads and writes the
    /// frame's front over.
    #[optimize(speed)] pub fn frame(&mut self) -> &mut [u8] {
        // A front is longer than an Ethernet header: LLC/SNAP and a MAC header.
        let front = self.buffer.front().get();
        let mut octets = self.buffer.octets().iter_mut();
        for _ in octets
            .by_ref()
            .take(front.saturating_sub(ETHERNET_HEADER_LEN))
        {}
        // The engine's geometry leaves `MSDU` octets behind the longest front.
        let length = const { MSDU.saturating_add(ETHERNET_HEADER_LEN) };
        if let Some(last) = octets.len().saturating_sub(length).checked_sub(1) {
            octets.nth_back(last);
        }
        octets.into_slice()
    }

    /// The frame was written, with `payload` octets behind its Ethernet header, and
    /// `more` says how many wait yet.
    pub fn written(self, payload: Length<MSDU>, more: More) -> Answer<B, PEERS, MSDU> {
        Answer {
            grant: self,
            said: Said::Written { payload, more },
        }
    }

    /// Nothing waits any more, or the network stops: the buffer was not used.
    pub fn unused(self) -> Answer<B, PEERS, MSDU> {
        Answer {
            grant: self,
            said: Said::Unused,
        }
    }
}

/// What the network answers a grant, its buffer back with it. Made of its grant alone, so
/// each has one.
#[must_use = "an answer that is let go is a buffer lost until the installation's \
              retirement, which waits for it and never ends"]
#[derive(Debug)]
pub struct Answer<B, const PEERS: usize, const MSDU: usize> {
    grant: Grant<B, PEERS, MSDU>,
    said: Said<MSDU>,
}

/// What became of a buffer that was granted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Said<const MSDU: usize> {
    /// Nothing was written.
    Unused,
    /// A frame was.
    Written {
        /// Its octets behind the Ethernet header.
        payload: Length<MSDU>,
        more: More,
    },
}

impl<B, const PEERS: usize, const MSDU: usize> Answer<B, PEERS, MSDU> {
    /// Whom the buffer was for, and which priorities; the buffer; what became of it.
    pub(crate) fn into_parts(self) -> (Peer<PEERS>, Priorities, B, Said<MSDU>) {
        let Self {
            grant:
                Grant {
                    peer,
                    priorities,
                    buffer,
                },
            said,
        } = self;
        (peer, priorities, buffer, said)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_protocols_ieee80211_contracts_lower_mac::BeforePayload;

    struct Buffer([u8; 80]);

    impl FrameRoom for Buffer {
        fn front(&self) -> BeforePayload {
            BeforePayload::constant::<34>()
        }

        fn octets(&mut self) -> &mut [u8] {
            &mut self.0
        }
    }

    #[test]
    fn a_grants_frame_ends_the_front_and_goes_on_for_the_longest_payload() {
        let mut grant = Grant::<_, 1, 30>::new(
            crate::engine::ACCESS_POINT,
            Priorities::EMPTY,
            Buffer([0; 80]),
        );
        let frame = grant.frame();
        assert_eq!(frame.len(), ETHERNET_HEADER_LEN + 30);
        frame.fill(1);
        let (.., Buffer(octets), said) = grant.unused().into_parts();
        assert_eq!(said, Said::Unused);
        assert_eq!(octets[..20], [0; 20]);
        assert_eq!(octets[20..64], [1; 44]);
        assert_eq!(octets[64..], [0; 16]);
    }
}
