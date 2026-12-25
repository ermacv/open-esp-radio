use core::{
    pin::pin,
    task::{Context, Poll, Waker},
};
use std::vec::Vec;

use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_values::Instant;

use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Did {
    Leave,
    Reset,
    TakeDown,
}

struct Block {
    stands: Found,
    did: Vec<Did>,
}

impl Block {
    fn new(stands: Found) -> Self {
        Self {
            stands,
            did: Vec::new(),
        }
    }
}

impl DeviceRegisters for Block {
    const LEAVE: Duration = Duration::from_millis(10);

    fn compare(&self) -> Found {
        self.stands
    }

    fn leave(&mut self) {
        self.did.push(Did::Leave);
    }

    fn reset(&mut self) {
        self.did.push(Did::Reset);
        self.stands = Found::AsWanted;
    }

    fn take_down(&mut self) {
        self.did.push(Did::TakeDown);
        self.stands = Found::Differs;
    }
}

/// A timer that nobody may ask.
struct Unasked;

impl Clock for Unasked {
    fn now(&self) -> Instant {
        panic!("the timer was asked")
    }
}

impl Timer for Unasked {
    async fn wait_until(&self, _: Instant) {
        panic!("the timer was asked")
    }
}

/// A timer at the fifth microsecond, whose time comes at `until` alone.
struct At {
    until: Option<Instant>,
}

impl Clock for At {
    fn now(&self) -> Instant {
        Instant::from_micros(5)
    }
}

impl Timer for At {
    async fn wait_until(&self, deadline: Instant) {
        if self.until != Some(deadline) {
            core::future::pending().await
        }
    }
}

fn poll<F: Future>(future: core::pin::Pin<&mut F>) -> Poll<F::Output> {
    future.poll(&mut Context::from_waker(Waker::noop()))
}

/// Every ordinary start finds its console as wanted, and has it at once.
#[test]
fn a_block_that_stands_as_wanted_is_taken_at_once_and_asks_no_timer() {
    let mut block = Block::new(Found::AsWanted);
    let Poll::Ready(on) = poll(pin!(on(&mut block, &Unasked))) else {
        panic!("the take waits");
    };
    assert_eq!(on.found(), Found::AsWanted);
    assert!(on.device.did.is_empty());
    drop(on);
    assert_eq!(block.did, [Did::TakeDown]);
}

#[test]
fn a_block_that_differs_is_off_the_bus_for_the_leave_before_its_reset() {
    let mut block = Block::new(Found::Differs);
    // Five microseconds, and the ten milliseconds from there.
    let timer = At {
        until: Some(Instant::from_micros(10_005)),
    };
    let Poll::Ready(on) = poll(pin!(on(&mut block, &timer))) else {
        panic!("the leave is another one");
    };
    assert_eq!(on.found(), Found::Differs);
    assert_eq!(on.device.did, [Did::Leave, Did::Reset]);
    drop(on);
    assert_eq!(block.did, [Did::Leave, Did::Reset, Did::TakeDown]);
}

/// Let go while the device is off the bus, the take ends in the known state.
#[test]
fn a_take_let_go_in_its_wait_ends_in_the_take_down() {
    let mut block = Block::new(Found::Differs);
    assert!(poll(pin!(on(&mut block, &At { until: None }))).is_pending());
    assert_eq!(block.did, [Did::Leave, Did::TakeDown]);
}

/// Before an executor the wait is the caller's, and the block is reset whatever it answers.
#[test]
fn a_start_without_time_left_has_its_console_all_the_same() {
    for answer in [Ok(()), Err("no time")] {
        let mut block = Block::new(Found::Differs);
        assert_eq!(set_up(&mut block, || answer), answer);
        assert_eq!(block.did, [Did::Leave, Did::Reset]);
    }
}
