//! The book's value of a chain out.

use oer_portable_values_bounded::{Index, IndexOctet};
use oer_protocols_ieee80211_contracts_lower_mac::ChainLength;

/// The book's value of a chain out: the engine's queue `Q` it went from, how many frames the book gave, and
/// the buffer of the last of them. Only the book makes it; a device carries it as its generic `C`, plain data, from the
/// send to the settlement.
///
/// **The last follows from the count**, by a walk of so many steps from the queue's first, over a line of the
/// cache each. It is kept so that nobody walks: what waits behind a chain is asked at each publication, and as
/// a chain ends, before the ready one starts. Both are written by [`Self::joined`] alone.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Chain<Q, const N: usize> {
    queue: Q,
    count: ChainLength,
    last: IndexOctet<N>,
}

impl<Q: Copy, const N: usize> Chain<Q, N> {
    /// The frame at `first` alone, the first of `queue` that waits.
    pub(crate) const fn of(queue: Q, first: Index<N>) -> Self {
        Self {
            queue,
            count: ChainLength::ZERO,
            last: IndexOctet::of(first),
        }
        .joined(first)
    }

    /// With the frame at `at`, which lies behind its last.
    #[optimize(speed)] pub(crate) const fn joined(self, at: Index<N>) -> Self {
        Self {
            queue: self.queue,
            count: self.count.increment(),
            last: IndexOctet::of(at),
        }
    }

    pub(crate) const fn queue(&self) -> Q {
        self.queue
    }

    pub(crate) const fn count(&self) -> ChainLength {
        self.count
    }

    pub(crate) fn last(&self) -> Index<N> {
        self.last.at()
    }
}
