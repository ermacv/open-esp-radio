extern crate std;

use core::{
    future::Future,
    pin::{Pin, pin},
    sync::atomic::{AtomicUsize, Ordering},
    task::{Context, Poll, Waker},
};
use std::{sync::Arc, task::Wake};

use embassy_futures::select::{Either, select};
use oer_portable_time_contracts_clock::{Clock, TimeOverflow, Timer};
use oer_portable_time_values::{Duration, Instant};

use oer_portable_time_contracts_clock::CLOCK_EPOCH_OFFSET;

use super::{START, SkipClock, VirtualClock};

#[derive(Default)]
struct Wakes(AtomicUsize);

impl Wake for Wakes {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

/// The instant `micros` past a default clock's start.
fn at(micros: u64) -> Instant {
    START.checked_add(Duration::from_micros(micros)).unwrap()
}

fn poll<F: Future>(future: Pin<&mut F>, waker: &Waker) -> Poll<F::Output> {
    future.poll(&mut Context::from_waker(waker))
}

#[test]
fn time_stands_still_until_the_owner_advances_it() {
    let clock: VirtualClock = VirtualClock::starting_at(Instant::from_micros(5));
    assert_eq!(clock.now(), Instant::from_micros(5));
    assert_eq!(clock.now(), Instant::from_micros(5));
    assert_eq!(
        clock.advance(Duration::from_micros(10)),
        Ok(Instant::from_micros(15))
    );
    assert_eq!(clock.now(), Instant::from_micros(15));
}

#[test]
fn a_wait_ends_when_an_advance_reaches_its_deadline_and_wakes_its_task() {
    let clock: VirtualClock = VirtualClock::new();
    let wakes = Arc::new(Wakes::default());
    let waker = Waker::from(wakes.clone());
    let mut wait = pin!(clock.wait_for(Duration::from_millis(2)));
    assert_eq!(poll(wait.as_mut(), &waker), Poll::Pending);
    assert_eq!(clock.next_deadline(), Some(at(2_000)));

    clock.advance(Duration::from_millis(1)).unwrap();
    assert_eq!(wakes.0.load(Ordering::Relaxed), 1);
    assert_eq!(clock.next_deadline(), None);
    assert_eq!(poll(wait.as_mut(), &waker), Poll::Pending);

    clock.advance(Duration::from_millis(1)).unwrap();
    assert_eq!(wakes.0.load(Ordering::Relaxed), 2);
    assert_eq!(poll(wait.as_mut(), &waker), Poll::Ready(Ok(())));
}

#[test]
fn a_reached_deadline_completes_at_once() {
    let clock: VirtualClock = VirtualClock::starting_at(Instant::from_micros(100));
    let mut wait = pin!(clock.wait_until(Instant::from_micros(100)));
    assert_eq!(poll(wait.as_mut(), Waker::noop()), Poll::Ready(()));
}

#[test]
fn the_next_deadline_is_the_earliest_pending_one_and_time_jumps_to_it() {
    let clock: VirtualClock = VirtualClock::new();
    let mut late = pin!(clock.wait_until(at(900)));
    let mut early = pin!(clock.wait_until(at(300)));
    assert_eq!(poll(late.as_mut(), Waker::noop()), Poll::Pending);
    assert_eq!(poll(early.as_mut(), Waker::noop()), Poll::Pending);

    assert_eq!(clock.advance_to_next_deadline(), Some(at(300)));
    assert_eq!(poll(early.as_mut(), Waker::noop()), Poll::Ready(()));
    assert_eq!(poll(late.as_mut(), Waker::noop()), Poll::Pending);
    assert_eq!(clock.next_deadline(), Some(at(900)));
}

#[test]
fn the_clock_never_goes_back_and_refuses_to_overflow() {
    let clock: VirtualClock = VirtualClock::starting_at(Instant::from_micros(50));
    clock.advance_to(Instant::from_micros(10));
    assert_eq!(clock.now(), Instant::from_micros(50));
    assert_eq!(clock.advance_to_next_deadline(), None);

    let clock: VirtualClock = VirtualClock::starting_at(Instant::from_micros(u64::MAX));
    assert_eq!(clock.advance(Duration::from_micros(1)), Err(TimeOverflow));
    assert_eq!(clock.now(), Instant::from_micros(u64::MAX));
}

#[test]
fn clocks_keep_independent_times() {
    let first: VirtualClock = VirtualClock::new();
    let second: VirtualClock = VirtualClock::new();
    first.advance(Duration::from_secs(1)).unwrap();
    assert_eq!(first.now(), at(1_000_000));
    assert_eq!(second.now(), START);
}

#[test]
fn more_waiters_than_slots_are_all_woken() {
    let clock: VirtualClock<1> = VirtualClock::new();
    let first = Arc::new(Wakes::default());
    let second = Arc::new(Wakes::default());
    let (first_waker, second_waker) = (Waker::from(first.clone()), Waker::from(second.clone()));
    let mut a = pin!(clock.wait_until(at(10)));
    let mut b = pin!(clock.wait_until(at(10)));
    assert_eq!(poll(a.as_mut(), &first_waker), Poll::Pending);
    assert_eq!(poll(b.as_mut(), &second_waker), Poll::Pending);
    clock.advance(Duration::from_micros(10)).unwrap();
    assert_eq!(first.0.load(Ordering::Relaxed), 1);
    assert_eq!(second.0.load(Ordering::Relaxed), 1);
    assert_eq!(poll(a.as_mut(), &first_waker), Poll::Ready(()));
    assert_eq!(poll(b.as_mut(), &second_waker), Poll::Ready(()));
}

#[test]
fn a_skip_clock_wait_moves_time_to_its_deadline_and_never_back() {
    let clock = SkipClock::starting_at(Instant::from_micros(5));
    let waker = Waker::from(Arc::new(Wakes::default()));
    let wait = pin!(clock.wait_until(Instant::from_micros(20)));
    assert_eq!(clock.now(), Instant::from_micros(5));
    assert_eq!(poll(wait, &waker), Poll::Ready(()));
    assert_eq!(clock.now(), Instant::from_micros(20));

    let reached = pin!(clock.wait_until(Instant::from_micros(20)));
    assert_eq!(poll(reached, &waker), Poll::Ready(()));
    assert_eq!(clock.now(), Instant::from_micros(20));

    let past = pin!(clock.wait_until(Instant::from_micros(10)));
    assert_eq!(poll(past, &waker), Poll::Ready(()));
    assert_eq!(clock.now(), Instant::from_micros(20));

    clock.advance_to(Instant::from_micros(15));
    assert_eq!(clock.now(), Instant::from_micros(20));
    clock.advance_to(Instant::from_micros(30));
    assert_eq!(clock.now(), Instant::from_micros(30));
}

#[test]
fn an_unpolled_skip_clock_wait_has_no_effect_before_or_after_drop() {
    let clock = SkipClock::starting_at(Instant::from_micros(5));
    let wait = clock.wait_until(Instant::from_micros(20));
    assert_eq!(clock.now(), Instant::from_micros(5));
    drop(wait);
    assert_eq!(clock.now(), Instant::from_micros(5));

    let wait = clock.wait_for(Duration::from_micros(15));
    assert_eq!(clock.now(), Instant::from_micros(5));
    drop(wait);
    assert_eq!(clock.now(), Instant::from_micros(5));
}

#[test]
fn a_skip_clock_does_not_advance_for_an_unpolled_losing_select_branch() {
    let clock = SkipClock::starting_at(Instant::from_micros(5));
    {
        let selected = pin!(select(
            core::future::ready(()),
            clock.wait_until(Instant::from_micros(20)),
        ));
        assert!(matches!(
            poll(selected, Waker::noop()),
            Poll::Ready(Either::First(()))
        ));
    }
    assert_eq!(clock.now(), Instant::from_micros(5));
}

#[test]
fn a_skip_clock_wait_uses_the_current_time_when_polled() {
    let clock = SkipClock::starting_at(Instant::from_micros(5));
    let wait = pin!(clock.wait_until(Instant::from_micros(20)));
    clock.advance_to(Instant::from_micros(30));
    assert_eq!(poll(wait, Waker::noop()), Poll::Ready(()));
    assert_eq!(clock.now(), Instant::from_micros(30));
}

#[test]
fn an_overflowing_skip_clock_wait_fails_without_changing_time() {
    let clock = SkipClock::starting_at(Instant::from_micros(u64::MAX));
    let wait = pin!(clock.wait_for(Duration::from_micros(1)));
    assert_eq!(poll(wait, Waker::noop()), Poll::Ready(Err(TimeOverflow)));
    assert_eq!(clock.now(), Instant::from_micros(u64::MAX));
}

#[test]
fn the_default_clocks_start_at_the_epoch_offset() {
    let offset = Instant::EPOCH.checked_add(CLOCK_EPOCH_OFFSET).unwrap();
    assert_eq!(START, offset);
    let virtual_clock: VirtualClock = VirtualClock::new();
    assert_eq!(virtual_clock.now(), offset);
    let default_clock: VirtualClock = VirtualClock::default();
    assert_eq!(default_clock.now(), offset);
    assert_eq!(SkipClock::new().now(), offset);
    assert_eq!(SkipClock::default().now(), offset);
    // The low word has bit 31 set from the first read.
    assert_eq!(SkipClock::new().now().as_micros() as u32, 1 << 31);
}

#[test]
fn repolling_one_task_does_not_fill_the_waiter_capacity() {
    let clock = VirtualClock::<1>::new();
    let wakes = Arc::new(Wakes::default());
    let waker = Waker::from(wakes.clone());
    let mut wait = pin!(clock.wait_until(at(1)));
    for _ in 0..3 {
        assert_eq!(poll(wait.as_mut(), &waker), Poll::Pending);
    }
    assert_eq!(wakes.0.load(Ordering::Relaxed), 0);
    clock.advance_to(at(1));
    assert_eq!(wakes.0.load(Ordering::Relaxed), 1);
    assert_eq!(poll(wait.as_mut(), &waker), Poll::Ready(()));
}

#[test]
fn waking_can_reenter_the_clock_without_borrowing_or_losing_a_new_wait() {
    // Each test thread owns its fixture; no clock or callback is shared
    // between tests. Wake requires Send + Sync, so it reaches that thread's
    // local clock rather than carrying a non-Sync clock in its Arc.
    std::thread_local! {
        static CLOCK: VirtualClock<1> = const { VirtualClock::new() };
    }
    struct Reenter(Arc<Wakes>);
    impl Wake for Reenter {
        fn wake(self: Arc<Self>) {
            CLOCK.with(|clock| {
                clock.advance_to(clock.now());
                let mut wait = pin!(clock.wait_until(at(2)));
                let waker = Waker::from(self.0.clone());
                assert_eq!(poll(wait.as_mut(), &waker), Poll::Pending);
            });
        }
    }
    CLOCK.with(|clock| {
        let wakes = Arc::new(Wakes::default());
        let waker = Waker::from(Arc::new(Reenter(wakes.clone())));
        let mut wait = pin!(clock.wait_until(at(1)));
        assert_eq!(poll(wait.as_mut(), &waker), Poll::Pending);
        clock.advance_to(at(1));
        assert_eq!(poll(wait.as_mut(), &waker), Poll::Ready(()));
        assert_eq!(clock.next_deadline(), Some(at(2)));
        clock.advance_to(at(2));
        assert_eq!(wakes.0.load(Ordering::Relaxed), 1);
    });
}

#[test]
fn capacity_wake_can_reenter_and_wake_the_newly_registered_task() {
    std::thread_local! {
        static CLOCK: VirtualClock<1> = const { VirtualClock::new() };
    }
    struct Advance;
    impl Wake for Advance {
        fn wake(self: Arc<Self>) {
            CLOCK.with(|clock| clock.advance_to(at(2)));
        }
    }
    CLOCK.with(|clock| {
        let first = Waker::from(Arc::new(Advance));
        let wakes = Arc::new(Wakes::default());
        let second = Waker::from(wakes.clone());
        let mut a = pin!(clock.wait_until(at(1)));
        let mut b = pin!(clock.wait_until(at(2)));
        assert_eq!(poll(a.as_mut(), &first), Poll::Pending);
        assert_eq!(poll(b.as_mut(), &second), Poll::Pending);
        assert_eq!(clock.now(), at(2));
        assert_eq!(wakes.0.load(Ordering::Relaxed), 1);
        assert_eq!(poll(a.as_mut(), &first), Poll::Ready(()));
        assert_eq!(poll(b.as_mut(), &second), Poll::Ready(()));
    });
}

#[test]
fn dropping_the_last_registered_waker_can_reenter_the_clock() {
    std::thread_local! {
        static CLOCK: VirtualClock<1> = const { VirtualClock::new() };
    }
    struct OnDrop;
    impl Drop for OnDrop {
        fn drop(&mut self) {
            CLOCK.with(|clock| clock.advance_to(at(1)));
        }
    }
    #[expect(
        clippy::manual_noop_waker,
        reason = "only Drop exercises the callback in this regression"
    )]
    impl Wake for OnDrop {
        fn wake(self: Arc<Self>) {}
    }
    CLOCK.with(|clock| {
        let waker = Waker::from(Arc::new(OnDrop));
        let mut wait = pin!(clock.wait_until(at(1)));
        assert_eq!(poll(wait.as_mut(), &waker), Poll::Pending);
        drop(waker);
        clock.advance_to(at(1));
        assert_eq!(clock.now(), at(1));
    });
}
