extern crate std;

use core::{
    future::Future,
    pin::pin,
    task::{Context, Poll, Waker},
};

use oer_portable_time_contracts_clock::{CLOCK_EPOCH_OFFSET, Clock, Timer};
use oer_portable_time_values::{Duration, Instant};

use super::{EmbassyClock, driver_micros, image_micros, now_micros};

fn poll<F: Future>(future: core::pin::Pin<&mut F>) -> Poll<F::Output> {
    future.poll(&mut Context::from_waker(Waker::noop()))
}

// Embassy exposes one driver per binary. Hold it for the whole test so a
// parallel case cannot reset another case's time or pending alarms.
static DRIVER: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn driver() -> std::sync::MutexGuard<'static, ()> {
    let guard = DRIVER.lock().expect("mock driver lock");
    embassy_time::MockDriver::get().reset();
    guard
}

#[test]
fn the_clock_reads_the_driver_and_never_decreases() {
    let _driver = driver();
    let first = EmbassyClock.now();
    embassy_time::MockDriver::get().advance(embassy_time::Duration::from_micros(7));
    let driver = now_micros();
    let second = EmbassyClock.now();
    assert!(first.as_micros() <= driver && driver <= second.as_micros());
}

#[test]
fn a_wait_ends_once_its_deadline_has_passed() {
    let _driver = driver();
    let start = EmbassyClock.now();
    let mut wait = pin!(EmbassyClock.wait_for(Duration::from_millis(20)));
    assert_eq!(poll(wait.as_mut()), Poll::Pending);
    embassy_time::MockDriver::get().advance(embassy_time::Duration::from_millis(25));
    assert_eq!(poll(wait.as_mut()), Poll::Ready(Ok(())));
    assert!(EmbassyClock.now().saturating_duration_since(start) >= Duration::from_millis(20));

    let mut reached = pin!(EmbassyClock.wait_until(start));
    assert_eq!(poll(reached.as_mut()), Poll::Ready(()));
}

#[test]
fn a_deadline_past_the_driver_range_is_never_reached() {
    let _driver = driver();
    let mut never = pin!(EmbassyClock.wait_until(Instant::from_micros(u64::MAX)));
    assert_eq!(poll(never.as_mut()), Poll::Pending);
}

#[test]
fn the_clock_starts_at_the_epoch_offset_past_the_driver() {
    let _driver = driver();
    let offset = CLOCK_EPOCH_OFFSET.as_micros();
    embassy_time::MockDriver::get().advance(embassy_time::Duration::from_micros(7));
    let driver = embassy_time::Instant::now().as_micros();
    let now = EmbassyClock.now().as_micros();
    assert!(now >= offset);
    assert!(now >= driver + offset);
    assert_eq!(image_micros(0), offset);
    assert_eq!(image_micros(u64::MAX), u64::MAX);
    assert_eq!(driver_micros(Instant::from_micros(offset + 7)), Some(7));
    assert_eq!(driver_micros(Instant::from_micros(offset - 1)), None);
}

#[test]
fn a_deadline_before_the_driver_epoch_has_passed() {
    let _driver = driver();
    let mut passed = pin!(EmbassyClock.wait_until(Instant::EPOCH));
    assert_eq!(poll(passed.as_mut()), Poll::Ready(()));
}

#[test]
fn the_owned_wait_is_movable_and_retains_its_timer_registration() {
    let _driver = driver();
    let at = EmbassyClock
        .now()
        .checked_add(Duration::from_millis(5))
        .unwrap();
    let mut wait = super::WaitUntil::new(at);
    assert_eq!(poll(core::pin::Pin::new(&mut wait)), Poll::Pending);
    let mut moved = wait;
    embassy_time::MockDriver::get().advance(embassy_time::Duration::from_millis(6));
    assert_eq!(poll(core::pin::Pin::new(&mut moved)), Poll::Ready(()));
}
