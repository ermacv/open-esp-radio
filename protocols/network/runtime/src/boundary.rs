//! What lies between the service and those who use it. Both are tasks of one
//! executor in every image: the network and whoever holds its sockets go to a
//! hart together, and an application on the other speaks with them by the
//! entry's channel. This is the one place that says so. An end that would leave
//! the executor does not build.

use core::cell::Cell;
use core::future::poll_fn;
use core::task::{Context, Poll};

pub use oer_portable_memory_hand_over::one_context::{Bell, Latest, Queue, Receiver, Sender};

/// Wait until `look` sees something, asked once and then at each ring of `bell`.
#[optimize(speed)] pub(crate) async fn until<T>(bell: &Bell, mut look: impl FnMut() -> Option<T>) -> T {
    poll_fn(|cx| {
        loop {
            // What rang before is in what is looked at.
            bell.take();
            if let Some(seen) = look() {
                return Poll::Ready(seen);
            }
            if bell.poll(cx).is_pending() {
                return Poll::Pending;
            }
        }
    })
    .await
}

/// The place by which the one value of `T` comes back from its user.
pub(crate) struct Back<T> {
    stands: Cell<Whereabouts<T>>,
    came: Bell,
}

enum Whereabouts<T> {
    /// Its user has it.
    Out,
    Here(T),
}

impl<T> Back<T> {
    pub(crate) const fn new() -> Self {
        Self {
            stands: Cell::new(Whereabouts::Out),
            came: Bell::new(),
        }
    }

    pub(crate) fn give(&self, value: T) {
        self.stands.set(Whereabouts::Here(value));
        self.came.ring();
    }

    #[optimize(speed)] pub(crate) fn take(&self) -> Option<T> {
        self.came.take();
        match self.stands.replace(Whereabouts::Out) {
            Whereabouts::Here(value) => Some(value),
            Whereabouts::Out => None,
        }
    }

    #[optimize(speed)] pub(crate) const fn is_out(&self) -> bool {
        self.came.count() == 0
    }

    /// Ready if it came; if not, `cx` hears of it.
    #[optimize(speed)] pub(crate) fn poll(&self, cx: &mut Context<'_>) -> Poll<()> {
        self.came.poll(cx)
    }
}
