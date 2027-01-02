//! Model checks of the forms' orders between two threads that share nothing else, as two harts
//! do: every schedule of at most [`PREEMPTIONS`], each load free to answer any value the
//! orders let it.
//!
//! What a value stands for is a word beside the place that its sender writes in no order of its
//! own: its receiver sees it only where the place orders the two. A slot of a queue is the
//! checker's cell, which fails on two accesses that nothing orders.

use core::{
    future::poll_fn,
    pin::pin,
    sync::atomic::Ordering::Relaxed,
    task::{Context, Poll, Waker},
};
use std::boxed::Box;

use loom::{sync::Arc, sync::atomic::AtomicUsize, thread};

use oer_portable_time_values::DomainInstant;

use crate::{
    AffineSpscQueue, Answer, Came, Latch, LatchSet, Lending, Lent, LossyQueue, QueueNotify,
    WakingLatch, WakingSpscQueue, WakingSpscSender, Wish,
    exchange::{Answering, Asking, Exchange, LetGo},
};

const PREEMPTIONS: usize = 3;

fn check(run: impl Fn() + Send + Sync + 'static) {
    let mut model = loom::model::Builder::new();
    model.preemption_bound = Some(PREEMPTIONS);
    model.check(run);
}

/// A place for the length of a schedule: the two threads outlive their spawner's borrow.
fn placed<T>(place: T) -> &'static mut T {
    Box::leak(Box::new(place))
}

/// `future` to its end. A lost wake leaves its thread asleep, which the checker reports.
fn run<T>(future: impl Future<Output = T>) -> T {
    let mut future = pin!(future);
    loom::future::block_on(poll_fn(|cx| {
        let polled = future.as_mut().poll(cx);
        if polled.is_pending() {
            // A registration in the middle of the other's wake wakes its own task: this
            // thread lets that one go on, as a hart does by itself.
            thread::yield_now();
        }
        polled
    }))
}

/// Leave a waker of nobody's where `wait` registers. The checker counts its own wakers, and one
/// that stays in a leaked place is a leak.
fn leave_none(wait: impl Future) {
    assert!(leave(wait).is_pending());
}

/// The same, of a wait that may be over.
fn leave<T>(wait: impl Future<Output = T>) -> Poll<T> {
    pin!(wait).poll(&mut Context::from_waker(Waker::noop()))
}

/// What both threads look at beside the place.
fn beside() -> (Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let word = Arc::new(AtomicUsize::new(0));
    (Arc::clone(&word), word)
}

/// Every value comes once, in its order, with what its sender did before it, and a cell is
/// written again only once it was read.
#[test]
fn a_ring_orders_its_cells_both_ways() {
    check(|| {
        let queue = placed(AffineSpscQueue::<usize, 2>::new());
        let (sender, receiver) = queue.split();
        for warm in 0..2 {
            sender.try_send(warm).unwrap();
            receiver.try_receive().unwrap();
        }
        let (written, read) = beside();
        thread::spawn(move || {
            for value in 1..=3 {
                written.store(value, Relaxed);
                while sender.try_send(value).is_err() {
                    thread::yield_now();
                }
            }
        });
        for value in 1..=3 {
            let received = loop {
                match receiver.try_receive() {
                    Ok(received) => break received,
                    Err(_) => thread::yield_now(),
                }
            };
            assert_eq!(received, value);
            assert!(read.load(Relaxed) >= value);
        }
        assert!(receiver.is_empty());
    });
}

/// What is next is read where it lies, and its cell is not written before it is let go: a sender that finds the
/// cell free finds it read to the end.
#[test]
fn a_cell_that_is_read_where_it_lies_is_written_only_behind_that() {
    check(|| {
        let queue = placed(WakingSpscQueue::<usize, 1>::new());
        let (mut sender, mut receiver) = queue.split();
        run(sender.ready()).send(0);
        run(receiver.ready());
        receiver.next_held().unwrap().let_go();
        receiver.tell_room();
        let (written, read) = beside();
        let other = thread::spawn(move || {
            for value in 1..=2 {
                written.store(value, Relaxed);
                run(sender.ready()).send(value);
            }
            sender
        });
        run(async {
            for value in 1..=2 {
                receiver.ready().await;
                let next = receiver.next_held().unwrap();
                assert!(read.load(Relaxed) >= value);
                next.look(|lies| assert_eq!(*lies, value));
                thread::yield_now();
                next.look(|lies| assert_eq!(*lies, value));
                if value == 1 {
                    next.let_go();
                } else {
                    assert_eq!(next.take(), value);
                }
                receiver.tell_room();
            }
        });
        let mut sender = other.join().unwrap();
        leave_none(receiver.ready());
        sender.try_send(3).unwrap();
        leave_none(sender.ready());
    });
}

