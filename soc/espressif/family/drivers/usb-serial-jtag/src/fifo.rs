//! A record pushed into a small hardware FIFO before an executor exists, when there is nothing
//! to yield to. It waits for room up to its [`Patience`], once for all of its octets, and drops
//! the rest.

use oer_portable_values_counter::{Reading, Ticks};

/// The transmit side of a hardware FIFO.
pub(crate) trait Fifo {
    /// The counter a wait for room is counted on: the CPU's cycles.
    type Counter;
    /// Appends one byte.
    ///
    /// # Errors
    /// There is no room for it now.
    fn push(&mut self, byte: u8) -> Result<(), Full>;
    /// Hands the bytes pushed so far to the receiver; never waits.
    fn flush(&mut self);
    /// Where the CPU's free-running cycle counter stands: the record's
    /// [`Patience`] is a span of it.
    fn cycles(&self) -> Reading<Self::Counter>;
}

/// The FIFO has no room now.
pub(crate) struct Full;

/// How long a record may wait for room in a full FIFO: cycles of the CPU's
/// counter ([`Fifo::cycles`]), counted from the record's start
/// and shared by all its bytes. A cycle count is a time only at a CPU rate:
/// the chip makes the count of a duration at its fastest rate, so at a
/// slower one the same count lasts longer.
pub struct Patience<C>(Ticks<C>);

impl<C> Patience<C> {
    /// A wait of `cycles` of the CPU per record.
    pub const fn cycles(cycles: Ticks<C>) -> Self {
        Self(cycles)
    }

    /// The cycles of the wait.
    pub const fn get(self) -> Ticks<C> {
        self.0
    }
}

impl<C> Clone for Patience<C> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<C> Copy for Patience<C> {}

/// Where the record stands with its patience.
enum Wait<C> {
    /// It is spent: a byte without room is dropped at once.
    Over,
    /// The record may wait until its patience is spent, counted from where
    /// the cycle counter stood at its start.
    Since(Reading<C>),
}

/// One record on its way into a FIFO. Its end hands over what was pushed.
pub(crate) struct Record<F: Fifo> {
    fifo: F,
    patience: Patience<F::Counter>,
    wait: Wait<F::Counter>,
}

impl<F: Fifo> Record<F> {
    /// Its patience counts from here.
    pub(crate) fn begin(fifo: F, patience: Patience<F::Counter>) -> Self {
        let wait = Wait::Since(fifo.cycles());
        Self {
            fifo,
            patience,
            wait,
        }
    }

    /// Pushes `octet` once there is room, until the record's patience is spent; an error when
    /// none came. The cycles are sampled before room is asked, so the last
    /// answer comes after the patience was spent: a FIFO that frees room
    /// just in time is not missed.
    fn push_later(&mut self, octet: u8) -> Result<(), Full> {
        let Wait::Since(started) = self.wait else {
            return Err(Full);
        };
        // What is in the FIFO must be on its way to the host before room can
        // appear.
        self.fifo.flush();
        loop {
            // Exact while the record waits less than the counter's wrap.
            let spent = self.fifo.cycles().since(started) >= self.patience.0;
            match self.fifo.push(octet) {
                Ok(()) => return Ok(()),
                Err(Full) if spent => {
                    // The rest of the record is dropped without waiting.
                    self.wait = Wait::Over;
                    return Err(Full);
                }
                Err(Full) => {}
            }
        }
    }

    /// Pushes `octets` until one finds no room, and answers whether all did. What follows one
    /// that was dropped is worth nothing: a frame with a hole is none.
    pub(crate) fn push(&mut self, octets: &[u8]) -> bool {
        octets.iter().all(|octet| {
            let pushed = self.fifo.push(*octet);
            pushed.or_else(|Full| self.push_later(*octet)).is_ok()
        })
    }
}

impl<F: Fifo> Drop for Record<F> {
    fn drop(&mut self) {
        self.fifo.flush();
    }
}

#[cfg(test)]
mod tests;
