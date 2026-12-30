//! Each work's one record: its end told once, with what named it, its place
//! free from then on, and running work offered in the order it was accepted.

use oer_protocols_network_wire::address::Ipv4Address;
use std::vec::Vec;

use super::*;
use crate::{Ends, SocketEnd, Whose, WorkId};
use oer_portable_values_bounded::Index;

/// Four places a socket, to see an order among them.
type Wide<'n, B> = NetworkOwner<'n, B, SIZE, 2, 4, 2, 2, Port>;

fn wide(test: impl for<'n> FnOnce(&mut Wide<'n, LocalNetwork<'n>>)) {
    with_local_network(|right| {
        let (pool, brand) = claimed(right);
        let mut stack =
            NetworkOwner::new(brand, interface(OUR_IP, 24, None), pool, Port::default());
        let request = arp_frame(Operation::Request, (PEER, PEER_IP), OUR_IP);
        stack.input(at(0), &request, &mut ());
        let reply = stack.poll_demand(at(0)).unwrap();
        stack
            .transmit(at(0), reply.grant(), unproduced, |_| true, &())
            .unwrap();
        stack.port_mut().sent.clear();
        test(&mut stack);
    });
}

/// What ended of `ends`' socket and the port did not take: each work and how, `None` its close.
fn told<B>(stack: &mut Wide<'_, B>, ends: &Ends<B>) -> Vec<Option<(WorkId, Outcome)>> {
    finite(core::iter::from_fn(|| stack.next_end(ends, &())))
        .map(|end| match end {
            SocketEnd::Work { work, outcome, .. } => Some((work, outcome)),
            SocketEnd::Closed => None,
        })
        .collect()
}

fn send_wide<B: core::fmt::Debug>(
    stack: &mut Wide<'_, B>,
    socket: &crate::SocketId<B>,
    data: &[u8],
) -> WorkId {
    let block = filled(stack.pool(), data);
    stack.send(at(1), socket, peer(), block).unwrap()
}

fn transmit_next<B>(stack: &mut Wide<'_, B>) {
    let demand = stack.poll_demand(at(1)).unwrap();
    stack
        .transmit(at(1), demand.grant(), unproduced, |_| true, &())
        .unwrap();
}

/// The core takes back the `nth` datagram of those that wait, oldest first.
fn evicts<B: core::fmt::Debug>(stack: &mut Wide<'_, B>, nth: usize) {
    let queued = stack.queued().nth(nth).unwrap();
    assert_eq!(
        stack.evict(queued, Eviction::MemoryPressure),
        Evicted::TakenBack
    );
}

const EVICTED: Outcome = Outcome::Evicted(Eviction::MemoryPressure);

/// The port took it: its end comes with the call that sent it, with its credit, and its place serves the next.
#[test]
fn a_datagram_that_went_ends_with_its_frame() {
    wide(|stack| {
        let socket = stack.open(5000, best_effort()).unwrap();
        let ends = socket.ends();
        for nth in [2, 0, 3] {
            let credit = Index::residue(nth);
            let block = filled(stack.pool(), b"goes");
            let owner = &mut **stack;
            let work = owner.send(at(1), &socket, peer(), block, credit).unwrap();
            assert_eq!(work.place::<4>(), Index::FIRST, "the place that freed");
            let mut next = stack.poll_demand(at(1)).map(|demand| demand.grant());
            let mut port = Port::default();
            let owner = &mut **stack;
            let went = owner
                .transmit(&mut port, at(1), &mut next, unproduced, |_| true, &())
                .unwrap();
            assert_eq!(
                went.ended,
                Some(crate::Went {
                    work,
                    flow: socket.flow(),
                    whose: Whose::Credit(credit),
                })
            );
            assert!(told(stack, &ends).is_empty(), "told once");
        }
    });
}

#[test]
fn each_other_end_is_told_once_in_the_order_it_came() {
    wide(|stack| {
        let socket = stack.open(5000, best_effort()).unwrap();
        let ends = socket.ends();
        let first = send_wide(stack, &socket, b"one");
        let second = send_wide(stack, &socket, b"two");
        let third = send_wide(stack, &socket, b"three");
        assert!(told(stack, &ends).is_empty(), "running work is not told");
        // Three at once take the first three places.
        assert_eq!([first, second, third].map(nth), [0, 1, 2]);
        evicts(stack, 2);
        assert_eq!(told(stack, &ends), [Some((third, EVICTED))]);
        evicts(stack, 1);
        transmit_next(stack);
        assert_eq!(told(stack, &ends), [Some((second, EVICTED))]);
        assert!(told(stack, &ends).is_empty(), "told once");
        assert_eq!(finished(stack.take_result(first)), Outcome::Accepted);
    });
}