/// Neither end sleeps on: the sender that found no cell and the receiver that found no value.
#[test]
fn no_wait_of_a_queue_is_forgotten() {
    check(|| {
        let queue = placed(WakingSpscQueue::<usize, 1>::new());
        let (mut sender, mut receiver) = queue.split();
        run(sender.ready()).send(0);
        run(receiver.ready());
        assert_eq!(receiver.try_receive(), Some(0));
        let other = thread::spawn(move || {
            // It says that it waits only for the second: its cell may come free before.
            sender.try_send(1).unwrap();
            run(sender.ready()).send(2);
            sender
        });
        run(async {
            for value in 1..=2 {
                receiver.ready().await;
                assert_eq!(receiver.try_receive(), Some(value));
            }
        });
        let mut sender = other.join().unwrap();
        leave_none(receiver.ready());
        sender.try_send(3).unwrap();
        leave_none(sender.ready());
    });
}

/// A receiver that asked for a value hears of the next one that is sent to who asked, and does not sleep on.
#[test]
fn no_ask_for_a_value_is_forgotten() {
    check(|| {
        let queue = placed(WakingSpscQueue::<usize, 2>::new());
        let (mut sender, receiver) = queue.split();
        let sent = |sender: &mut WakingSpscSender<'static, usize, 2>, value| {
            let mut burst = sender.to_asker();
            burst.try_reserve().unwrap().send(value);
        };
        for warm in 3..=4 {
            sent(&mut sender, warm);
            run(poll_fn(|cx| receiver.poll_asked(cx)));
            assert_eq!(receiver.try_receive(), Some(warm));
        }
        let other = thread::spawn(move || {
            for value in 1..=2 {
                sent(&mut sender, value);
            }
            sender
        });
        for value in 1..=2 {
            run(poll_fn(|cx| receiver.poll_asked(cx)));
            assert_eq!(receiver.try_receive(), Some(value));
        }
        let mut sender = other.join().unwrap();
        leave_none(poll_fn(|cx| receiver.poll_asked(cx)));
        sent(&mut sender, 3);
    });
}

/// The same where two values are one burst, told of once behind the second: an ask that falls between the two
/// is answered.
#[test]
fn no_ask_within_a_burst_is_forgotten() {
    check(|| {
        let queue = placed(WakingSpscQueue::<usize, 2>::new());
        let (mut sender, receiver) = queue.split();
        let burst = |sender: &mut WakingSpscSender<'static, usize, 2>, values: [usize; 2]| {
            let mut burst = sender.to_asker();
            for value in values {
                burst.try_reserve().unwrap().send(value);
            }
        };
        let taken = |receiver: &crate::WakingSpscReceiver<'static, usize, 2>, value| {
            run(poll_fn(|cx| receiver.poll_asked(cx)));
            assert_eq!(receiver.try_receive(), Some(value));
        };
        burst(&mut sender, [1, 2]);
        taken(&receiver, 1);
        taken(&receiver, 2);
        let other = thread::spawn(move || {
            burst(&mut sender, [3, 4]);
            sender
        });
        taken(&receiver, 3);
        taken(&receiver, 4);
        let mut sender = other.join().unwrap();
        leave_none(poll_fn(|cx| receiver.poll_asked(cx)));
        burst(&mut sender, [5, 6]);
    });
}

