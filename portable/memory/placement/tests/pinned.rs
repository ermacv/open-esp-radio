//! `pinned!` in another crate, one that forbids unsafe code.
#![forbid(unsafe_code)]

use core::{
    cell::Cell,
    future::Future,
    marker::PhantomPinned,
    pin::Pin,
    task::{Context, Poll, Waker},
};

use oer_portable_memory_placement::pinned;

/// A value that must not move once it is pinned, and where it lies.
struct Stays<'c> {
    dropped: &'c Cell<usize>,
    _pinned: PhantomPinned,
}

impl Stays<'_> {
    fn place(self: Pin<&Self>) -> usize {
        core::ptr::from_ref(self.get_ref()).addr()
    }
}

impl Drop for Stays<'_> {
    fn drop(&mut self) {
        self.dropped.set(core::ptr::from_ref(self).addr());
    }
}

#[test]
fn a_pinned_value_is_dropped_where_it_lay_at_the_end_of_its_block() {
    let dropped = Cell::new(0);
    let place = {
        pinned!(
            stays = Stays {
                dropped: &dropped,
                _pinned: PhantomPinned,
            }
        );
        assert_eq!(dropped.get(), 0);
        stays.as_ref().place()
    };
    assert_eq!(dropped.get(), place);
}

/// Pending once, then ready.
struct Twice(bool);

impl Future for Twice {
    type Output = u8;
    fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<u8> {
        if core::mem::replace(&mut self.0, true) {
            Poll::Ready(7)
        } else {
            Poll::Pending
        }
    }
}

#[test]
fn a_future_is_polled_through_its_pin_as_often_as_it_waits() {
    let mut context = Context::from_waker(Waker::noop());
    pinned!(mut future = async { Twice(false).await + 1 });
    assert_eq!(future.as_mut().poll(&mut context), Poll::Pending);
    assert_eq!(future.as_mut().poll(&mut context), Poll::Ready(8));
}

#[test]
fn a_reference_given_is_pinned_itself_and_not_what_lies_behind_it() {
    let dropped = Cell::new(0);
    let mut stays = Stays {
        dropped: &dropped,
        _pinned: PhantomPinned,
    };
    let before = {
        pinned!(reference = &mut stays);
        // The type is the pin of a reference: `get_mut` asks its target to be
        // free to move, which a reference is and `Stays` is not.
        let reference: &mut &mut Stays<'_> = reference.get_mut();
        core::ptr::from_ref::<Stays<'_>>(reference).addr()
    };
    // So its owner still may move it.
    let moved = [stays];
    assert_ne!(before, 0);
    assert_eq!(dropped.get(), 0);
    drop(moved);
}
