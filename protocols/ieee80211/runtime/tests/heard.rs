//! The lane of received frames: what the radio lends, its controller on another level reads, and
//! each ticket comes back once.

use core::future::Future;
use core::task::{Context, Waker};
use std::cell::Cell;
use std::rc::Rc;
use std::vec::Vec;

use oer_portable_memory_hand_over::{Circulating, generation};
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_contracts_lower_mac::{RxHead, VifRole};
use oer_protocols_ieee80211_core_datapath::engine::{FrameOf, Readers};
use oer_protocols_ieee80211_core_datapath::heard::{Class, Given, Heard, Shares, UnitDesk, Units};
use oer_protocols_ieee80211_runtime::heard::{ControllerUnits, RadioUnits, UnitLane};

/// A unit, which says when it went home.
struct Unit(Vec<u8>, Rc<Cell<usize>>);

impl AsRef<[u8]> for Unit {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl Drop for Unit {
    fn drop(&mut self) {
        self.1.set(self.1.get() + 1);
    }
}

type Lane = UnitLane<Unit, (), 1, 4>;

/// Units go up in their order until no ticket of their kind is home, and a ticket is home again once
/// the radio looks behind the reading: not before, though the unit itself is.
#[test]
fn a_unit_goes_up_and_its_ticket_comes_back_once_it_was_read() {
    let mut lane = Lane::new();
    let test = std::pin::pin!(generation(async |grant| {
        let Circulating {
            send,
            receive,
            raise,
            take,
            tickets,
        } = lane.split(grant);
        let mut radio = RadioUnits {
            desk: UnitDesk::new::<16, 21>(tickets, Shares::constant::<2, 3, 4>()),
            units: send,
            read: take,
        };
        let mut controller = ControllerUnits {
            units: receive,
            read: raise,
        };
        let home = Rc::new(Cell::new(0));
        let head = RxHead::of(&[0xd4, 0]).expect("a control frame has a head");
        let lands = |radio: &mut RadioUnits<'_, '_, _, _, 1, 4>, from: u8| {
            let address = Eui48::new([from; 6]);
            let station = VifRole::Station;
            let Some(ticket) = radio.desk.take(Class::Stranger, address, station) else {
                return false;
            };
            let of = FrameOf::Stranger(Readers::One(station));
            let unit = Unit(std::vec![from], Rc::clone(&home));
            let unit = Heard::new((of, Class::Stranger), (head, ()), unit, ticket);
            radio.give(Given::Frame(unit));
            true
        };
        assert_eq!(
            [1, 2, 3].map(|from| lands(&mut radio, from)),
            [true, true, false]
        );
        for from in [1, 2] {
            let unit = controller.next_unit().expect("it was lent");
            let Given::Frame(frame) = &unit else {
                panic!("a frame was lent");
            };
            assert_eq!(frame.frame().bytes, [from]);
            controller.was_read(unit);
        }
        assert!(controller.next_unit().is_none());
        assert_eq!(home.get(), 2, "the units are home");
        assert!(!lands(&mut radio, 3), "their tickets are on the way");
        radio.take_read();
        assert!(radio.desk.is_whole());
        assert!(lands(&mut radio, 3));
    }));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(Future::poll(test, &mut cx).is_ready());
}
