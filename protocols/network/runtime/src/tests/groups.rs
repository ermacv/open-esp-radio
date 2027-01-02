//! A socket's groups of hosts, by the service.

extern crate std;

use oer_protocols_network_core::{JoinRefused, StaleSocket, TimeToLive, with_local_network};
use oer_protocols_network_wire::address::{Ipv4Address, Ipv4Group};
use oer_protocols_network_wire::checksum::Checksum;
use std::vec::Vec;

use super::{bench, datagram, run, udp_frame};

const GROUP: [u8; 4] = [239, 1, 2, 3];

fn group() -> Ipv4Group {
    Ipv4Group::new(Ipv4Address::new(GROUP)).unwrap()
}

/// A datagram to [`GROUP`] and `port`, whose sum nobody computed (RFC 768).
fn to_the_group(port: u16, data: &[u8]) -> Vec<u8> {
    let mut frame = udp_frame(port, data);
    frame[..6].copy_from_slice(&[0x01, 0, 0x5E, 1, 2, 3]);
    frame[30..34].copy_from_slice(&GROUP);
    frame[24..26].fill(0);
    frame[40..42].fill(0);
    let sum = Checksum::new().with(&frame[14..34]).finish();
    frame[24..26].copy_from_slice(&sum.to_be_bytes());
    frame
}

#[test]
fn a_socket_hears_the_group_that_it_joined() {
    with_local_network(|right| {
        let mut bench = bench(right);
        bench.service.join_group(&bench.socket, group()).unwrap();
        let _ended = run(bench, async |socket, wire| {
            {
                let mut wire = wire.0.borrow_mut();
                wire.incoming.push_back(to_the_group(5000, b"to all"));
                wire.wake();
            }
            let arrived = datagram(socket.receive().await.unwrap());
            assert_eq!(arrived.block.octets(), b"to all");
        });
    });
}

#[test]
fn a_socket_of_a_network_that_ended_joins_nothing() {
    with_local_network(|right| {
        let mut bench = bench(right);
        let (service, socket) = (&mut bench.service, &bench.socket);
        service.join_group(socket, group()).unwrap();
        service.leave_group(socket, group()).unwrap();
        service.to_groups_within(socket, TimeToLive::MOST).unwrap();
        service.end();
        assert_eq!(service.join_group(socket, group()), Err(JoinRefused::Stale));
        assert_eq!(service.leave_group(socket, group()), Err(StaleSocket));
    });
}