/// The same where the receiver takes a burst and tells of the room once, behind it.
#[test]
fn no_wait_for_a_burst_s_room_is_forgotten() {
    check(|| {
        let queue = placed(WakingSpscQueue::<usize, 1>::new());
        let (mut sender, mut receiver) = queue.split();
        run(sender.ready()).send(0);
        run(receiver.ready());
        assert_eq!(receiver.next_held().map(|next| next.take()), Some(0));
        receiver.tell_room();
        let other = thread::spawn(move || {
            sender.try_send(1).unwrap();
            run(sender.ready()).send(2);
            sender
        });
        run(async {
            for value in 1..=2 {
                receiver.ready().await;
                assert_eq!(receiver.next_held().map(|next| next.take()), Some(value));
                receiver.tell_room();
            }
        });
        let mut sender = other.join().unwrap();
        leave_none(receiver.ready());
        sender.try_send(3).unwrap();
        leave_none(sender.ready());
    });
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Bits(u32);

impl LatchSet for Bits {
    fn word(self) -> u32 {
        self.0
    }
    fn of_word(word: u32) -> Self {
        Self(word)
    }
}

/// No raise is lost or taken twice, and each comes with what its raiser did before it.
#[test]
fn a_latch_gives_each_raise_once() {
    check(|| {
        let latch = placed(Latch::<Bits>::new());
        let (raiser, mut taker) = latch.split();
        assert_eq!(taker.take(), Bits(0));
        let (written, read) = beside();
        thread::spawn(move || {
            for bit in [1, 2] {
                written.store(bit, Relaxed);
                raiser.raise(Bits(1 << bit));
            }
        });
        let mut taken = 0;
        while taken != 0b110 {
            let Bits(now) = taker.take();
            assert_eq!(taken & now, 0);
            if now == 0 {
                thread::yield_now();
            } else {
                assert!(read.load(Relaxed) >= now.ilog2() as usize);
            }
            taken |= now;
        }
    });
}

/// A notify of one word with no order of its own, as a handler's of an executor's task: whether somebody waits, and whether
/// they were told.
struct Word {
    waits: AtomicUsize,
    told: AtomicUsize,
}

impl QueueNotify for Word {
    fn register(&self, _: &mut Context<'_>) {
        self.waits.store(1, Relaxed);
    }
    fn notify(&self) {
        if self.waits.load(Relaxed) == 1 {
            self.told.store(1, Relaxed);
        }
    }
}

/// Of a wait and a raise at once, either the wait takes the fact or the raise finds who waits.
#[test]
fn a_waking_latch_loses_no_raise() {
    check(|| {
        let word = placed(Word {
            waits: AtomicUsize::new(0),
            told: AtomicUsize::new(0),
        });
        let latch = placed(WakingLatch::<Bits, &Word>::of(&*word));
        let (raiser, mut taker) = latch.split();
        let raises = thread::spawn(move || raiser.raise(Bits(1)));
        let polled = taker.poll_taken(&mut Context::from_waker(Waker::noop()));
        raises.join().expect("the raise ends");
        match polled {
            Poll::Ready(taken) => assert_eq!(taken, Bits(1)),
            Poll::Pending => {
                assert_eq!(
                    word.told.load(Relaxed),
                    1,
                    "nobody took it and nobody was told"
                );
                assert_eq!(taker.take(), Bits(1));
            }
        }
    });
}

/// The exchange after a question and its answer, from the first thread: its places are made.
fn used<'a>(
    asking: Asking<'a, usize, usize>,
    answering: &mut Answering<'a, usize, usize>,
) -> Asking<'a, usize, usize> {
    let asked = asking.ask(0);
    run(answering.next()).answer(|question| (question, ()));
    run(asked.answered()).1
}

/// Neither end of an exchange sleeps on, and its two cells, written without a look, are never
/// written while they are read.
#[test]
fn an_exchange_wakes_both_its_ends() {
    check(|| {
        let exchange = placed(Exchange::<usize, usize>::new());
        let (mut asking, mut answering) = exchange.split();
        asking = used(asking, &mut answering);
        let other = thread::spawn(move || {
            run(async {
                for _ in 0..2 {
                    let reply = answering.next().await;
                    reply.answer(|question| (question + 10, ()));
                }
            });
            answering
        });
        let asking = run(async {
            for question in 1..=2 {
                let (answer, back) = asking.ask(question).answered().await;
                assert_eq!(answer, Ok(question + 10));
                asking = back;
            }
            asking
        });
        // The end lives still, so that the last question waits.
        let mut answering = other.join().unwrap();
        leave_none(answering.next());
        leave_none(asking.ask(3).answered());
    });
}

