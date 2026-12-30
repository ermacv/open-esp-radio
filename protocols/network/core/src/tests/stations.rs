//! A neighbor is one station: a packet whose sender is a group, or nobody, teaches nothing and is
//! answered by nothing.

use super::*;

/// Everybody, a group of them, and the address that is nobody's.
const NO_STATION: [[u8; 6]; 3] = [[0xFF; 6], [0x01, 0, 0x5E, 0, 0, 1], [0; 6]];

/// Where the frames that went were for.
fn went<B>(stack: &mut Stack<'_, B>) -> Vec<Eui48> {
    core::mem::take(&mut stack.port_mut().sent)
        .iter()
        .map(|frame| EthernetHeader::parse(frame).unwrap().0.destination)
        .collect()
}

/// Every packet that says `address` is at no station, in at `now`: each is told as malformed.
fn lies<B>(stack: &mut Stack<'_, B>, now: Instant, address: [u8; 4]) {
    for hardware in NO_STATION {
        for operation in [Operation::Request, Operation::Reply] {
            let mut events = Dropped::default();
            stack.input(
                now,
                &arp_frame(operation, (hardware, address), OUR_IP),
                &mut events,
            );
            assert_eq!(events.0, [NetEvent::Malformed]);
        }
    }
    assert!(stack.port().sent.is_empty());
}

#[test]
fn a_known_neighbor_stays_where_it_is_though_a_packet_says_a_group_has_its_address() {
    world!(|stack| {
        knows_peer(stack);
        let socket = stack.open(5000, best_effort()).unwrap();
        lies(stack, at(1), PEER_IP);
        assert!(stack.poll_demand(at(1)).is_none(), "nobody is answered");
        let block = stack.pool().take().unwrap();
        stack.send(at(1), &socket, peer(), block).unwrap();
        send_next(stack, at(1)).unwrap();
        assert_eq!(went(stack), [Eui48::new(PEER)]);
    });
}

#[test]
fn a_neighbor_asked_for_is_asked_for_still_though_a_packet_says_a_group_has_its_address() {
    world!(|stack| {
        let socket = stack.open(5000, best_effort()).unwrap();
        let block = stack.pool().take().unwrap();
        stack.send(at(0), &socket, peer(), block).unwrap();
        send_next(stack, at(0)).unwrap();
        assert_eq!(went(stack), [Eui48::BROADCAST], "the request");
        lies(stack, at(0), PEER_IP);
        assert!(stack.poll_demand(at(0)).is_none(), "the datagram waits");
        // The station itself answers, and is believed.
        stack.input(
            at(0),
            &arp_frame(Operation::Reply, (PEER, PEER_IP), OUR_IP),
            &mut (),
        );
        send_next(stack, at(0)).unwrap();
        assert_eq!(went(stack), [Eui48::new(PEER)]);
    });
}

/// What answers a frame goes to the station it came from, so there is one, or no answer.
#[test]
fn an_ipv4_frame_from_no_station_is_not_taken() {
    world!(|stack| {
        let _socket = stack.open(5000, best_effort()).unwrap();
        for source in NO_STATION {
            let mut frame = udp_frame(7, 5000, b"from everybody");
            for (octet, of) in frame.iter_mut().skip(Eui48::LEN).zip(source) {
                *octet = of;
            }
            let mut events = Dropped::default();
            stack.input(at(0), &frame, &mut events);
            assert_eq!(events.0, [NetEvent::Malformed]);
        }
        assert!(stack.poll_demand(at(0)).is_none());
    });
}
