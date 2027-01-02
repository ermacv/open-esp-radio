//! Groups of hosts: what goes to one, and who hears it.

extern crate std;

use std::vec;
use std::vec::Vec;

use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee802_wire::ethernet::EthernetHeader;
use oer_protocols_network_wire::address::{Ipv4Address, Ipv4Group};
use oer_protocols_network_wire::checksum::Checksum;
use oer_protocols_network_wire::ip::Ipv4Header;

use super::{
    Dropped, GATEWAY, LOCAL, OUR_IP, Stack, at, best_effort, filled, interface, run, send_next,
    udp_frame,
};
use crate::{
    JoinRefused, LocalNetwork, MembershipPlace, NetEvent, Remote, SocketId, StaleSocket, TimeToLive,
};

const PORT: u16 = 5000;
const MDNS: [u8; 4] = [224, 0, 0, 251];
const MDNS_STATION: [u8; 6] = [0x01, 0, 0x5E, 0, 0, 0xFB];
/// Its station address is that of [`MDNS`]: the first nine bits are not in it.
const ITS_TWIN: [u8; 4] = [239, 128, 0, 251];
const OTHER: [u8; 4] = [239, 1, 2, 3];
const OTHER_STATION: [u8; 6] = [0x01, 0, 0x5E, 1, 2, 3];

fn group(address: [u8; 4]) -> Ipv4Group {
    Ipv4Group::new(Ipv4Address::new(address)).unwrap()
}

/// A datagram of one octet, `data`, to `destination` and [`PORT`], in a frame to `station`. No sum was computed (RFC 768).
fn frame(station: [u8; 6], destination: [u8; 4], data: u8) -> Vec<u8> {
    let mut frame = udp_frame(7, PORT, &[data]);
    frame[..6].copy_from_slice(&station);
    frame[30..34].copy_from_slice(&destination);
    frame[40..42].fill(0);
    sums(&mut frame);
    frame
}

/// Its header's sum, anew.
fn sums(frame: &mut [u8]) {
    frame[24..26].fill(0);
    let sum = Checksum::new().with(&frame[14..34]).finish();
    frame[24..26].copy_from_slice(&sum.to_be_bytes());
}

/// Hand `frame` in: what is reported of it.
macro_rules! input {
    ($stack:expr, $frame:expr) => {{
        let mut dropped = Dropped::default();
        $stack.input(at(0), &$frame, &mut dropped);
        dropped.0
    }};
}

/// What `socket` received, each datagram by its one octet.
macro_rules! received {
    ($stack:expr, $socket:expr) => {{
        let mut all = Vec::new();
        while let Some(arrival) = $stack.receive($socket).unwrap() {
            let block = super::datagram(arrival).block;
            all.push(block.octets()[0]);
            $stack.pool().give(block);
        }
        all
    }};
}

/// A world whose sockets may be in `places` groups, counted for each.
fn world(places: usize, test: impl for<'n> FnOnce(&mut Stack<'n, LocalNetwork<'n>>)) {
    run(interface(OUR_IP, 24, Some(GATEWAY)), |stack| {
        stack.groups_in(vec![MembershipPlace::FREE; places].leak());
        test(stack);
    });
}

/// A datagram of `socket` to `remote` goes at once, to `station`, and lives for `lives`.
fn goes<B: core::fmt::Debug>(
    stack: &mut Stack<'_, B>,
    socket: &SocketId<B>,
    (address, port): ([u8; 4], u16),
    (station, lives): ([u8; 6], u8),
) {
    let remote = Remote {
        address: Ipv4Address::new(address),
        port,
    };
    let block = filled(stack.pool(), b"?");
    let _command = stack.send(at(0), socket, remote, block).unwrap();
    send_next(stack, at(0)).unwrap();
    let sent = stack.port_mut().sent.pop().unwrap();
    let (header, packet) = EthernetHeader::parse(&sent).unwrap();
    let ip = Ipv4Header::parse(packet).unwrap();
    assert_eq!(header.destination, Eui48::new(station));
    assert_eq!(ip.destination(), remote.address);
    assert_eq!(packet[8], lives);
}