/// A question whose reply is let go comes back once, whole, and the next one is answered: the place is
/// not reached by both sides at once.
#[test]
fn a_question_that_is_let_go_comes_back() {
    check(|| {
        let exchange = placed(Exchange::<usize, usize>::new());
        let (asking, mut answering) = exchange.split();
        let asking = used(asking, &mut answering);
        let other = thread::spawn(move || {
            run(async {
                drop(answering.next().await);
                let reply = answering.next().await;
                reply.answer(|question| (question + 10, ()));
            });
            answering
        });
        let asking = run(async {
            let (came, asking) = asking.ask(1).answered().await;
            assert_eq!(came, Err(LetGo(1)));
            let (came, asking) = asking.ask(2).answered().await;
            assert_eq!(came, Ok(12));
            asking
        });
        // The end lives still, so that the last question waits.
        let mut answering = other.join().unwrap();
        leave_none(answering.next());
        leave_none(asking.ask(3).answered());
    });
}

/// An end that goes at any moment leaves no question without an answer or its return.
#[test]
fn an_end_that_goes_gives_the_questions_back() {
    check(|| {
        let exchange = placed(Exchange::<usize, usize>::new());
        let (asking, mut answering) = exchange.split();
        let asking = used(asking, &mut answering);
        leave_none(answering.next());
        let other = thread::spawn(move || {
            if let Some(reply) = answering.try_next() {
                reply.answer(|question| (question + 10, ()));
            }
        });
        let asking = run(async {
            let (came, asking) = asking.ask(1).answered().await;
            assert!(matches!(came, Ok(11) | Err(LetGo(1))));
            let (came, asking) = asking.ask(2).answered().await;
            assert_eq!(came, Err(LetGo(2)));
            asking
        });
        other.join().unwrap();
        let after = leave(asking.ask(3).answered());
        assert!(matches!(after, Poll::Ready((Err(LetGo(3)), _))));
    });
}

#[derive(Clone, Copy)]
struct Any;

impl Wish for Any {
    fn word(self) -> u32 {
        0
    }
    fn of_word(_: u32) -> Self {
        Self
    }
}

/// Every value comes in its order or is told as lost in its place, and the wait for the last of
/// them ends.
#[test]
fn a_lossy_queue_tells_each_value_or_its_loss() {
    check(|| {
        let queue = placed(LossyQueue::<u32, Any, 1>::new(Any));
        let (mut sender, mut receiver) = queue.split();
        // Each word once from this thread.
        leave_none(receiver.ready());
        for value in 0..2 {
            let _ = sender.send(|| value);
        }
        while receiver.take().is_some() {}
        let other = thread::spawn(move || {
            for value in 0..3 {
                let _ = sender.send(|| value);
            }
            sender
        });
        run(async {
            let mut next = 0;
            while next < 3 {
                receiver.ready().await;
                match receiver.take() {
                    Some(Came::Value { lost, value }) => {
                        assert_eq!(value, next + lost);
                        next = value + 1;
                    }
                    Some(Came::Lost(lost)) => next += lost.get(),
                    None => panic!("ready, and nothing was there"),
                }
            }
            assert_eq!(next, 3);
        });
        let mut sender = other.join().unwrap();
        assert!(receiver.take().is_none());
        leave_none(receiver.ready());
        let _ = sender.send(|| 3);
    });
}

