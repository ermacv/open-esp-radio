//! Each work's one record: its end told once, by place and generation, the
//! told end no right to its result, and running work offered in the order it
//! was accepted.

use oer_protocols_network_wire::address::Ipv4Address;
use std::vec::Vec;

use super::*;
use crate::{CommandId, Ends, WorkId};
use oer_portable_values_bounded::Index;

/// Four places a socket, to see an order among them.
type Wide<B> = NetworkOwner<'static, B, SIZE, 2, 4, 2, 2, BLOCKS, Port>;

fn wide(test: impl for<'n> FnOnce(&mut Wide<LocalNetwork<'n>>)) {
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

fn told<B, P: FramePort, const S: usize, const C: usize>(
    stack: &mut NetworkOwner<'static, B, SIZE, S, C, 2, 2, BLOCKS, P>,
    ends: &Ends<B>,
) -> Vec<WorkId> {
    // One more than the ends there can be, so that a core that tells one for
    // ever fails the test and does not fill the memory.
    core::iter::from_fn(|| stack.next_end(ends, &()))
        .take(S * C + 1)
        .collect()
}

fn send_wide<B: core::fmt::Debug>(
    stack: &mut Wide<B>,
    socket: &crate::SocketId<B>,
    data: &[u8],
) -> CommandId<B> {
    let block = filled(stack.pool(), data);
    stack.send(at(1), socket, peer(), block).unwrap()
}

fn transmit_next<B>(stack: &mut Wide<B>) {
    let demand = stack.poll_demand(at(1)).unwrap();
    stack
        .transmit(at(1), demand.grant(), unproduced, |_| true, &())
        .unwrap();
}

/// The command place of `work`, of a socket with three at the most; none of a close.
fn nth(work: WorkId) -> Option<usize> {
    work.place::<3>().map(Index::get)
}

#[test]
fn each_end_is_told_once_in_the_order_it_came() {
    wide(|stack| {
        let socket = stack.open(5000, best_effort()).unwrap();
        let ends = socket.ends();
        let first = send_wide(stack, &socket, b"one");
        let second = send_wide(stack, &socket, b"two");
        let third = send_wide(stack, &socket, b"three");
        assert!(told(stack, &ends).is_empty(), "running work is not told");
        // Three commands at once take the first three places.
        assert_eq!(
            [first.work(), second.work(), third.work()].map(nth),
            [Some(0), Some(1), Some(2)]
        );
        transmit_next(stack);
        assert_eq!(told(stack, &ends), [first.work()]);
        transmit_next(stack);
        transmit_next(stack);
        assert_eq!(told(stack, &ends), [second.work(), third.work()]);
        assert!(told(stack, &ends).is_empty(), "told once");
        // A told end is no right: the result waits for its command.
        for command in [first, second, third] {
            assert_eq!(finished(stack.take_result(command)), Outcome::Accepted);
        }
        assert!(told(stack, &ends).is_empty());
    });
}

#[test]
fn an_end_met_again_is_not_told_again() {
    wide(|stack| {
        let socket = stack.open(5000, best_effort()).unwrap();
        let ends = socket.ends();
        let command = send_wide(stack, &socket, b"evicted");
        let stale = stack.poll_demand(at(1)).unwrap().grant();
        let queued = stack.queued().next().unwrap();
        assert_eq!(
            stack.evict(queued, Eviction::MemoryPressure),
            Evicted::TakenBack
        );
        // Its grant and its socket's close meet an end already.
        assert_eq!(
            stack.transmit(at(1), stale, unproduced, |_| true, &()),
            Err(Unsent::Stale)
        );
        assert!(stack.queued().next().is_none());
        let close = stack.close(socket).unwrap();
        assert_eq!(told(stack, &ends), [command.work(), close.work()]);
        assert_eq!(
            finished(stack.take_result(command)),
            Outcome::Evicted(Eviction::MemoryPressure)
        );
        assert_eq!(finished(stack.take_result(close)), Outcome::SocketClosed);
    });
}

#[test]
fn a_result_read_before_its_end_is_told_is_never_told() {
    wide(|stack| {
        let socket = stack.open(5000, best_effort()).unwrap();
        let ends = socket.ends();
        let read = send_wide(stack, &socket, b"read");
        transmit_next(stack);
        let place = nth(read.work());
        assert_eq!(finished(stack.take_result(read)), Outcome::Accepted);
        let unobserved = send_wide(stack, &socket, b"unobserved");
        transmit_next(stack);
        stack.drop_observer(unobserved);
        assert!(told(stack, &ends).is_empty());
        // The place serves again, under another generation.
        let next = send_wide(stack, &socket, b"next");
        assert_eq!(nth(next.work()), place, "the first place freed");
        transmit_next(stack);
        assert_eq!(told(stack, &ends), [next.work()]);
        assert_eq!(finished(stack.take_result(next)), Outcome::Accepted);
    });
}

#[test]
fn a_told_end_names_its_generation_and_an_old_right_finds_nothing() {
    wide(|stack| {
        let socket = stack.open(5000, best_effort()).unwrap();
        let ends = socket.ends();
        let old = send_wide(stack, &socket, b"old");
        transmit_next(stack);
        assert_eq!(told(stack, &ends), [old.work()]);
        let old_work = old.work();
        assert_eq!(finished(stack.take_result(old)), Outcome::Accepted);
        let new = send_wide(stack, &socket, b"new");
        transmit_next(stack);
        let [end] = told(stack, &ends)[..] else {
            panic!("one end");
        };
        assert_eq!(nth(end), nth(old_work));
        assert_ne!(end, old_work, "another generation");
        assert_eq!(end, new.work());
    });
}

#[test]
fn the_ends_of_a_closed_socket_tell_nothing_of_the_next_in_its_place() {
    small!(|stack| {
        let first = stack.open(5000, best_effort()).unwrap();
        let old = first.ends();
        let close = stack.close(first).unwrap();
        assert_eq!(
            finite(core::iter::from_fn(|| stack.next_end(&old, &()))).count(),
            1
        );
        assert_eq!(finished(stack.take_result(close)), Outcome::SocketClosed);
        let second = stack.open(5001, best_effort()).unwrap();
        let block = stack.pool().take().unwrap();
        let broadcast = Remote {
            address: Ipv4Address::new([192, 0, 2, 255]),
            port: 7,
        };
        let command = stack.send(at(0), &second, broadcast, block).unwrap();
        let demand = stack.poll_demand(at(0)).unwrap();
        stack
            .transmit(at(0), demand.grant(), unproduced, |_| true, &())
            .unwrap();
        assert_eq!(stack.next_end(&old, &()), None, "another socket's end");
        assert_eq!(stack.next_end(&second.ends(), &()), Some(command.work()));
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
        assert_eq!(nth(third.work()), Some(0));
        let order: Vec<_> = finite(stack.demands(at(1), &()))
            .map(|demand| demand.ready().length)
            .collect();
        assert_eq!(order, [14 + 20 + 8 + 6, 14 + 20 + 8 + 5]);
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
        let commands: Vec<_> = (0..4_u8).map(|n| send_wide(stack, &socket, &[n])).collect();
        let close = stack.close(socket).unwrap();
        let mut expected: Vec<_> = commands.iter().map(CommandId::work).collect();
        expected.push(close.work());
        assert_eq!(told(stack, &ends), expected);
        for command in commands {
            assert_eq!(finished(stack.take_result(command)), Outcome::Closed);
        }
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

/// A close's result read before its end was told frees its place: no end of
/// it is told after.
#[test]
fn a_close_read_before_its_end_is_told_is_told_no_more() {
    wide(|stack| {
        let socket = stack.open(5000, best_effort()).unwrap();
        let ends = socket.ends();
        let close = stack.close(socket).unwrap();
        assert_eq!(finished(stack.take_result(close)), Outcome::SocketClosed);
        assert!(told(stack, &ends).is_empty());
    });
}
