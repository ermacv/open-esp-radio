//! The network of a case behind the bridge: the radio's end is what the engine calls, and the network's end is
//! read and filled here, by hand, in a turn of its own.

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::mem::MaybeUninit;
use core::num::NonZeroU16;
use core::task::{Context, Poll, Waker};

use oer_portable_memory_hand_over::QueueNotify;
use oer_portable_time_values::Duration;
use oer_protocols_bridges_ieee80211_ethernet::{Ends, Interface, Lanes, Marks, RadioEnd as _};
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_contracts_lower_mac::{Signal, SupportedChannel};
use oer_protocols_ieee80211_core_datapath::engine::Peer;
use oer_protocols_ieee80211_core_datapath::network::{
    Answer, First, Gives, GivesPlaces, GrantWay, OnItsOwnHart, Receives, Room, Sends,
};
use oer_protocols_ieee80211_core_datapath::queues::QueueSet;
use oer_protocols_ieee80211_runtime::data::{NetworkReady, NetworkWake};
use oer_protocols_network_contracts_ethernet::{
    Answer as Written, CopyPlace, FramePort as _, FrameSource as _, Keep, Lent, More,
    PortWakes as _, Priority, Taken, Way as Raises,
};
use oer_soc_espressif_esp32s31_ieee80211::{CHAIN, COPIES, LENT, MSDU, UNITS};

use crate::cases::around::{BEHIND, TYPE, client_address};
use crate::cases::{OfTheLife, Played, Way, play};
use crate::port::{Caps, ChipPort, PortLent, PortRoom};
use crate::radio::Session;
use crate::role::PEERS;
use crate::says::mark;
use crate::ways::{Axis, asked, cases, frames, grows};

const LANE: usize = LENT + PEERS + UNITS + COPIES + 1;
/// The octets of an Ethernet header.
const HEADER: usize = 14;

/// A wake of the end that lies on this side: the evaluator counts it, and nobody sleeps.
struct Wakes<const OF: u32>;

impl<const OF: u32> QueueNotify for Wakes<OF> {
    fn register(&self, _: &mut Context<'_>) {}
    fn notify(&self) {
        mark(OF);
    }
}

type OfRadio = Wakes<4>;
type OfNetwork = Wakes<5>;

/// A place of the network's to copy into: the handle of its block, as the product's is.
struct Place(Box<[u8; HEADER + 1_500]>);

impl CopyPlace for Place {
    const OCTETS: usize = HEADER + 1_500;

    fn octets(&mut self) -> &mut [u8] {
        self.0.as_mut_slice()
    }
}

type Between = Lanes<
    PortRoom,
    PortLent,
    Place,
    PEERS,
    MSDU,
    LENT,
    UNITS,
    COPIES,
    LANE,
    OfRadio,
    OfNetwork,
    OnItsOwnHart,
>;
type Both = Ends<
    'static,
    PortRoom,
    PortLent,
    Place,
    PEERS,
    MSDU,
    LENT,
    UNITS,
    COPIES,
    LANE,
    OfRadio,
    OfNetwork,
    OnItsOwnHart,
>;
type OurRadio = oer_protocols_bridges_ieee80211_ethernet::Radio<
    'static,
    PortRoom,
    PortLent,
    Place,
    PEERS,
    MSDU,
    LENT,
    UNITS,
    COPIES,
    LANE,
    OfRadio,
    OfNetwork,
    OnItsOwnHart,
>;

/// The two ends, and what the network has.
struct Bridged {
    ends: Both,
    places: Vec<Place>,
    /// The frames of its own that wait for the second client, of so many octets.
    own: u16,
    octets: usize,
    heard: u32,
}

impl Bridged {
    fn new(octets: usize) -> Self {
        let lanes: &'static mut Between = Box::leak(Box::new(Lanes::new(
            Wakes, Wakes, Wakes, Wakes, Wakes, Wakes,
        )));
        let places = (
            Box::leak(Box::new(MaybeUninit::uninit())),
            Box::leak(Box::new(MaybeUninit::uninit())),
        );
        Self {
            ends: lanes.split(
                Box::leak(Box::new(Marks::new())),
                places,
                Interface::AccessPoint,
            ),
            places: (0..COPIES)
                .map(|_| Place(Box::new([0; HEADER + 1_500])))
                .collect(),
            own: 0,
            octets,
            heard: 0,
        }
    }
}

impl Played for Bridged {
    fn waits(&mut self, frames: u16) {
        self.own += frames;
        let way = self
            .ends
            .1
            .raise(Eui48::new(client_address(1)), Priority::BEST_EFFORT);
        if !matches!(way, Raises::Raised(_)) {
            panic!("the client is linked");
        }
    }

