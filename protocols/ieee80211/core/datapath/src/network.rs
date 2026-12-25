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

use oer_portable_values_bounded::Length;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee802_wire::ethernet::HEADER_LEN as ETHERNET_HEADER_LEN;
use oer_protocols_ieee80211_contracts_lower_mac::{Elsewhere, Exchange, FrameRoom, UnitOffset};
use oer_protocols_ieee80211_wire::qos::WmmUserPriority;

use crate::engine::{CopyPermit, EthernetSpan, LendPermit, Peer, Room};
use crate::queues::QueueSet;

/// The network's receive half: what it takes of received frames, `L` a received unit
/// the port lends, for the engine of `PEERS` peers.
///
/// Each frame is given with the peer it is from, as [`Sends::linked`] named it: a radio of
/// two interfaces has a network each, and the header of a frame to a group does not say
/// which one it came to.
pub trait Receives<L, const PEERS: usize> {
    /// A receive round begins: what the network raised of its room is taken here, and the round
    /// reads the room ([`Self::room`]) after it. So room that is made during the round raises
    /// again, and what was raised stands no longer than to the next round, whether or not
    /// anything waits for the network.
    ///
    /// **When the network raises**: its room grew since an answer behind which it was given
    /// nothing, whatever that answer was. A frame may wait behind "some" too: an A-MSDU of two
    /// where there is room for one. So the network marks that it was asked before it reads its
    /// room, what it is given ([`Self::lent`], [`Self::copied`]) takes the mark away, and so does
    /// raising. An application that reads what it was given costs the radio no wake. Each
    /// network answers for itself.
    fn round_begins(&mut self);

    /// What the network of `peer` takes of received frames now, what it was given
    /// before this counted. It is asked for each unit that may go to it; while the network
    /// holds a lent unit, the binding counts it against its lend limit, which
    /// leaves the ring its reserve.
    fn room(&self, peer: Peer<PEERS>) -> Room;

    /// A received unit of `peer`, lent in place: its one Ethernet frame is `frame`.
    /// It comes home when the network drops it.
    fn lent(&mut self, peer: Peer<PEERS>, permit: LendPermit, unit: L, frame: EthernetSpan);

    /// A received MSDU's Ethernet frame, of `peer`, to copy into its network's
    /// storage now: its unit goes back to the ring after the call.
    fn copied(&mut self, peer: Peer<PEERS>, permit: CopyPermit, frame: &[u8]);
}

/// The network's transmit half, `B` a buffer the port lends, for the engine of `PEERS`
/// peers and frames of at most `MSDU` octets behind their Ethernet header. No call of it
/// refuses: a lane has a cell for every buffer that can be out.
pub trait Sends<B, const PEERS: usize, const MSDU: usize> {
    /// The most frames to a group that wait here for an access point's group; none of a
    /// station's network, whose access point takes them.
    ///
    /// The composition gives it once, for the store. The engine reads it for the window after a
    /// DTIM beacon, in which the group's frames go before the clients': all that waited goes,
    /// so the window is as long as the store is deep.
    ///
    /// **It is a share of the air as well.** A full frame at 1 Mbit/s takes some 12.8 ms with its
    /// access, and a beacon interval has 102.4 ms. The window is the store and the frame ahead,
    /// and with a DTIM in every beacon each may be full: a store of three takes half of the
    /// interval, one of seven all of it, and the clients get nothing. A faster lowest basic
    /// rate and a longer DTIM period make the share less in proportion.
    const GROUP_FRAMES: u8;

    /// `peer` has a link from now on, to `station`: an access point's client, or the
    /// station's access point, to which everything goes whatever its destination; or an
    /// access point's group, whose `station` is the broadcast address and to which every
    /// frame to a group address goes. The network raises what waits for it.
    fn linked(&mut self, peer: Peer<PEERS>, station: Eui48);

    /// `peer`'s link ended. What waits for it is the network's to end, and a frame
    /// written in a buffer granted before is laid nowhere.
    fn left(&mut self, peer: Peer<PEERS>);

    /// What was raised since the last call, taken whole: a bit a peer and the user
    /// priority the network asks for. One for a peer without a link is dropped.
    fn raised(&mut self) -> QueueSet<PEERS>;

    /// A buffer for the oldest work of a peer and of any of the priorities.
    fn grant(&mut self, grant: Grant<B, PEERS, MSDU>);

    /// The next answer, in the order of the grants.
    fn answer(&mut self) -> Option<Answer<B, PEERS, MSDU>>;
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

/// A set of user priorities.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Priorities(u8);

impl Priorities {
    /// None.
    pub const EMPTY: Self = Self(0);

