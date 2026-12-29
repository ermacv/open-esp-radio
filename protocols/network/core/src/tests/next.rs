//! What goes next: behind a frame of data the core looks at the sockets and the connections alone, and whatever of
//! its own work came since the last whole walk goes before the next frame. The cases of DHCP and of the
//! connections lie beside theirs.

use super::echo::{echo, icmp_frame};
use super::*;
use oer_protocols_network_wire::ip::IpProtocol;

/// Four datagrams to the peer, two in each socket, and nobody reads what became of them.
fn batch<B: core::fmt::Debug>(stack: &mut Stack<B>) -> [crate::SocketId<B>; 2] {
    [5000, 5001].map(|port| {
        let socket = stack.open(port, best_effort()).unwrap();
        for _ in 0..2 {
            let block = filled(stack.pool(), b"batch");
            let command = stack.send(at(0), &socket, peer(), block).unwrap();
            stack.drop_observer(command);
        }
        socket
    })
}

fn ether_type(frame: &[u8]) -> EtherType {
    EthernetHeader::parse(frame).unwrap().0.ether_type
}

#[test]
fn an_arp_reply_goes_before_the_rest_of_a_batch() {
    world!(|stack| {
        knows_peer(stack);
        let _sockets = batch(stack);
        let request = arp_frame(Operation::Request, (PEER, PEER_IP), OUR_IP);
        let sent = urgent_goes_first!(stack, at(1), stack.input(at(1), &request, &mut ()), at(1));
        assert_eq!(ether_type(&sent), EtherType::ARP);
    });
}

#[test]
fn a_request_for_a_new_neighbor_goes_before_the_rest_of_a_batch() {
    world!(|stack| {
        knows_peer(stack);
        let [socket, _] = batch(stack);
        let another = Remote {
            address: Ipv4Address::new([192, 0, 2, 9]),
            port: 7,
        };
        let sent = urgent_goes_first!(
            stack,
            at(1),
            {
                let block = filled(stack.pool(), b"other");
                let command = stack.send(at(1), &socket, another, block).unwrap();
                stack.drop_observer(command);
            },
            at(1)
        );
        assert_eq!(ether_type(&sent), EtherType::ARP);
    });
}

fn is_echo_reply(frame: &[u8]) -> bool {
    let (_, packet) = EthernetHeader::parse(frame).unwrap();
    Ipv4Header::parse(packet).is_ok_and(|ip| ip.protocol() == IpProtocol::ICMP)
}

#[test]
fn an_echo_reply_goes_before_the_rest_of_a_batch() {
    world!(|stack| {
        knows_peer(stack);
        let _sockets = batch(stack);
        let request = icmp_frame(OUR_IP, &echo(1, b"ping"));
        let sent = urgent_goes_first!(stack, at(1), stack.input(at(1), &request, &mut ()), at(1));
        assert!(is_echo_reply(&sent));
    });
}

/// It waits for its neighbor, which is no change of its own: it is ready as another's answer comes.
#[test]
fn an_echo_reply_whose_neighbor_is_known_only_now_goes_before_the_rest_of_a_batch() {
    world!(|stack| {
        // The echo's sender is unknown yet, and the batch goes by the gateway.
        let gateway = arp_frame(Operation::Request, (MOVED, GATEWAY), OUR_IP);
        stack.input(at(0), &gateway, &mut ());
        send_next(stack, at(0)).unwrap();
        stack.input(at(0), &icmp_frame(OUR_IP, &echo(1, b"ping")), &mut ());
        send_next(stack, at(0)).unwrap();
        assert!(stack.poll_demand(at(0)).is_none(), "the echo waits");
        let far = Remote {
            address: Ipv4Address::new([198, 51, 100, 1]),
            port: 7,
        };
        for port in [5000, 5001] {
            let socket = stack.open(port, best_effort()).unwrap();
            for _ in 0..2 {
                let block = filled(stack.pool(), b"batch");
                let command = stack.send(at(0), &socket, far, block).unwrap();
                stack.drop_observer(command);
            }
        }
        let answer = arp_frame(Operation::Reply, (PEER, PEER_IP), OUR_IP);
        let sent = urgent_goes_first!(stack, at(1), stack.input(at(1), &answer, &mut ()), at(1));
        assert!(is_echo_reply(&sent));
    });
}