/// RFC 1112, 6.1 to 6.4: nobody joins to send, no neighbor is asked for, and the time is 1 but where the socket says
/// otherwise. What goes to one host is not changed by that.
#[test]
fn a_datagram_to_a_group_goes_at_once_to_the_group_s_station_address() {
    world(0, |stack| {
        let socket = stack.open(PORT, best_effort()).unwrap();
        goes(stack, &socket, (MDNS, 5353), (MDNS_STATION, 1));
        goes(stack, &socket, (OTHER, 7), (OTHER_STATION, 1));
        // By what the one before prepared, and behind a change of the time.
        goes(stack, &socket, (MDNS, 5353), (MDNS_STATION, 1));
        stack.to_groups_within(&socket, TimeToLive::MOST).unwrap();
        goes(stack, &socket, (MDNS, 5353), (MDNS_STATION, 255));
        goes(stack, &socket, ([255; 4], 7), ([0xFF; 6], 64));
    });
}

#[test]
fn a_group_is_heard_by_who_joined_it_and_on_its_port_alone() {
    world(2, |stack| {
        let one = stack.open(PORT, best_effort()).unwrap();
        let other = stack.open(PORT + 1, best_effort()).unwrap();
        assert_eq!(input!(stack, frame(MDNS_STATION, MDNS, 1)), []);
        assert_eq!(received!(stack, &one), [0_u8; 0], "nobody is in it");

        stack.join_group(&one, group(MDNS)).unwrap();
        stack.join_group(&one, group(MDNS)).unwrap();
        stack.join_group(&other, group(OTHER)).unwrap();
        assert_eq!(
            stack.join_group(&other, group(MDNS)),
            Err(JoinRefused::Full),
            "a second time takes no second place, and there are two"
        );
        assert_eq!(input!(stack, frame(MDNS_STATION, MDNS, 2)), []);
        // To our station alone, as an access point may send it on.
        assert_eq!(input!(stack, frame(LOCAL, MDNS, 3)), []);
        assert_eq!(received!(stack, &one), [2, 3]);

        // The other is in that group, and this one has the port.
        assert_eq!(
            input!(stack, frame(OTHER_STATION, OTHER, 4)),
            [NetEvent::NoSocket]
        );
        assert_eq!(received!(stack, &one), [0_u8; 0]);
        assert_eq!(received!(stack, &other), []);
    });
}

/// RFC 1112, 6.4 and 7.2; RFC 1122, 3.2.1.3 and 3.3.6.
#[test]
fn what_only_looks_like_a_datagram_to_the_group_is_let_go() {
    world(2, |stack| {
        let socket = stack.open(PORT, best_effort()).unwrap();
        stack.join_group(&socket, group(MDNS)).unwrap();
        // Another group of the same station address, and our own address in a frame to all of them.
        assert_eq!(input!(stack, frame(MDNS_STATION, ITS_TWIN, 1)), []);
        assert_eq!(input!(stack, frame(MDNS_STATION, OUR_IP, 2)), []);
        // From a group: no host is that.
        let mut from_a_group = frame(MDNS_STATION, MDNS, 3);
        from_a_group[26..30].copy_from_slice(&OTHER);
        sums(&mut from_a_group);
        assert_eq!(input!(stack, from_a_group), [NetEvent::BadSource]);
        assert_eq!(received!(stack, &socket), []);
    });
}

#[test]
fn a_group_is_left_by_name_by_a_close_and_by_the_network_s_end() {
    world(1, |stack| {
        let socket = stack.open(PORT, best_effort()).unwrap();
        stack.join_group(&socket, group(MDNS)).unwrap();
        stack.leave_group(&socket, group(OTHER)).unwrap();
        input!(stack, frame(MDNS_STATION, MDNS, 1));
        stack.leave_group(&socket, group(MDNS)).unwrap();
        input!(stack, frame(MDNS_STATION, MDNS, 2));
        assert_eq!(received!(stack, &socket), [1]);

        stack.join_group(&socket, group(MDNS)).unwrap();
        stack.close(socket).unwrap();
        // The place is free, and who has the port next is in no group.
        let next = stack.open(PORT, best_effort()).unwrap();
        input!(stack, frame(MDNS_STATION, MDNS, 3));
        assert_eq!(received!(stack, &next), []);
        stack.join_group(&next, group(OTHER)).unwrap();

        stack.ends();
        assert_eq!(
            stack.join_group(&next, group(MDNS)),
            Err(JoinRefused::Stale)
        );
        assert_eq!(stack.leave_group(&next, group(MDNS)), Err(StaleSocket));
        stack.begins();
        let again = stack.open(PORT, best_effort()).unwrap();
        input!(stack, frame(OTHER_STATION, OTHER, 4));
        assert_eq!(received!(stack, &again), []);
        stack.join_group(&again, group(MDNS)).unwrap();
        input!(stack, frame(MDNS_STATION, MDNS, 5));
        assert_eq!(received!(stack, &again), [5]);
    });
}
