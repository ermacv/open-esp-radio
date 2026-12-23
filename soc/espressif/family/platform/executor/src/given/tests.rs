use super::Given;
use core::cell::{Cell, UnsafeCell};
use core::mem::MaybeUninit;

/// A start that counts its drops.
struct Counted<'c>(&'c Cell<u32>);

impl Drop for Counted<'_> {
    fn drop(&mut self) {
        self.0.set(self.0.get() + 1);
    }
}

/// A place that holds a start.
fn held(drops: &Cell<u32>) -> UnsafeCell<MaybeUninit<Counted<'_>>> {
    UnsafeCell::new(MaybeUninit::new(Counted(drops)))
}

#[expect(unsafe_code, reason = "the test makes the one handle of its own place")]
fn given<'a, S>(place: &'a mut UnsafeCell<MaybeUninit<S>>) -> Given<'a, S> {
    // SAFETY: the place holds a start, lent whole for the handle's life, and
    // each test makes one handle a place.
    unsafe { Given::of(place) }
}

#[test]
fn a_start_taken_is_its_taker_s_and_drops_once() {
    let drops = Cell::new(0);
    let mut place = held(&drops);
    let start = given(&mut place).take();
    assert_eq!(drops.get(), 0, "the handle's end drops nothing");
    drop(start);
    assert_eq!(drops.get(), 1);
}

#[test]
fn a_start_nobody_took_drops_with_its_handle() {
    let drops = Cell::new(0);
    let mut place = held(&drops);
    drop(given(&mut place));
    assert_eq!(drops.get(), 1);
}

#[test]
fn a_future_let_go_before_its_first_poll_drops_the_start_it_did_not_take() {
    async fn body(start: Given<'_, Counted<'_>>) {
        let _start = start.take();
        core::future::pending::<()>().await;
    }
    let drops = Cell::new(0);
    let mut place = held(&drops);
    drop(body(given(&mut place)));
    assert_eq!(drops.get(), 1);
}
