extern crate std;

use super::*;
use core::pin::pin;
use core::task::{Context, Poll, Waker};
use static_assertions::assert_not_impl_any;
use std::vec::Vec;

/// Run a scope's body, which awaits nothing but its own work, to its end.
fn run<R>(future: impl Future<Output = R>) -> R {
    let mut future = pin!(future);
    match future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
    {
        Poll::Ready(value) => value,
        Poll::Pending => panic!("a scope over the circulation alone does not wait"),
    }
}

fn indices<const DEPTH: usize>(tickets: &[Ticket<'_, DEPTH>]) -> Vec<usize> {
    tickets.iter().map(|ticket| ticket.index().get()).collect()
}

/// The fill to `DEPTH`, the sender first: every ticket goes down with its
/// value, then the receiver takes them all back, in order.
#[test]
fn the_queue_fills_to_its_depth_by_the_tickets_and_gives_them_back_in_order() {
    let mut place = Circulation::<u16, 4>::new();
    run(generation(async |grant| {
        let Circulating {
            mut send,
            mut receive,
            raise: _,
            take,
            tickets,
        } = place.split(grant);
        for ticket in tickets {
            let value = 100 + u16::try_from(ticket.index().get()).unwrap();
            send.send(ticket, value);
        }
        let mut back = Vec::new();
        while let Some((ticket, value)) = receive.receive() {
            assert_eq!(usize::from(value - 100), ticket.index().get());
            back.push(ticket);
        }
        assert_eq!(indices(&back), [0, 1, 2, 3]);
        let tickets: [Ticket<'_, 4>; 4] = back.try_into().unwrap();
        let _whole = Circulation::reunite(
            Ends {
                send,
                receive,
                take,
            },
            tickets,
        );
    }));
}

/// The fill to `DEPTH`, the receiver first: it finds nothing, then every
/// ticket goes down; across many rounds the cursors wrap and a cell is
/// written only after its read.
#[test]
fn the_receiver_waits_first_and_the_cells_are_reused_round_after_round() {
    let mut place = Circulation::<u32, 3>::new();
    run(generation(async |grant| {
        let Circulating {
            mut send,
            mut receive,
            raise: _,
            take,
            mut tickets,
        } = place.split(grant);
        for round in 0..10_u32 {
            assert!(receive.receive().is_none());
            for (slot, ticket) in tickets.into_iter().enumerate() {
                send.send(ticket, round * 10 + u32::try_from(slot).unwrap());
            }
            let mut back = Vec::new();
            for slot in 0..3_u32 {
                let (ticket, value) = receive.receive().unwrap();
                assert_eq!(value, round * 10 + slot);
                back.push(ticket);
            }
            assert!(receive.receive().is_none());
            tickets = back.try_into().unwrap();
        }
        let _whole = Circulation::reunite(
            Ends {
                send,
                receive,
                take,
            },
            tickets,
        );
    }));
}

/// A raise and a take give back the same tickets: those raised, by their
/// index, and nothing else; a take after a take holds nothing.
#[test]
fn a_raise_and_a_take_give_back_the_tickets_raised() {
    let mut place = Circulation::<(), 5>::new();
    run(generation(async |grant| {
        let Circulating {
            send,
            receive,
            raise,
            mut take,
            tickets,
        } = place.split(grant);
        let [zero, one, two, three, four] = tickets;
        raise.raise(three);
        raise.raise(one);
        let first: Vec<_> = take.take().collect();
        assert_eq!(indices(&first), [1, 3]);
        assert_eq!(take.take().count(), 0);
        raise.raise(four);
        raise.raise(zero);
        let second: Vec<_> = take.take().collect();
        assert_eq!(indices(&second), [0, 4]);
        let mut all: Vec<_> = first.into_iter().chain(second).collect();
        all.push(two);
        all.sort_by_key(|ticket| ticket.index().get());
        let _whole = Circulation::reunite(
            Ends {
                send,
                receive,
                take,
            },
            all.try_into().unwrap(),
        );
    }));
}

/// A circulation whose ends were dropped with values in the queue and bits
/// in the latch: the next split drops them, and its tickets count from
/// empty.
#[test]
fn a_split_after_a_circulation_without_its_reunion_starts_empty() {
    let mut place = Circulation::<u8, 2>::new();
    run(generation(async |grant| {
        let Circulating {
            mut send,
            raise,
            tickets,
            ..
        } = place.split(grant);
        let [first, second] = tickets;
        send.send(first, 7);
        raise.raise(second);
    }));
    run(generation(async |grant| {
        let Circulating {
            mut send,
            mut receive,
            mut take,
            tickets,
            ..
        } = place.split(grant);
        assert!(receive.receive().is_none());
        assert_eq!(take.take().count(), 0);
        for ticket in tickets {
            send.send(ticket, 1);
        }
        assert_eq!(core::iter::from_fn(|| receive.receive()).count(), 2);
    }));
}

/// The two ends of the down queue on two threads: the tickets go round
/// between them by the queue and the latch, and every value arrives once,
/// in order.
#[test]
fn tickets_go_round_between_two_threads() {
    /// How many times a thread looks before the test fails.
    const LOOKS: usize = 10_000_000;
    let mut place = Circulation::<u32, 4>::new();
    run(generation(async |grant| {
        let Circulating {
            mut send,
            mut receive,
            raise,
            mut take,
            tickets,
        } = place.split(grant);
        std::thread::scope(|scope| {
            scope.spawn(move || {
                let mut free: Vec<_> = tickets.into_iter().collect();
                for value in 0..256_u32 {
                    let mut looks = 0;
                    while free.is_empty() {
                        free.extend(take.take());
                        looks += 1;
                        assert!(looks < LOOKS, "no ticket came up for {value}");
                        std::thread::yield_now();
                    }
                    send.send(free.pop().unwrap(), value);
                }
            });
            scope.spawn(move || {
                for expected in 0..256_u32 {
                    let mut looks = 0;
                    let (ticket, value) = loop {
                        if let Some(received) = receive.receive() {
                            break received;
                        }
                        looks += 1;
                        assert!(looks < LOOKS, "{expected} never came down");
                        std::thread::yield_now();
                    };
                    assert_eq!(value, expected);
                    raise.raise(ticket);
                }
            });
        });
    }));
}

// A second grant would mint a brand's tickets twice.
assert_not_impl_any!(Grant<'static>: Clone, Copy, Default);

// The queue writes a ticket's cell without a look at the consumer's cursor: a
// second ticket of one index would write over a value that was not read.
assert_not_impl_any!(Ticket<'static, 2>: Clone, Copy, Default);
