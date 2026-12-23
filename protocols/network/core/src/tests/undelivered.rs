//! A word from the way about a datagram: whose it is, what it says, and what it
//! may cost.

extern crate std;

use std::vec::Vec;

use oer_protocols_network_contracts_ethernet::Holding;
use oer_protocols_network_wire::address::Ipv4Address;

use super::echo::icmp_frame;
use super::streams::troubled::{EXCEEDED, PROBLEM, QUENCH, Quote, UNREACHABLE, message};
use super::{Dropped, GATEWAY, OUR_IP, PEER_IP, at, best_effort, interface, run, run_small};
use crate::{
    Arrival, DatagramSize, Group, IcmpDrop, NetEvent, Remote, Undelivered, WhyUndelivered,
};

const PORT: u16 = 5000;

/// Our datagram of `data` octets to `port` of `destination`.
fn quote(destination: [u8; 4], port: u16, data: u32) -> Quote {
    Quote {
        source: OUR_IP,
        destination,
        protocol: 17,
        ports: (PORT, port),
        // The UDP length and the checksum lie where TCP has its number.
        sequence: (8 + data) << 16 | 0xBEEF,
    }
}

fn word(destination: [u8; 4], port: u16, why: WhyUndelivered) -> Undelivered {
    Undelivered {
        remote: Remote {
            address: Ipv4Address::new(destination),
            port,
        },
        why,
    }
}

/// A frame that says so of `quote`.
fn says((kind, code, rest): (u8, u8, u16), quote: Quote) -> Vec<u8> {
    icmp_frame(OUR_IP, &message(kind, code, rest, quote))
}

const NOBODY: (u8, u8, u16) = (UNREACHABLE, 3, 0);
const STRAY: [NetEvent; 1] = [NetEvent::Icmp(IcmpDrop::Stray)];

/// Hand `frame` in: what is reported of it.
macro_rules! input {
    ($stack:expr, $frame:expr) => {{
        let mut dropped = Dropped::default();
        $stack.input(at(0), &$frame, &mut dropped);
        dropped.0
    }};
}

/// The next arrival, which is a word; `None` if nothing waits.
macro_rules! heard {
    ($stack:expr, $socket:expr) => {
        match $stack.receive($socket).unwrap() {
            Some(Arrival::Undelivered(word)) => Some(word),
            None => None,
            Some(Arrival::Datagram(_)) => panic!("a datagram, and no word"),
        }
    };
}

macro_rules! world {
    ($test:expr) => {
        run(interface(OUR_IP, 24, Some(GATEWAY)), $test)
    };
}

/// RFC 1122, 4.1.3.3: every error is told, each as one of three words. These
/// cores have no TCP.
#[test]
fn every_error_is_told_as_what_it_says() {
    use WhyUndelivered::{PortUnreachable, Unreachable};
    let unreachable = (0..=15).filter(|code| *code != 4).map(|code| {
        let why = if code == 2 || code == 3 {
            PortUnreachable
        } else {
            Unreachable
        };
        ((UNREACHABLE, code, 0), why)
    });
    let others = [(EXCEEDED, 0, 0), (EXCEEDED, 1, 0), (PROBLEM, 0, 0)];
    for (error, why) in unreachable.chain(others.map(|error| (error, Unreachable))) {
        world!(|stack| {
            let socket = stack.open(PORT, best_effort()).unwrap();
            let free = stack.pool().free();
            assert!(input!(stack, says(error, quote(PEER_IP, 53, 30))).is_empty());
            assert_eq!(heard!(stack, &socket), Some(word(PEER_IP, 53, why)));
            assert_eq!(heard!(stack, &socket), None);
            assert_eq!(stack.pool().free(), free, "a word takes no block");
        });
    }
}