/// A value goes down with its way home, is written there and comes home, while the lender looks for
/// one: it never sees the cell half written, and what the other side wrote comes with it.
#[test]
fn a_lent_value_comes_home_whole() {
    check(|| {
        let lending = placed(Lending::<usize, 1>::new());
        let (mut lender, _) = lending.of([1]);
        let beside = Arc::new(AtomicUsize::new(0));
        let (down, lies) = placed(AffineSpscQueue::<Lent<'static, usize>, 1>::new()).split();
        assert!(down.try_send(lender.lend().expect("at home")).is_ok());
        let theirs = beside.clone();
        let other = thread::spawn(move || {
            let mut lent = lies.try_receive().expect("sent before the thread began");
            theirs.store(2, Relaxed);
            *lent = 2;
            lent.give_back();
        });
        if let Some(home) = lender.lend() {
            assert_eq!((*home, beside.load(Relaxed)), (2, 2));
            home.give_back();
        }
        other.join().unwrap();
        assert_eq!(lender.at_home(), 1);
    });
}

/// A value is handed in by another context while a third end looks for it, which gives it back while
/// the lender looks, and again: neither cell is seen half written, and what was written there comes
/// with it.
#[test]
fn a_value_handed_in_goes_home_by_its_taker() {
    check(|| {
        let lending = placed(Lending::<usize, 1>::new());
        let (mut lender, mut handed_in) = lending.of([1]);
        // Its words are used first by this thread.
        assert!(handed_in.take().is_none());
        let out = lender.lend().expect("at home");
        let other = thread::spawn(move || {
            let mut lent = out;
            *lent = 2;
            lent.hand_in();
            lender
        });
        let taken = handed_in.take().inspect(|lent| assert_eq!(**lent, 2));
        let mut lender = other.join().unwrap();
        taken
            .or_else(|| handed_in.take())
            .expect("it was handed in")
            .give_back();
        let again = lender.lend().expect("at home");
        assert_eq!(*again, 2);
        again.hand_in();
        assert!(handed_in.take().is_some_and(|lent| *lent == 2));
    });
}

/// What one of two sides may touch at a time: the checker fails on two accesses that nothing orders.
type Alone = Arc<loom::cell::UnsafeCell<usize>>;

fn touches(alone: &Alone) {
    // What is written is nobody's; that it is written is.
    alone.with_mut(|_| ());
}

/// A rest of the rester's turns: it touches the cell, says that it rests, and looks at the word until the rest is over, with work that
/// comes to it after `quiet` looks at the most.
fn rested(rester: &mut crate::Rester<'static, Turn>, alone: &Alone, turn: u64, quiet: usize) {
    touches(alone);
    let rests = rester.rest(Some(DomainInstant::from_micros(turn)));
    for _ in 0..quiet {
        match rests.wish() {
            crate::RestWish::None => thread::yield_now(),
            crate::RestWish::Still => {
                rests.hold(thread::yield_now);
                touches(alone);
                return;
            }
            crate::RestWish::TakenBack => break,
        }
    }
    drop(rests);
    touches(alone);
}

/// A domain of the model's instants.
enum Turn {}

/// The holder's: it asks, looks for the answer `looks` times, and takes its question back. Whether it held.
fn held(holder: &mut crate::Holder<'static, Turn>, alone: &Alone, looks: usize) -> bool {
    let Some(mut question) = holder.ask() else {
        return false;
    };
    for _ in 0..looks {
        match question.answer() {
            Answer::Held(held) => return still(held, alone),
            Answer::No => return false,
            Answer::Waits(waits) => question = waits,
        }
        thread::yield_now();
    }
    question.take_back().is_some_and(|held| still(held, alone))
}

fn still(held: crate::Held<'_, Turn>, alone: &Alone) -> bool {
    touches(alone);
    let until = held.until().expect("each rest has its end").as_micros();
    assert!((1..=2).contains(&until));
    drop(held);
    true
}

/// Over two rests and two questions, with a holder that waits for its answer and one that takes its question back at once: a side is held only
/// while it touches nothing, both sides come to their end, so none stays held that nobody knows of, and each answer of the
/// model is met: held, and not held.
#[test]
fn a_side_that_is_held_is_still_and_is_let_go() {
    static HELD: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    static NOT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    for (quiet, looks) in [(1, 0), (2, 0), (1, 1), (2, 2)] {
        for met in [&HELD, &NOT] {
            met.store(0, Relaxed);
        }
        check(move || {
            let place = placed(crate::Standstill::<Turn>::new());
            let (mut rester, mut holder) = place.split();
            // Each word once from this thread.
            assert!(holder.ask().is_none());
            drop(rester.rest(None));
            let alone: Alone = Arc::new(loom::cell::UnsafeCell::new(0));
            let theirs = alone.clone();
            let other = thread::spawn(move || {
                for turn in 1..=2 {
                    rested(&mut rester, &theirs, turn, quiet);
                }
            });
            for _ in 0..2 {
                let met = if held(&mut holder, &alone, looks) {
                    &HELD
                } else {
                    &NOT
                };
                met.fetch_add(1, Relaxed);
                thread::yield_now();
            }
            other.join().unwrap();
        });
        assert!(HELD.load(Relaxed) > 0, "held never, {quiet} {looks}");
        assert!(NOT.load(Relaxed) > 0, "held always, {quiet} {looks}");
    }
}
