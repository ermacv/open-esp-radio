//! The word that a datagram did not arrive, on its way to whoever sent it.

extern crate std;

use std::boxed::Box;
use std::vec::Vec;

use oer_protocols_ieee802_wire::{EtherType, Eui48};
use oer_protocols_network_core::{
    Arrival, Outcome, Remote, Undelivered, WhyUndelivered, with_local_network,
};
use oer_protocols_network_wire::address::Ipv4Address;
use oer_protocols_network_wire::checksum::Checksum;
use oer_protocols_network_wire::ethernet::EthernetHeader;
use oer_protocols_network_wire::ip::{DsField, IpProtocol, Ipv4Fields};
use oer_tools_test_time_virtual::VirtualClock;

use super::{
    LOCAL, OUR_IP, PEER, PEER_IP, WirePort, bench, peer, run, run_tasks, send_one, settle,
    udp_frame,
};
use crate::Sent;

/// The peer's word that nobody has the port of a datagram from `port` to `to`.
pub(super) fn nobody(port: u16, to: Remote) -> Vec<u8> {
    let mut message = std::vec![3, 3, 0, 0, 0, 0, 0, 0];
    message.extend([0x45, 0, 0, 0x1E, 0, 9, 0x40, 0, 63, 17, 0, 0]);
    message.extend(OUR_IP);
    message.extend(to.address.octets());
    message.extend(port.to_be_bytes());
    message.extend(to.port.to_be_bytes());
    message.extend([0, 10, 0, 0]);
    let sum = Checksum::new().with(&message).finish().to_be_bytes();
    message[2..4].copy_from_slice(&sum);
    let mut frame = EthernetHeader {
        destination: Eui48::new(LOCAL),
        source: Eui48::new(PEER),
        ether_type: EtherType::IPV4,
    }
    .to_bytes()
    .to_vec();
    let header = Ipv4Fields {
        services: DsField::from_bytes([0]),
        total_length: u16::try_from(20 + message.len()).unwrap(),
        identification: 1,
        time_to_live: 64,
        protocol: IpProtocol::ICMP,
        source: Ipv4Address::new(PEER_IP),
        destination: Ipv4Address::new(OUR_IP),
    };
    frame.extend_from_slice(&header.to_bytes());
    frame.extend_from_slice(&message);
    frame
}

pub(super) const fn unreachable(remote: Remote) -> Undelivered {
    Undelivered {
        remote,
        why: WhyUndelivered::PortUnreachable,
    }
}

fn arrive<const N: usize>(wire: &WirePort, frames: [Vec<u8>; N]) {
    let mut wire = wire.0.borrow_mut();
    wire.incoming.extend(frames);
    wire.wake();
}

/// The datagram's command ended long before, and a wait for the answer hears that
/// none comes.
#[test]
fn a_wait_for_an_answer_hears_that_nobody_has_the_port() {
    with_local_network(|right| {
        let _ended = run(bench(right), async |socket, wire| {
            assert_eq!(send_one(socket, b"?").await, Sent::Ended(Outcome::Accepted));
            let mut receive = Box::pin(socket.receive());
            let first = embassy_futures::poll_once(&mut receive);
            assert!(first.is_pending());
            arrive(wire, [nobody(5000, peer())]);
            let Arrival::Undelivered(word) = receive.await.unwrap() else {
                panic!("nothing was received");
            };
            assert_eq!(word, unreachable(peer()));
        });
    });
}

/// In the order they came, whatever the turn that brought each.
#[test]
fn words_and_datagrams_come_in_their_order() {
    with_local_network(|right| {
        let _ended = run(bench(right), async |socket, wire| {
            for round in 0..4_u8 {
                let to = Remote {
                    port: 100 + u16::from(round),
                    ..peer()
                };
                let (data, word) = (udp_frame(5000, &[round]), nobody(5000, to));
                let word_first = round % 2 == 0;
                let [first, second] = if word_first {
                    [word, data]
                } else {
                    [data, word]
                };
                arrive(wire, [first]);
                settle().await;
                arrive(wire, [second]);
                settle().await;
                for word_now in [word_first, !word_first] {
                    match socket.receive().await.unwrap() {
                        Arrival::Undelivered(word) => {
                            assert!(word_now);
                            assert_eq!(word, unreachable(to));
                        }
                        Arrival::Datagram(datagram) => {
                            assert!(!word_now);
                            assert_eq!(datagram.block.octets(), [round]);
                            socket.release(datagram.block).ok().unwrap();
                        }
                    }
                }
                assert!(socket.try_receive().is_none());
            }
        });
    });
}

/// After a stop the blocks behind a word are found as those before it.
#[test]
fn a_word_hides_no_block_from_its_owner() {
    with_local_network(|right| {
        let super::Bench {
            mut service,
            mut socket,
            wire,
            stop,
            ..
        } = bench(right);
        let clock = Box::leak(Box::new(VirtualClock::new()));
        let drive = async {
            arrive(&wire, [nobody(5000, peer())]);
            settle().await;
            arrive(&wire, [udp_frame(5000, b"behind")]);
            settle().await;
            stop.try_send(()).ok().unwrap();
        };
        run_tasks(clock, service.run(clock, &mut ()), drive);
        let mut ended = service.retire();
        assert_eq!(ended.retired.pool.outstanding(), 1);
        super::returned(&mut ended, &mut socket);
    });
}

/// Nor from the service, when the socket is dropped with both unread.
#[test]
fn a_dropped_socket_s_words_keep_no_block() {
    with_local_network(|right| {
        let super::Bench {
            mut service,
            socket,
            wire,
            stop,
            ..
        } = bench(right);
        let clock = Box::leak(Box::new(VirtualClock::new()));
        let drive = async {
            arrive(&wire, [nobody(5000, peer())]);
            settle().await;
            arrive(&wire, [udp_frame(5000, b"behind")]);
            settle().await;
            drop(socket);
            settle().await;
            stop.try_send(()).ok().unwrap();
        };
        run_tasks(clock, service.run(clock, &mut ()), drive);
        let mut ended = service.retire();
        ended.collect();
        assert_eq!(ended.retired.pool.outstanding(), 0);
    });
}