/// RFC 1191, 3 and 5; 28 octets are the headers'.
#[test]
fn a_size_is_told_if_the_datagram_was_larger() {
    for (mtu, data, size) in [
        (1420, 1472, Some(1392)),
        (1420, 1393, Some(1392)),
        // It had that size already, or less.
        (1420, 1392, None),
        (1500, 1000, None),
        // No size named: 576.
        (0, 1472, Some(548)),
        (0, 549, Some(548)),
        (0, 548, None),
        (0, 30, None),
        // No way is narrower than 68.
        (68, 41, Some(40)),
        (67, 100, Some(40)),
        (1, 1472, Some(40)),
        (1, 40, None),
    ] {
        world!(|stack| {
            let socket = stack.open(PORT, best_effort()).unwrap();
            let frame = says((UNREACHABLE, 4, mtu), quote(PEER_IP, 53, data));
            assert!(input!(stack, frame).is_empty());
            let heard = heard!(stack, &socket).unwrap().why;
            let told = match heard {
                WhyUndelivered::TooLarge(size) => Some(size.octets()),
                WhyUndelivered::Unreachable => None,
                WhyUndelivered::PortUnreachable => panic!("its host was not asked"),
            };
            assert_eq!(told, size, "{mtu} of {data}");
        });
    }
    assert_eq!(DatagramSize::LEAST.octets(), 40);
}

#[test]
fn a_word_of_what_no_socket_sent_is_a_stray() {
    world!(|stack| {
        let socket = stack.open(PORT, best_effort()).unwrap();
        let ours = quote(PEER_IP, 53, 30);
        let strays = [
            Quote {
                ports: (PORT + 1, 53),
                ..ours
            },
            // Its remote port is no port of ours.
            Quote {
                ports: (53, PORT),
                ..ours
            },
            Quote {
                source: PEER_IP,
                ..ours
            },
            // Nobody may say so of what went to many, RFC 1122, 3.2.2.
            quote([255; 4], 53, 30),
            quote([192, 0, 2, 255], 53, 30),
            quote([224, 0, 0, 251], 53, 30),
            // No TCP here, and a protocol nobody sends.
            Quote {
                protocol: 6,
                ..ours
            },
            Quote {
                protocol: 132,
                ..ours
            },
        ];
        for stray in strays {
            assert_eq!(input!(stack, says(NOBODY, stray)), STRAY);
        }
        // RFC 6633, 5.
        let quench = says((QUENCH, 0, 0), ours);
        assert_eq!(input!(stack, quench), [NetEvent::Icmp(IcmpDrop::Other)]);
        assert_eq!(heard!(stack, &socket), None);
        // A closed socket hears nothing.
        let close = stack.close(socket).unwrap();
        assert_eq!(input!(stack, says(NOBODY, ours)), STRAY);
        stack.drop_observer(close);
    });
}

#[test]
fn a_broken_word_is_none() {
    world!(|stack| {
        let socket = stack.open(PORT, best_effort()).unwrap();
        let whole = message(UNREACHABLE, 3, 0, quote(PEER_IP, 53, 30));
        let mut wrong = whole.clone();
        wrong[9] ^= 1;
        assert_eq!(
            input!(stack, icmp_frame(OUR_IP, &wrong)),
            [NetEvent::Icmp(IcmpDrop::Checksum)]
        );
        for length in 1..whole.len() {
            let mut cut = whole[..length].to_vec();
            if length >= 4 {
                cut[2..4].fill(0);
                let sum = oer_protocols_network_wire::checksum::Checksum::new().with(&cut);
                cut[2..4].copy_from_slice(&sum.finish().to_be_bytes());
            }
            let dropped = input!(stack, icmp_frame(OUR_IP, &cut));
            assert!(
                matches!(
                    dropped[..],
                    [NetEvent::Icmp(IcmpDrop::Malformed | IcmpDrop::Checksum)]
                ),
                "{length}: {dropped:?}"
            );
        }
        assert_eq!(heard!(stack, &socket), None);
    });
}

