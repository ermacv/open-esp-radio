//! A held buffer lent to another owner, with its way home in its type.
//!
//! A [`Loan`] is the CPU's: its owner reads and writes the bytes and lets them go in its own time,
//! in any task of any hart. Its drop puts the handle to rest in the set of its [`Home`] and says so
//! ([`Home::came`]). Nothing else brings it back, and nothing else has to be told.

use super::{ArenaPlace, Brand, Handle, HandleSet};

/// Where the loans of a brand come home to, and who is told.
///
/// The composition writes one: the set is a static of its own, and `came` its pend of whoever waits
/// for the buffers. `came` runs wherever a loan is dropped, so it neither waits nor blocks.
pub trait Home: Sized + 'static {
    /// The brand of the buffers lent.
    type Brand: Brand;
    /// The set where their handles rest.
    const SET: &'static HandleSet<Self::Brand>;

    /// A handle has come to rest in [`Self::SET`].
    fn came();
}

/// The bytes asked for lie beyond the loan's: nothing changed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Beyond;

/// A buffer on loan: its handle and the place its arena holds, three words of the chip's.
///
/// It is a word more than an owner that crosses a function has. It crosses none alone: a received
/// frame's addresses and range go around it, some thirty octets, as data kept between turns.
///
/// [`Arena::loan`](super::Arena::loan) alone makes one.
pub struct Loan<H: Home, const BYTES: usize> {
    place: &'static ArenaPlace<H::Brand, BYTES>,
    handle: Handle<H::Brand>,
}

impl<H: Home, const BYTES: usize> Loan<H, BYTES> {
    /// The loan of `handle`, whose buffer lies in `place`: the arena's own of its brand.
    pub(super) const fn of(
        place: &'static ArenaPlace<H::Brand, BYTES>,
        handle: Handle<H::Brand>,
    ) -> Self {
        Self { place, handle }
    }

    /// The bytes lent.
    pub fn bytes(&self) -> &[u8] {
        self.place.bytes(&self.handle)
    }

    /// The bytes lent, to write.
    pub fn bytes_mut(&mut self) -> &mut [u8] {
        self.place.bytes_mut(&mut self.handle)
    }

    /// Begin the bytes `by` later.
    ///
    /// # Errors
    ///
    /// [`Beyond`]: there are fewer bytes than that.
    pub fn advance(&mut self, by: usize) -> Result<(), Beyond> {
        self.handle.span = self.handle.span.after(by).ok_or(Beyond)?;
        Ok(())
    }
}

impl<H: Home, const BYTES: usize> Drop for Loan<H, BYTES> {
    fn drop(&mut self) {
        // The one handle goes on: what is left here is dropped with the loan and gives no bytes.
        H::SET.put(self.handle.passed_on());
        H::came();
    }
}

#[cfg(all(test, not(feature = "loom")))]
mod tests;
