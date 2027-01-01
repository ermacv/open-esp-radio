//! A link that comes up anew may be another network's: nobody is known to be where they were.

use super::*;

/// The link's state at the port, then one pass of the owner: the destination and the type of each frame that went.
fn turn<B>(stack: &mut Stack<'_, B>, now: Instant) -> Vec<([u8; 6], EtherType)> {
    stack.observe_link(now);
    stack.tick(now, &mut ());
    let mut passes = Passes::default();
    while stack.poll_demand(now).is_some() {
        passes.one();
        send_next(stack, now).unwrap();
    }
    core::mem::take(&mut stack.port_mut().sent)
        .iter()
        .map(|frame| {
            let (header, _) = EthernetHeader::parse(frame).unwrap();
            (header.destination.octets(), header.ether_type)
        })
        .collect()
}

const ASKS: ([u8; 6], EtherType) = ([0xFF; 6], EtherType::ARP);

/// `test` with a link, a peer that is known there, and a socket.
fn linked(
    test: impl for<'n> FnOnce(&mut Stack<'n, LocalNetwork<'n>>, crate::SocketId<LocalNetwork<'n>>),
) {
    world!(|stack| {
        stack.port_mut().up = Some(1);
        assert_eq!(turn(stack, at(0)), []);
        knows_peer(stack);
        let socket = stack.open(7, best_effort()).unwrap();
        test(stack, socket);
    });
}

/// In another network the address of before is another station's: the next datagram asks, and goes to who answers.
#[test]
fn a_known_neighbor_is_asked_for_again_on_another_link() {
    linked(|stack, socket| {
        let first = filled(stack.pool(), b"first");
        let first = stack.send(at(1), &socket, peer(), first).unwrap();
        assert_eq!(turn(stack, at(1)), [(PEER, EtherType::IPV4)]);
        assert_eq!(finished(stack.take_result(first)), Outcome::Accepted);
        // A link that is lost and the one that it was say nothing of who is there.
        stack.port_mut().up = None;
        assert_eq!(turn(stack, at(2)), []);
        stack.port_mut().up = Some(2);
        assert_eq!(turn(stack, at(3)), [], "nobody needs it yet");
        let second = filled(stack.pool(), b"second");
        stack.send(at(4), &socket, peer(), second).unwrap();
        assert_eq!(turn(stack, at(4)), [ASKS]);
        let answer = arp_frame(Operation::Reply, (MOVED, PEER_IP), OUR_IP);
        stack.input(at(5), &answer, &mut ());
        assert_eq!(turn(stack, at(5)), [(MOVED, EtherType::IPV4)]);
        // The link stands: the next one goes at once.
        let third = filled(stack.pool(), b"third");
        stack.send(at(6), &socket, peer(), third).unwrap();
        assert_eq!(turn(stack, at(6)), [(MOVED, EtherType::IPV4)]);
    });
}

/// A datagram that waits as the link changes, its neighbor known or asked for, asks there from the first request on. It
/// goes to who answers, and ends as ever if nobody does.
#[test]
fn what_waits_for_a_neighbor_asks_on_the_other_link() {
    for known in [true, false] {
        for answered in [true, false] {
            linked(|stack, socket| {
                let to = Remote {
                    address: Ipv4Address::new(if known { PEER_IP } else { [192, 0, 2, 3] }),
                    port: 7,
                };
                let block = filled(stack.pool(), b"waits");
                let command = stack.send(at(10), &socket, to, block).unwrap();
                if !known {
                    // Two of the three requests are spent.
                    assert_eq!(turn(stack, at(10)), [ASKS]);
                    assert_eq!(turn(stack, at(1010)), [ASKS]);
                }
                stack.port_mut().up = Some(2);
                assert_eq!(turn(stack, at(1500)), [ASKS]);
                if answered {
                    let reply = arp_frame(Operation::Reply, (MOVED, to.address.octets()), OUR_IP);
                    stack.input(at(1501), &reply, &mut ());
                    assert_eq!(turn(stack, at(1501)), [(MOVED, EtherType::IPV4)]);
                    assert_eq!(finished(stack.take_result(command)), Outcome::Accepted);
                    return;
                }
                // The one at the door takes none of the three.
                assert_eq!(turn(stack, at(1750)), [ASKS]);
                assert_eq!(turn(stack, at(2750)), [ASKS]);
                assert_eq!(turn(stack, at(3750)), [ASKS]);
                assert_eq!(turn(stack, at(4749)), []);
                assert!(matches!(
                    stack.take_result(command),
                    CommandState::Running(_)
                ));
                assert_eq!(turn(stack, at(4750)), []);
                assert_eq!(finished(stack.take_result(command)), Outcome::Unreachable);
            });
        }
    }
}

/// An ARP reply that is owed to a station of the link before is not sent on this one.
#[test]
fn a_reply_owed_on_the_link_before_does_not_go() {
    linked(|stack, _| {
        let request = arp_frame(Operation::Request, (PEER, PEER_IP), OUR_IP);
        stack.input(at(1), &request, &mut ());
        stack.port_mut().up = Some(2);
        assert_eq!(turn(stack, at(2)), []);
    });
}

/// An access point lets a station's data pass some time behind the link, here 119 ms. What waits as the link comes up asks
/// before that, and the question is lost. It is repeated behind the door, and all that waited goes: well before a second.
/// It is so on each link anew.
#[test]
fn a_question_lost_at_the_door_is_repeated_soon() {
    linked(|stack, socket| {
        for (begins, epoch) in [(1000, 2), (1400, 3)] {
            stack.port_mut().up = None;
            turn(stack, at(begins - 1));
            let waits = filled(stack.pool(), b"waits");
            stack.send(at(begins - 1), &socket, peer(), waits).unwrap();
            stack.port_mut().up = Some(epoch);
            let mut sent = Vec::new();
            for now in begins..begins + 1500 {
                for frame in turn(stack, at(now)) {
                    sent.push((now - begins, frame));
                    if frame == ASKS && now - begins >= 119 {
                        let answer = arp_frame(Operation::Reply, (PEER, PEER_IP), OUR_IP);
                        stack.input(at(now), &answer, &mut ());
                    }
                }
                if now == begins + 300 {
                    break;
                }
            }
            let goes = (PEER, EtherType::IPV4);
            assert_eq!(sent, [(0, ASKS), (250, ASKS), (251, goes)]);
        }
    });
}

/// A neighbor that answers at once is asked once. One that is asked for later on the link has no shut door before it, and
/// the question waits its second.
#[test]
fn only_a_question_at_the_door_is_repeated_soon() {
    linked(|stack, socket| {
        stack.port_mut().up = Some(2);
        turn(stack, at(1000));
        let to = |last| Remote {
            address: Ipv4Address::new([192, 0, 2, last]),
            port: 7,
        };
        let first = filled(stack.pool(), b"first");
        stack.send(at(1249), &socket, peer(), first).unwrap();
        assert_eq!(turn(stack, at(1249)), [ASKS]);
        let answer = arp_frame(Operation::Reply, (PEER, PEER_IP), OUR_IP);
        stack.input(at(1250), &answer, &mut ());
        assert_eq!(turn(stack, at(1250)), [(PEER, EtherType::IPV4)]);
        let later = filled(stack.pool(), b"later");
        stack.send(at(1250), &socket, to(9), later).unwrap();
        assert_eq!(turn(stack, at(1250)), [ASKS]);
        for now in 1251..2250 {
            assert_eq!(turn(stack, at(now)), [], "{now}");
        }
        assert_eq!(turn(stack, at(2250)), [ASKS]);
    });
}