    fn turns(&mut self) -> bool {
        let Self {
            ends: (_, port),
            places,
            own,
            octets,
            heard,
        } = self;
        let mut cx = Context::from_waker(Waker::noop());
        let mut did = port.register(&mut cx).is_ready();
        loop {
            // It keeps each unit that it may, as a socket does until its reader is done.
            match port.take_frame(|_, _| Keep::Keep) {
                Taken::Empty => break,
                Taken::Read => *heard += 1,
                Taken::Kept(unit) => {
                    *heard += 1;
                    drop(unit);
                }
                Taken::Copied(frame) => {
                    *heard += 1;
                    places.push(frame.place);
                }
                Taken::Returned(place) => places.push(place),
            }
            did = true;
        }
        port.take_places(|| places.pop());
        while let Lent::One = port.lend(|_, slot| {
            if *own == 0 {
                return Written::Unused;
            }
            *own -= 1;
            let frame = slot.octets();
            frame[..6].copy_from_slice(&client_address(1));
            frame[6..12].copy_from_slice(&BEHIND);
            frame[12..HEADER].copy_from_slice(&TYPE[6..]);
            frame[HEADER..HEADER + *octets].fill(7);
            let Some(frame) = slot.filled(HEADER + *octets) else {
                panic!("the frame fits");
            };
            Written::Written {
                frame,
                more: More::of(u8::try_from(*own).unwrap_or(u8::MAX)),
            }
        }) {
            did = true;
        }
        port.flush();
        did
    }

    fn heard(&self) -> u32 {
        self.heard
    }

    fn is_done(&self) -> bool {
        self.own == 0
    }
}

impl Receives<PortLent, PEERS> for Bridged {
    fn round_begins(&mut self) {
        self.ends.0.round_begins();
    }
    type Cell<'n>
        = <OurRadio as Receives<PortLent, PEERS>>::Cell<'n>
    where
        Self: 'n;
    type Places<'n>
        = <OurRadio as Receives<PortLent, PEERS>>::Places<'n>
    where
        Self: 'n;

    fn room(&self, peer: Peer<PEERS>) -> Room {
        Receives::<PortLent, PEERS>::room(&*self.ends.0, peer)
    }
    fn give(
        &mut self,
        peer: Peer<PEERS>,
        first: First,
        most: NonZeroU16,
    ) -> Gives<Self::Cell<'_>, Self::Places<'_>> {
        Receives::<PortLent, PEERS>::give(&mut *self.ends.0, peer, first, most)
    }
    fn places(&mut self, peer: Peer<PEERS>, most: NonZeroU16) -> GivesPlaces<Self::Places<'_>> {
        Receives::<PortLent, PEERS>::places(&mut *self.ends.0, peer, most)
    }
}

impl Sends<PortRoom, PEERS, MSDU> for Bridged {
    const BUFFERS: usize = LENT;
    type Stands = OnItsOwnHart;

    fn linked(&mut self, peer: Peer<PEERS>, station: Eui48, sleeps: Duration) {
        self.ends.0.linked(peer, station, sleeps);
    }
    fn left(&mut self, peer: Peer<PEERS>) {
        self.ends.0.left(peer);
    }
    fn raised(&mut self, into: &mut QueueSet<PEERS>) {
        self.ends.0.raised(into);
    }
    type Way<'n>
        = <OurRadio as Sends<PortRoom, PEERS, MSDU>>::Way<'n>
    where
        Self: 'n;

    fn way(&mut self, peer: Peer<PEERS>) -> GrantWay<Self::Way<'_>> {
        Sends::<PortRoom, PEERS, MSDU>::way(&mut *self.ends.0, peer)
    }
    fn answer(&mut self) -> Option<Answer<PortRoom, PEERS, MSDU>> {
        self.ends.0.answer()
    }
}

impl NetworkWake for Bridged {
    fn poll_ready(&mut self, cx: &mut Context<'_>) -> NetworkReady {
        let signal = |polled: Poll<()>| match polled {
            Poll::Ready(()) => Signal::Raised,
            Poll::Pending => Signal::Quiet,
        };
        NetworkReady {
            sends: signal(self.ends.0.poll_sends(cx)),
            receives: signal(self.ends.0.poll_receives(cx)),
        }
    }
}

/// The case that the evaluator asks for.
pub(crate) fn run<'id>(
    port: &mut ChipPort<'_, 'id>,
    life: OfTheLife<'id>,
    session: Session<'_>,
    channel: SupportedChannel<Caps>,
) -> ! {
    let (way, linked) = asked(&WAYS, &GROWS, &MAKES);
    let network = &mut Bridged::new(way.octets());
    play(port, life, (session, channel), network, (way, linked))
}

cases! {
    bridge_received_1: Way::Received(1), 1, 1_u16;
    bridge_received_4_at_once: Way::Received(4), 1, 4_u16;
    bridge_received_8_at_once: Way::Received(8), 1, 8_u16;
    bridge_sent_1: Way::Sent, 2, 1_u16;
    bridge_sent_4_at_once: Way::SentTogether(4), 2, 4_u16;
    bridge_sent_32_at_once: Way::SentTogether(32), 2, 32_u16;
}

grows! {
    bridge_received: Axis::NONE, Axis::of(frames, UNITS, &[1, 4, 8]) => |_, frames| (Way::Received(frames as u16), 1);
    bridge_sent_together: Axis::NONE, Axis::of(frames, CHAIN, &[1, 4, 8, 32])
        => |_, frames| (Way::SentTogether(frames as u16), 2);
}
