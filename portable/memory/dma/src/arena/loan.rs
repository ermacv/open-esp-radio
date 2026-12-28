//! A held buffer lent to another owner, with its way home in its type.
//!
//! A [`Loan`] is the CPU's: its owner reads and writes the bytes and lets them go in its own time,
//! in any task of any hart. Its drop puts the handle to rest in the set of its [`Home`] and says so
//! ([`Home::came`]). Nothing else brings it back, and nothing else has to be told.

use core::marker::PhantomData;

use oer_portable_memory_placement::UncachedRef;

use super::{ArenaPlace, Brand, Handle, HandleSet, Whole};

/// Where the loans of a brand come home to, and who is told.
///
/// The composition writes one: the set is a static of its own, and `came` its pend of whoever waits
/// for the buffers. `came` runs wherever a loan is dropped, so it neither waits nor blocks.
pub trait Home: Sized + 'static {
    /// The brand of the buffers lent.
    type Brand: Brand;
    /// The set where their handles rest, in memory that is not cached: who takes them from it may
    /// run without the cache.
    const SET: UncachedRef<HandleSet<Self::Brand>>;

    /// A [`Loan`]'s handle has come to rest in [`Self::SET`].
    fn came();
}

/// The bytes asked for lie beyond the loan's: nothing changed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Beyond;

/// A held buffer that finds its own way home: let go, its handle rests in the set of its [`Home`].
///
/// It is the handle's size and gives no bytes itself: [`Arena::held_bytes`](super::Arena::held_bytes)
/// does. Whoever is to be told that it came home is told by who lets it go: [`Home::came`] is a
/// [`Loan`]'s, which is let go where nobody looks.
#[must_use = "a buffer that is let go is home"]
pub struct Held<H: Home> {
    pub(super) handle: Handle<H::Brand>,
}

impl<H: Home> Drop for Held<H> {
    fn drop(&mut self) {
        // The one handle goes on: what is left here is dropped with its owner and gives no bytes.
        H::SET.put(self.handle.passed_on());
    }
}

/// Says that a loan came home, as it is dropped.
struct Came<H: Home>(PhantomData<H>);

impl<H: Home> Drop for Came<H> {
    fn drop(&mut self) {
        H::came();
    }
}

/// A buffer on loan: its handle and the place its arena holds, three words of the chip's.
///
/// It is a word more than an owner that crosses a function has. It crosses none alone: a received
/// frame's addresses and range go around it, some thirty octets, as data kept between turns.
///
/// [`Arena::loan`](super::Arena::loan) alone makes one.
pub struct Loan<H: Home, const BYTES: usize> {
    place: &'static ArenaPlace<H::Brand, BYTES>,
    held: Held<H>,
    /// Behind the handle, so that it says so once the handle rests: fields are dropped in their order.
    _came: Came<H>,
}

impl<H: Home, const BYTES: usize> Loan<H, BYTES> {
    /// The loan of `held`, whose buffer lies in `place`: the arena's own of its brand.
    pub(super) const fn of(place: &'static ArenaPlace<H::Brand, BYTES>, held: Held<H>) -> Self {
        Self {
            place,
            held,
            _came: Came(PhantomData),
        }
    }

    /// The bytes lent.
    pub fn bytes(&self) -> &[u8] {
        self.place.bytes(&self.held.handle)
    }

    /// The bytes lent, to write.
    pub fn bytes_mut(&mut self) -> &mut [u8] {
        self.place.bytes_mut(&mut self.held.handle)
    }

    /// How far above the floor the bytes begin.
    pub const fn begins(&self) -> usize {
        // No less than the floor (`Span`).
        self.held.handle.span.start().wrapping_sub(H::Brand::FLOOR)
    }

    /// Give this buffer for that of `whole`: `whole` holds this one, with the bytes as they lie, and
    /// the loan is of the other from now on, all of it above the floor. The loan goes home as ever, so
    /// its home has as many buffers as before, and so has the holder of `whole`.
    ///
    /// Neither buffer is with the hardware as this is called: a loan's was released to its handle, and
    /// what may read `whole`'s is its holder's to know, who lends it here to be written.
    pub const fn exchange(&mut self, whole: &mut Whole<H::Brand, BYTES>) {
        whole.exchange(&mut self.held.handle);
    }

    /// Begin the bytes `by` later.
    ///
    /// # Errors
    ///
    /// [`Beyond`]: there are fewer bytes than that.
    pub fn advance(&mut self, by: usize) -> Result<(), Beyond> {
        self.held.handle.span = self.held.handle.span.after(by).ok_or(Beyond)?;
        Ok(())
    }
}

impl<H: Home, const BYTES: usize> AsRef<[u8]> for Loan<H, BYTES> {
    fn as_ref(&self) -> &[u8] {
        self.bytes()
    }
}

#[cfg(all(test, not(feature = "loom")))]
mod tests;
