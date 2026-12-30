extern crate std;

use super::*;
use core::pin::pin;
use core::task::{Context, Poll, Waker};
use oer_portable_memory_placement::{Own, Place, Program, Right, Rights, own_series};
use static_assertions::assert_not_impl_any;
use std::vec;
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

fn indices<G, const DEPTH: usize>(tickets: &[Ticket<G, DEPTH>]) -> Vec<usize> {
    tickets.iter().map(|ticket| ticket.index().get()).collect()
}

/// The fill to `DEPTH`, the sender first: every ticket goes down with its
/// value, then the receiver takes them all back, in order.
#[test]
fn the_queue_fills_to_its_depth_by_the_tickets_and_gives_them_back_in_order() {
    let mut place = Circulation::<u16, (), 4>::new();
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
        assert!(!receive.is_empty());
        let mut back = Vec::new();
        while let Some((ticket, value)) = receive.receive() {
            assert_eq!(usize::from(value - 100), ticket.index().get());
            back.push(ticket);
        }
        assert_eq!(indices(&back), [0, 1, 2, 3]);
        assert!(receive.is_empty() && take.is_empty());
        let tickets: [Ticket<_, 4>; 4] = back.try_into().unwrap();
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
    let mut place = Circulation::<u32, (), 3>::new();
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

/// A raise and a take give back the same tickets, each with its end and in the
/// order they were raised, and nothing else.
#[test]
fn each_ticket_comes_up_with_its_end_in_the_order_they_were_raised() {
    let mut place = Circulation::<(), char, 5>::new();
    run(generation(async |grant| {
        let Circulating {
            send,
            receive,
            mut raise,
            mut take,
            tickets,
        } = place.split(grant);
        let [zero, one, two, three, four] = tickets;
        raise.raise(three, 'c');
        raise.raise(one, 'a');
        let first: Vec<_> = core::iter::from_fn(|| take.take()).collect();
        assert!(take.take().is_none());
        raise.raise(four, 'd');
        raise.raise(zero, 'z');
        let second: Vec<_> = core::iter::from_fn(|| take.take()).collect();
        let (first, ends): (Vec<_>, Vec<_>) = first.into_iter().unzip();
        assert_eq!((indices(&first), ends), (vec![3, 1], vec!['c', 'a']));
        let (second, ends): (Vec<_>, Vec<_>) = second.into_iter().unzip();
        assert_eq!((indices(&second), ends), (vec![4, 0], vec!['d', 'z']));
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
/// in the queue up: the next split drops them, and its tickets count from
/// empty.
#[test]
fn a_split_after_a_circulation_without_its_reunion_starts_empty() {
    let mut place = Circulation::<u8, u8, 2>::new();
    run(generation(async |grant| {
        let Circulating {
            mut send,
            mut raise,
            tickets,
            ..
        } = place.split(grant);
        let [first, second] = tickets;
        send.send(first, 7);
        raise.raise(second, 9);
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
        assert!(take.take().is_none());
        for ticket in tickets {
            send.send(ticket, 1);
        }
        assert_eq!(core::iter::from_fn(|| receive.receive()).count(), 2);
    }));
}

/// The two ends of the down queue on two threads: the tickets go round
/// between them by the two queues, and every value arrives once,
/// in order.
#[test]
fn tickets_go_round_between_two_threads() {
    /// How many times a thread looks before the test fails.
    const LOOKS: usize = 10_000_000;
    let mut place = Circulation::<u32, u32, 4>::new();
    run(generation(async |grant| {
        let Circulating {
            mut send,
            mut receive,
            mut raise,
            mut take,
            tickets,
        } = place.split(grant);
        std::thread::scope(|scope| {
            scope.spawn(move || {
                let mut free: Vec<_> = tickets.into_iter().collect();
                let mut ended = 0;
                for value in 0..256_u32 {
                    let mut looks = 0;
                    while free.is_empty() {
                        while let Some((ticket, end)) = take.take() {
                            assert_eq!(end, ended, "each end once, in order");
                            ended += 1;
                            free.push(ticket);
                        }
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
                    raise.raise(ticket, value);
                }
            });
        });
    }));
}

/// A program's lane: its place is a static, its brand a right, and the lower ends go to a
/// thread of their own, which outlives every scope, as a level's task does.
#[test]
fn the_ends_of_a_static_place_go_to_a_thread_by_a_right_of_the_program() {
    own_series! { Lanes; }
    type Lies = Own<Lanes>;
    static PLACE: Place<Lies, Circulation<u8, u8, 2>> = Place::new(Circulation::new());

    let (lies, rights) = Rights::<Lies>::of_one_test().next();
    let (brand, _rest) = rights.next();
    let Circulating {
        mut send,
        mut receive,
        mut raise,
        mut take,
        tickets,
    } = PLACE.take(lies).split(Grant::of(brand));
    for (value, ticket) in (1..).zip(tickets) {
        send.send(ticket, value);
    }
    let receive = std::thread::spawn(move || {
        while let Some((ticket, value)) = receive.receive() {
            raise.raise(ticket, value * 10);
        }
        receive
    })
    .join()
    .unwrap();
    let (tickets, ends): (Vec<_>, Vec<_>) = core::iter::from_fn(|| take.take()).unzip();
    assert_eq!(ends, [10, 20]);
    let _whole = Circulation::reunite(
        Ends {
            send,
            receive,
            take,
        },
        tickets.try_into().unwrap(),
    );
}

// A second grant would mint a brand's tickets twice.
assert_not_impl_any!(Grant<Right<Program>>: Clone, Copy, Default);
assert_not_impl_any!(Grant<Scope<'static>>: Clone, Copy, Default);

// The queue writes a ticket's cell without a look at the consumer's cursor: a
// second ticket of one index would write over a value that was not read.
assert_not_impl_any!(Ticket<Scope<'static>, 2>: Clone, Copy, Default);
