//! A lane with a cell too few, which no composition builds: what finds none stays with its owner, and goes in the next
//! pass.

use core::num::NonZeroU16;
use core::task::{Context, Poll, Waker};
use std::{boxed::Box, vec::Vec};

use oer_portable_memory_hand_over::AtomicWaker;
use oer_portable_time_values::Duration;
use oer_protocols_ieee802_wire::{EtherType, Eui48};
use oer_protocols_ieee80211_core_datapath::engine::Peer;
use oer_protocols_ieee80211_core_datapath::names::group;
use oer_protocols_ieee80211_core_datapath::network::{
    CopiesFrames as _, First, Gives, GivesPlaces, GrantWay, OnItsOwnHart, Receives, Sends,
};
use oer_protocols_ieee80211_core_datapath::queues::QueueSet;
use oer_protocols_ieee80211_testing_model::{ModelLent, ModelRoom};
use oer_protocols_ieee80211_wire::data::MsduParts;
use oer_protocols_network_contracts_ethernet::{
    CopyPlace, FramePort as _, FrameSource as _, LinkState, PortWakes as _, Priority, Taken, Way,
};

use crate::{Interface, Lanes, Marks};

const PEERS: usize = 2;
const COPIES: usize = 2;

/// A place of the network's to copy into.
#[derive(Debug)]
struct Place([u8; 4]);

impl CopyPlace for Place {
    const OCTETS: usize = 4;

    fn octets(&mut self) -> &mut [u8] {
        &mut self.0
    }
}

const fn station(last: u8) -> Eui48 {
    Eui48::new([2, 0, 0, 0, 0, last])
}

/// The links of both peers, two frames and the word that no more come are five words, and `LANE` cells are fewer.
fn nothing_is_lost<const LANE: usize>() {
    let waker = AtomicWaker::new;
    let mut lanes = Box::new(Lanes::<
        ModelRoom,
        ModelLent,
        Place,
        PEERS,
        1500,
        1,
        1,
        COPIES,
        LANE,
        _,
        _,
        OnItsOwnHart,
    >::of(
        waker(), waker(), waker(), waker(), waker(), waker()
    ));
    let mut marks = Marks::new();
    let places = (
        &mut *Box::leak(Box::new_uninit()),
        &mut *Box::leak(Box::new_uninit()),
    );
    let (radio, port) = lanes.split(&mut marks, places, Interface::AccessPoint);
    let mut cx = Context::from_waker(Waker::noop());
    let mut spare = Vec::from([Place([0; 4]), Place([0; 4])]);
    port.take_places(|| spare.pop());
    radio.round_begins();

    // The first pass puts there what goes in, and finds no way for a buffer once it is full.
    let peers = [0, 1].map(|number| Peer::<PEERS>::new(number).unwrap());
    radio.linked(peers[0], Eui48::BROADCAST, Duration::ZERO);
    radio.linked(peers[1], station(5), Duration::ZERO);
    let mut sent = 0;
    let mut seen = Vec::new();
    let mut passes = 0;
    let mut ended = false;
    let (mut home, mut full) = (0, 0);
    while !ended {
        passes += 1;
        assert!(
            passes < 20,
            "each pass brings something: {sent} went, {seen:?} came"
        );
        let mut raised = QueueSet::EMPTY;
        radio.raised(&mut raised);
        if sent < COPIES {
            let left = NonZeroU16::new((COPIES - sent) as u16).unwrap();
            if let GivesPlaces::Places(mut places) = radio.places(peers[1], left) {
                for _ in 0..places.count() {
                    sent += 1;
                    places.copy(MsduParts {
                        destination: station(9),
                        source: station(5),
                        ether_type: EtherType::IPV4,
                        payload: &[sent as u8; 4],
                    });
                }
            }
        }
        if matches!(radio.way(peers[0]), GrantWay::Taken) {
            full += 1;
            // Neither cell of a unit is given without the other.
            assert!(!matches!(
                radio.give(peers[0], First::Cell, NonZeroU16::MIN),
                Gives::Cell(_)
            ));
        }
        if sent == COPIES {
            ended = matches!(radio.poll_end_copies(&mut cx), Poll::Ready(()));
        }
        // The network looks at one word a pass.
        let _ready = port.register(&mut cx);
        match port.take_frame(|_, _| unreachable!("no unit was lent")) {
            Taken::Copied(frame) => {
                seen.push(frame.place.0[0]);
                home += 1;
            }
            Taken::Returned(_) => home += 1,
            Taken::Empty => {}
            Taken::Read | Taken::Kept(_) => unreachable!("no unit was lent"),
        }
    }
    assert!(full != 0, "the lane was too short");
    assert_eq!(seen, [1, 2]);
    assert_eq!(home, COPIES, "each place came back once");
    assert_eq!(port.link().state, LinkState::Up);
    let way = port.raise(station(5), Priority::BEST_EFFORT);
    assert!(matches!(way, Way::Raised(_)), "the second link came too");
    assert!(
        port.poll_home(&mut cx, |_| unreachable!("each is home"))
            .is_ready()
    );
}

#[test]
fn what_finds_no_cell_goes_in_the_next_pass() {
    nothing_is_lost::<4>();
    nothing_is_lost::<2>();
    nothing_is_lost::<1>();
}

/// The marks lie there from one pair of ends to the next, and what the last pair knew of a link is none of the next
/// one's: its first word of the same peer goes at once, though the last one's was not told as read.
#[test]
fn a_new_pair_of_ends_knows_no_link_of_the_last_one() {
    let mut marks = Marks::new();
    for pair in 0..2 {
        let waker = AtomicWaker::new;
        let mut lanes = Lanes::<
            ModelRoom,
            ModelLent,
            Place,
            PEERS,
            1500,
            1,
            1,
            COPIES,
            4,
            _,
            _,
            OnItsOwnHart,
        >::of(waker(), waker(), waker(), waker(), waker(), waker());
        let places = (
            &mut *Box::leak(Box::new_uninit()),
            &mut *Box::leak(Box::new_uninit()),
        );
        let (radio, port) = lanes.split(&mut marks, places, Interface::AccessPoint);
        assert_eq!(port.link().state, LinkState::Down, "pair {pair}");
        radio.linked(group(), Eui48::BROADCAST, Duration::ZERO);
        let _ready = port.register(&mut Context::from_waker(Waker::noop()));
        let read = port.take_frame(|_, _| unreachable!("no unit was lent"));
        assert!(matches!(read, Taken::Read | Taken::Empty));
        assert_eq!(port.link().state, LinkState::Up, "pair {pair}");
    }
}

/// What crosses the engine for a unit, for frames and for a buffer is two machine words at the most.
#[test]
fn a_cell_and_places_are_two_words() {
    type Radio = crate::Radio<
        'static,
        ModelRoom,
        ModelLent,
        Place,
        PEERS,
        1500,
        1,
        1,
        COPIES,
        6,
        AtomicWaker,
        AtomicWaker,
        OnItsOwnHart,
    >;
    let two = 2 * size_of::<usize>();
    let cell = size_of::<<Radio as Receives<ModelLent, PEERS>>::Cell<'static>>();
    let places = size_of::<<Radio as Receives<ModelLent, PEERS>>::Places<'static>>();
    let way = size_of::<<Radio as Sends<ModelRoom, PEERS, 1500>>::Way<'static>>();
    assert_eq!((cell, places), (two, two));
    assert_eq!(way, size_of::<usize>());
}