    /// This set with `priority`.
    #[must_use]
    pub const fn with(self, priority: WmmUserPriority) -> Self {
        Self(self.0 | Self::bit(priority))
    }

    /// Whether `priority` is of the set.
    #[must_use]
    pub const fn has(self, priority: WmmUserPriority) -> bool {
        self.0 & Self::bit(priority) != 0
    }

    /// Its members.
    pub fn each(self) -> impl Iterator<Item = WmmUserPriority> {
        WmmUserPriority::ALL
            .into_iter()
            .filter(move |priority| self.has(*priority))
    }

    /// Below eight by the priority's making.
    const fn bit(priority: WmmUserPriority) -> u8 {
        1_u8.wrapping_shl(priority.value() as u32)
    }
}

/// Whether another work waits for the peer and the priorities of a grant.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum More {
    /// One does.
    Yes,
    /// None did as the frame was written.
    No,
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
    pub fn frame(&mut self) -> &mut [u8] {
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

    /// Send the frame `span` of the received `unit` out of the buffer it came in: the grant has that
    /// buffer from now on, the frame where [`Self::frame`] begins, and `unit` the grant's own. The
    /// frame's octets behind its Ethernet header; its addresses are the network's to rewrite.
    ///
    /// # Errors
    ///
    /// [`Elsewhere`]: its payload does not lie where the peer's front ends, or is longer than a frame
    /// here. Nothing changed, and the network copies it.
    pub fn forward<H>(
        &mut self,
        unit: &mut H,
        span: EthernetSpan,
    ) -> Result<Length<MSDU>, Elsewhere>
    where
        B: Exchange<H>,
    {
        let payload = usize::from(span.length)
            .checked_sub(ETHERNET_HEADER_LEN)
            .and_then(|octets| Length::new(octets).ok())
            .ok_or(Elsewhere)?;
        let begins = UnitOffset::new(usize::from(span.offset).saturating_add(ETHERNET_HEADER_LEN))
            .map_err(|_| Elsewhere)?;
        self.buffer.exchange(unit, begins)?;
        Ok(payload)
    }

    /// The frame was written, with `payload` octets behind its Ethernet header, and
    /// `more` says whether another work waits.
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
    use oer_protocols_ieee80211_contracts_lower_mac::FrontLength;

    struct Buffer([u8; 80]);

    impl FrameRoom for Buffer {
        fn front(&self) -> FrontLength {
            FrontLength::constant::<34>()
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

    /// A unit whose payload lies at the 36th octet of its buffer, which is the buffer's name.
    struct Unit(u8);

    impl Exchange<Unit> for Buffer {
        fn exchange(&mut self, held: &mut Unit, payload: UnitOffset) -> Result<(), Elsewhere> {
            if payload.get() != 36 {
                return Err(Elsewhere);
            }
            self.0[0] = core::mem::replace(&mut held.0, self.0[0]);
            Ok(())
        }
    }

    /// The payload is named by where it begins and how long it is, without its Ethernet header; a
    /// frame that the grant has no room for, or that is none, asks for no exchange.
    #[test]
    fn a_received_frame_is_forwarded_by_its_payload() {
        let buffer = || Buffer([1; 80]);
        let mut grant =
            Grant::<_, 1, 30>::new(crate::engine::ACCESS_POINT, Priorities::EMPTY, buffer());
        let mut unit = Unit(2);
        for (offset, length) in [(22, 45), (22, 13), (21, 44), (u16::MAX, 44)] {
            let span = EthernetSpan { offset, length };
            assert_eq!(grant.forward(&mut unit, span), Err(Elsewhere), "{span:?}");
            assert_eq!(
                (unit.0, grant.buffer.0[0]),
                (2, 1),
                "nothing changed: {span:?}"
            );
        }
        let span = EthernetSpan {
            offset: 22,
            length: 44,
        };
        let payload = grant.forward(&mut unit, span).expect("it lies there");
        assert_eq!((payload.get(), unit.0, grant.buffer.0[0]), (30, 1, 2));
    }

    #[test]
    fn a_set_of_priorities_has_what_it_was_made_with() {
        let set = Priorities::EMPTY
            .with(WmmUserPriority::UP3)
            .with(WmmUserPriority::UP0);
        assert!(set.each().eq([WmmUserPriority::UP0, WmmUserPriority::UP3]));
        assert!(!set.has(WmmUserPriority::UP7));
        assert_eq!(Priorities::EMPTY.each().count(), 0);
    }
}
