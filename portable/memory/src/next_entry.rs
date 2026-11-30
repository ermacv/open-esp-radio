//! A level task's next entry, as its future awaits it: a level task is
//! polled once an entry of its line.
#![forbid(unsafe_code)]

use core::future::Future;
use core::pin::Pin;
use core::task::{Context, Poll};

/// The running level task's next entry: pending at its first poll, ready at
/// its second. It wakes nothing and registers nothing: the task gives the
/// CPU up until its line is entered again, by a pend of one of its raisers.
pub fn next_entry() -> NextEntry {
    NextEntry { entered: false }
}

/// The future of [`next_entry`].
#[must_use = "a level task gives the CPU up only by awaiting its next entry"]
pub struct NextEntry {
    /// The first poll returned: the next poll is the next entry's.
    entered: bool,
}

impl Future for NextEntry {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<()> {
        if self.entered {
            Poll::Ready(())
        } else {
            self.entered = true;
            Poll::Pending
        }
    }
}

#[cfg(test)]
mod tests;