#[test]
fn an_end_met_again_is_not_told_again() {
    wide(|stack| {
        let socket = stack.open(5000, best_effort()).unwrap();
        let ends = socket.ends();
        let work = send_wide(stack, &socket, b"evicted");
        let stale = stack.poll_demand(at(1)).unwrap().grant();
        evicts(stack, 0);
        // Its grant and its socket's close meet an end already.
        assert_eq!(
            stack.transmit(at(1), stale, unproduced, |_| true, &()),
            Err(Unsent::Stale)
        );
        assert!(stack.queued().next().is_none());
        let _closing = stack.close(socket).unwrap();
        assert_eq!(told(stack, &ends), [Some((work, EVICTED)), None]);
    });
}

/// A place whose end waits to be told is taken by nobody, and once it is told the next work there is another.
#[test]
fn a_place_is_free_once_its_end_is_told() {
    wide(|stack| {
        let socket = stack.open(5000, best_effort()).unwrap();
        let ends = socket.ends();
        let works = [b"a", b"b", b"c", b"d"].map(|data| send_wide(stack, &socket, data));
        evicts(stack, 2);
        let block = filled(stack.pool(), b"refused");
        let refused = stack.send(at(1), &socket, peer(), block).unwrap_err();
        assert_eq!(refused.reason, SendRefusal::NoPlace);
        assert_eq!(told(stack, &ends), [Some((works[2], EVICTED))]);
        let next = stack
            .send(at(1), &socket, peer(), refused.block)
            .ok()
            .unwrap();
        assert_eq!(nth(next), nth(works[2]));
        assert_ne!(next, works[2], "another generation");
    });
}

#[test]
fn the_ends_of_a_closed_socket_tell_nothing_of_the_next_in_its_place() {
    small!(|stack| {
        let first = stack.open(5000, best_effort()).unwrap();
        let old = first.ends();
        let close = stack.close(first).unwrap();
        stack.closed(close);
        let second = stack.open(5001, best_effort()).unwrap();
        let block = stack.pool().take().unwrap();
        let broadcast = Remote {
            address: Ipv4Address::new([192, 0, 2, 255]),
            port: 7,
        };
        let _work = stack.send(at(0), &second, broadcast, block).unwrap();
        let of_it = second.ends();
        let _closing = stack.close(second).unwrap();
        assert!(stack.next_end(&old, &()).is_none(), "another socket's end");
        assert!(stack.next_end(&of_it, &()).is_some());
    });
}

#[test]
fn running_work_is_offered_in_the_order_it_was_accepted() {
    wide(|stack| {
        let socket = stack.open(5000, best_effort()).unwrap();
        let first = send_wide(stack, &socket, b"first");
        let second = send_wide(stack, &socket, b"second");
        transmit_next(stack);
        assert_eq!(finished(stack.take_result(first)), Outcome::Accepted);
        // The third takes the first's place, and goes after the second.
        let third = send_wide(stack, &socket, b"third");
        assert_eq!(nth(third), 0);
        transmit_next(stack);
        transmit_next(stack);
        assert_eq!(finished(stack.take_result(second)), Outcome::Accepted);
        assert_eq!(finished(stack.take_result(third)), Outcome::Accepted);
        let sent = &stack.port_mut().sent;
        assert!(sent[1].ends_with(b"second") && sent[2].ends_with(b"third"));
    });
}

#[test]
fn a_close_tells_every_running_end_before_its_own() {
    wide(|stack| {
        let socket = stack.open(5000, best_effort()).unwrap();
        let ends = socket.ends();
        let works: Vec<_> = (0..4_u8).map(|n| send_wide(stack, &socket, &[n])).collect();
        let _closing = stack.close(socket).unwrap();
        let mut expected: Vec<_> = works
            .iter()
            .map(|work| Some((*work, Outcome::Closed)))
            .collect();
        expected.push(None);
        assert_eq!(told(stack, &ends), expected);
        assert_eq!(stack.pool().free(), BLOCKS);
    });
}

#[test]
fn acceptance_order_is_no_send_order_a_ready_datagram_goes_before_one_waiting_for_arp() {
    wide(|stack| {
        let socket = stack.open(5000, best_effort()).unwrap();
        let unknown = Remote {
            address: Ipv4Address::new([192, 0, 2, 9]),
            port: 7,
        };
        let block = filled(stack.pool(), b"waits");
        let waiting = stack.send(at(1), &socket, unknown, block).unwrap();
        let ready = send_wide(stack, &socket, b"ready");
        // The ARP request for the unknown neighbor, then the ready datagram:
        // the earlier one is not ready, so it is not offered.
        let order: Vec<_> = finite(stack.demands(at(1), &()))
            .map(|demand| demand.ready().class)
            .collect();
        assert_eq!(order, [Class::Control, Class::Data]);
        transmit_next(stack);
        transmit_next(stack);
        assert_eq!(finished(stack.take_result(ready)), Outcome::Accepted);
        assert!(matches!(
            stack.take_result(waiting),
            CommandState::Running(_)
        ));
    });
}

/// The place of `work`.
fn nth(work: WorkId) -> usize {
    work.place::<4>().get()
}
