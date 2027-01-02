//! A frame that a port copied into a block of the network's: a datagram's block is its socket's as it
//! lies, and every other goes home.

use super::*;
use oer_protocols_network_contracts_ethernet::CopiedFrame;

/// `frame` as a port copies it into `block`.
fn copy<'n, B>(mut block: Block<'n, B, SIZE>, frame: &[u8]) -> CopiedFrame<Block<'n, B, SIZE>> {
    let (ethernet, payload) = EthernetHeader::parse(frame).unwrap();
    // What lay there before is no part of the frame.
    block.space().fill(0xEE);
    let mut room = Slot::new(block.space());
    let length = room.filled(payload.len()).unwrap();
    room.octets()[..payload.len()].copy_from_slice(payload);
    CopiedFrame {
        destination: ethernet.destination,
        source: ethernet.source,
        ether_type: ethernet.ether_type,
        length,
        place: block,
    }
}

#[derive(Default)]
struct Heard(Vec<NetEvent>);

impl EventSink<NetEvent> for Heard {
    fn event(&mut self, event: NetEvent) {
        self.0.push(event);
    }
}

/// The datagram is read out of the very block that the port wrote: its octets are nowhere else in
/// the pool. The block counts toward the socket's group from then on, and is as any other when it
/// comes home.
#[test]
fn a_copied_datagram_is_its_sockets_in_the_block_it_lies_in() {
    with_local_network(|right| {
        let (mut pool, brand, [ports, sockets]) = grouped(right, [2, 1]);
        let mut core: crate::Core<'_, _, SIZE, 2, 2, 2, 2> = crate::Core::new(
            std::boxed::Box::leak(std::boxed::Box::default()),
            brand,
            interface(OUR_IP, 24, None),
        );
        let socket = core.open_in(5000, best_effort(), sockets).unwrap();
        let frame = udp_frame(7, 5000, b"in place");
        let mut events = Heard::default();
        let place = pool.take_as(ports).unwrap();
        core.input_block(at(1), copy(place, &frame), &mut pool, &mut events);
        assert_eq!((pool.held(ports), pool.held(sockets)), (0, 1));
        let arrival = core.receive(&socket).unwrap().unwrap();
        let mut got = datagram(arrival);
        assert_eq!(got.block.octets(), b"in place");
        assert_eq!(got.to(), crate::SentTo::Us);
        assert_eq!(
            got.remote,
            Remote {
                address: Ipv4Address::new(PEER_IP),
                port: 7
            }
        );

        // The socket's group is at its limit: the next has no block of it, and goes home.
        let place = pool.take_as(ports).unwrap();
        core.input_block(at(1), copy(place, &frame), &mut pool, &mut events);
        assert_eq!(events.0, [NetEvent::GroupLimit]);
        assert_eq!((pool.held(ports), pool.held(sockets)), (0, 1));

        // Filled anew it holds what it is given, from its first octet on.
        got.block.fill(b"again").unwrap();
        assert_eq!(got.block.octets(), b"again");
        pool.give(got.block);
        assert_eq!(pool.free(), BLOCKS);
        let block = pool.take().unwrap();
        assert!(block.octets().is_empty());
        pool.give(block);
    });
}

/// One with a wrong sum goes home, and its socket hears nothing.
#[test]
fn a_copied_datagram_with_a_wrong_sum_goes_home() {
    with_local_network(|right| {
        let (mut pool, brand, [ports]) = grouped(right, [2]);
        let mut core: crate::Core<'_, _, SIZE, 2, 2, 2, 2> = crate::Core::new(
            std::boxed::Box::leak(std::boxed::Box::default()),
            brand,
            interface(OUR_IP, 24, None),
        );
        let socket = core.open(5000, best_effort()).unwrap();
        let mut frame = udp_frame(7, 5000, b"in place");
        *frame.last_mut().unwrap() ^= 1;
        let mut events = Heard::default();
        let place = pool.take_as(ports).unwrap();
        core.input_block(at(1), copy(place, &frame), &mut pool, &mut events);
        assert_eq!(events.0, [NetEvent::Checksum]);
        assert!(core.receive(&socket).unwrap().is_none());
        assert_eq!(pool.free(), BLOCKS);
    });
}

/// A block that counts toward the socket's own group already takes no more of it: at the group's
/// limit the datagram is the socket's still.
#[test]
fn a_block_of_the_sockets_own_group_is_no_second_one() {
    with_local_network(|right| {
        let (mut pool, brand, [group]) = grouped(right, [1]);
        let mut core: crate::Core<'_, _, SIZE, 2, 2, 2, 2> = crate::Core::new(
            std::boxed::Box::leak(std::boxed::Box::default()),
            brand,
            interface(OUR_IP, 24, None),
        );
        let socket = core.open_in(5000, best_effort(), group).unwrap();
        let place = pool.take_as(group).unwrap();
        let frame = copy(place, &udp_frame(7, 5000, b"in place"));
        core.input_block(at(1), frame, &mut pool, &mut ());
        assert_eq!(pool.held(group), 1);
        assert!(core.receive(&socket).unwrap().is_some());
    });
}

/// What is no datagram of a socket is read where it lies, and its block goes home at once.
#[test]
fn a_block_of_no_sockets_goes_home() {
    with_local_network(|right| {
        let (mut pool, brand) = claimed(right);
        let mut core: crate::Core<'_, _, SIZE, 2, 2, 2, 2> = crate::Core::new(
            std::boxed::Box::leak(std::boxed::Box::default()),
            brand,
            interface(OUR_IP, 24, None),
        );
        for frame in [
            arp_frame(Operation::Request, (PEER, PEER_IP), OUR_IP),
            udp_frame(7, 5000, b"to nobody"),
        ] {
            let place = pool.take().unwrap();
            core.input_block(at(1), copy(place, &frame), &mut pool, &mut ());
            assert_eq!(pool.free(), BLOCKS);
        }
        assert!(core.poll_demand(at(1)).is_some(), "the request is answered");

        // A length that the block cannot hold is no frame.
        let place = pool.take().unwrap();
        let mut frame = copy(place, &udp_frame(7, 5000, b"x"));
        frame.length = Slot::new(&mut [0; SIZE + 1]).filled(SIZE + 1).unwrap();
        let mut events = Heard::default();
        core.input_block(at(1), frame, &mut pool, &mut events);
        assert_eq!(events.0, [NetEvent::TooLong]);
        assert_eq!(pool.free(), BLOCKS);
    });
}

/// The right to give a port blocks is there where each holds a whole packet of the interface's.
#[test]
fn a_block_shorter_than_a_packet_is_no_place_to_copy_into() {
    assert!(crate::CopyPlaces::<1500>::new(Mtu::ETHERNET).is_some());
    assert!(crate::CopyPlaces::<1499>::new(Mtu::ETHERNET).is_none());
}
