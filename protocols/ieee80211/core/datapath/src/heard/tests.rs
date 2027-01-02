use super::*;
use std::vec::Vec;

type Desk = UnitDesk<u8, 4>;

fn desk() -> Desk {
    UnitDesk::new::<16, 21>([0, 1, 2, 3], Shares::constant::<2, 3, 4>())
}

fn from(address: u8) -> Eui48 {
    Eui48::new([address; 6])
}

/// Which of these frames are taken, one after another, by an empty desk of the interface of `role`.
fn taken(role: VifRole, frames: &[(Class, u8)]) -> Vec<bool> {
    let mut desk = desk();
    frames
        .iter()
        .map(|(class, address)| desk.take(*class, from(*address), role).is_some())
        .collect()
}

/// The management frames that anybody can send take three of the four at the most, strangers two:
/// what is proven has the last, and beside EAPOL in the open of its peer it has a place too.
#[test]
fn what_proves_nothing_never_takes_the_last_unit() {
    use Class::{Beacon, Handshake, Open, Proven, Stranger};
    use VifRole::{AccessPoint, Station};
    let strangers = [
        (Stranger, 1),
        (Stranger, 2),
        (Stranger, 3),
        (Open, 4),
        (Open, 5),
    ];
    assert_eq!(
        taken(AccessPoint, &strangers),
        [true, true, false, true, false]
    );
    let proven = [&strangers[..], &[(Proven, 6), (Proven, 7)]].concat();
    assert_eq!(taken(AccessPoint, &proven)[5..], [true, false]);
    // One unread an address, and each kind apart.
    let same = [
        (Stranger, 1),
        (Stranger, 1),
        (Open, 2),
        (Open, 2),
        (Proven, 2),
        (Proven, 2),
    ];
    let expected = [true, false, true, false, true, false];
    assert_eq!(taken(AccessPoint, &same), expected);
    // A station's one peer has two open ones, of which one is a beacon at the most.
    let peer = [(Beacon, 1), (Beacon, 1), (Open, 1), (Open, 1), (Proven, 1)];
    assert_eq!(taken(Station, &peer), [true, false, true, false, true]);
    let forged = [(Handshake, 1), (Handshake, 1), (Proven, 1)];
    assert_eq!(taken(Station, &forged), [true, false, true]);
    let without = [(Open, 1), (Open, 1), (Beacon, 1)];
    assert_eq!(taken(Station, &without), [true, true, false]);
}

/// The word of one without a link is out once, whoever sends: a ticket stays for who joins, and the word takes the
/// second where a joiner has the first.
#[test]
fn a_flood_of_forged_addresses_leaves_a_ticket_to_who_joins() {
    use Class::{Lost, Stranger};
    let flood = [(Lost, 1), (Lost, 2), (Lost, 1), (Stranger, 3), (Lost, 4)];
    assert_eq!(
        taken(VifRole::AccessPoint, &flood),
        [true, false, false, true, false]
    );
    let beside = [(Stranger, 1), (Lost, 2), (Stranger, 3)];
    assert_eq!(taken(VifRole::AccessPoint, &beside), [true, true, false]);
}

/// A unit that was read makes room for the next of its kind; each frame without a ticket is
/// counted by its kind.
#[test]
fn a_ticket_comes_home_with_the_word_that_its_unit_was_read() {
    let mut desk = desk();
    assert!(desk.is_whole());
    let first = desk.take(Class::Stranger, from(1), VifRole::AccessPoint);
    let UnitTicket { ticket, place } = first.expect("the desk is whole");
    assert_eq!((desk.home(), desk.is_whole()), (3, false));
    assert!(
        desk.take(Class::Stranger, from(1), VifRole::AccessPoint)
            .is_none()
    );
    let (ticket, place) = UnitRead { ticket, place }.part();
    desk.back(UnitRead::join((ticket, place)));
    assert_eq!((desk.home(), desk.is_whole()), (4, true));
    let again = desk.take(Class::Stranger, from(1), VifRole::AccessPoint);
    assert_eq!(again.expect("it was read").ticket, 0);
    desk.dropped(Class::Open);
    let expected = Unheard {
        strangers: 1,
        open: 1,
        ..Unheard::default()
    };
    assert_eq!(desk.unheard(), expected);
}