/// A word is a hint and a datagram is data: with one place left it is the
/// datagram's, whoever the word is about. These queues have two places.
#[test]
fn the_last_place_is_a_datagram_s() {
    world!(|stack| {
        let socket = stack.open(PORT, best_effort()).unwrap();
        assert!(input!(stack, says(NOBODY, quote(PEER_IP, 53, 30))).is_empty());
        for port in 54..60 {
            let another = says(NOBODY, quote(PEER_IP, port, 30));
            assert_eq!(input!(stack, another), [NetEvent::ReceiveFull]);
        }
        assert!(input!(stack, super::udp_frame(7, PORT, b"data")).is_empty());
        // In order.
        let first = word(PEER_IP, 53, WhyUndelivered::PortUnreachable);
        assert_eq!(heard!(stack, &socket), Some(first));
        // A datagram that waits leaves one place, and it is not a word's.
        assert_eq!(
            input!(stack, says(NOBODY, quote(PEER_IP, 53, 30))),
            [NetEvent::ReceiveFull]
        );
        let Some(Arrival::Datagram(datagram)) = stack.receive(&socket).unwrap() else {
            panic!("the datagram had its place");
        };
        assert_eq!(datagram.block.octets(), b"data");
        stack.pool().give(datagram.block);
    });
}

#[test]
fn an_empty_queue_of_one_place_takes_a_word() {
    run_small(|stack| {
        let socket = stack.open(PORT, best_effort()).unwrap();
        assert!(input!(stack, says(NOBODY, quote(PEER_IP, 53, 30))).is_empty());
        let word = word(PEER_IP, 53, WhyUndelivered::PortUnreachable);
        assert_eq!(heard!(stack, &socket), Some(word));
    });
}

#[test]
fn equal_words_wait_as_one() {
    world!(|stack| {
        let socket = stack.open(PORT, best_effort()).unwrap();
        for _ in 0..16 {
            assert!(input!(stack, says(NOBODY, quote(PEER_IP, 53, 30))).is_empty());
        }
        let word = word(PEER_IP, 53, WhyUndelivered::PortUnreachable);
        assert_eq!(heard!(stack, &socket), Some(word));
        assert_eq!(heard!(stack, &socket), None);
        // Read, it may come again.
        assert!(input!(stack, says(NOBODY, quote(PEER_IP, 53, 30))).is_empty());
        assert_eq!(heard!(stack, &socket), Some(word));
    });
}

/// A lending socket and a local producer's hear them too; the producer's word is
/// asked for by itself, and a datagram is no word.
#[test]
fn every_kind_of_socket_hears() {
    world!(|stack| {
        stack.pool().loans().pool(4, 1).unwrap();
        let lending = stack
            .open_lending(PORT, best_effort(), Group::shared(), 1)
            .unwrap();
        let local = stack.open_local(PORT + 1, best_effort()).unwrap();
        let ours = quote(PEER_IP, 53, 30);
        let locals = Quote {
            ports: (PORT + 1, 53),
            ..ours
        };
        assert!(input!(stack, says(NOBODY, ours)).is_empty());
        assert!(input!(stack, says(NOBODY, locals)).is_empty());
        let word = word(PEER_IP, 53, WhyUndelivered::PortUnreachable);
        assert_eq!(heard!(stack, &lending), Some(word));
        assert_eq!(stack.next_undelivered(&local), Some(word));
        assert_eq!(stack.next_undelivered(&local), None);
        let copied = Holding::Copied(oer_protocols_network_contracts_ethernet::CopyReason::Format);
        let frame = super::udp_frame(7, PORT, b"data");
        stack.port_mut().received.push_back((frame, copied));
        let _read = stack.take_frame(at(0), &mut (), &());
        assert_eq!(stack.next_undelivered(&lending), None);
        assert!(stack.receive(&lending).unwrap().is_some(), "it stayed");
    });
}

/// A word that waits holds nothing a close or a retirement gives back, and is
/// counted as no datagram.
#[test]
fn a_word_left_unread_goes_with_its_socket() {
    world!(|stack| {
        let free = stack.pool().free();
        let socket = stack.open(PORT, best_effort()).unwrap();
        assert!(input!(stack, says(NOBODY, quote(PEER_IP, 53, 30))).is_empty());
        let close = stack.close(socket).unwrap();
        assert_eq!(stack.pool().free(), free);
        stack.drop_observer(close);
        let again = stack.open(PORT, best_effort()).unwrap();
        assert_eq!(heard!(stack, &again), None, "it was the last one's");
    });
}
