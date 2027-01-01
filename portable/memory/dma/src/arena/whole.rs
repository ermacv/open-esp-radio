//! A held buffer all of whose bytes above the floor are its holder's.

use super::{ArenaPlace, Brand, Custody, Handle, Span};

/// A buffer held whole: two words, its place and which it is.
///
/// It is the buffer's one custody, as the [`Handle`] it was made of. That a handle's holder has
/// the whole buffer is no more than a [`HandleSet`](super::HandleSet) says, which makes each handle
/// again so: what the hardware may write after a release lies below the floor.
///
/// [`Arena::whole`](super::Arena::whole) alone makes one.
#[must_use = "a buffer that is let go is out of its arena for good"]
pub struct Whole<B: Brand, const BYTES: usize> {
    place: &'static ArenaPlace<B, BYTES>,
    index: u16,
}

impl<B: Brand, const BYTES: usize> Custody<B> for Whole<B, BYTES> {
    fn custody(&self) -> (u16, Span<B>) {
        (self.index, Span::FULL)
    }
}

impl<B: Brand, const BYTES: usize> Whole<B, BYTES> {
    /// The buffer of `handle`, which lies in `place`: the arena's own of its brand.
    pub(super) const fn of(place: &'static ArenaPlace<B, BYTES>, handle: Handle<B>) -> Self {
        let Handle { index, span: _ } = handle;
        Self { place, index }
    }

    /// Hold the buffer of `handle` in place of this one, which `handle` holds from now on, whole. Both
    /// are of the brand's one place, so each is where the other was.
    pub(super) const fn exchange(&mut self, handle: &mut Handle<B>) {
        let index = core::mem::replace(&mut self.index, handle.index);
        *handle = Handle {
            index,
            span: Span::FULL,
        };
    }

    pub(super) const fn index(&self) -> u16 {
        self.index
    }

    /// The bytes above the floor.
    pub fn bytes(&self) -> &[u8] {
        self.place.bytes(self)
    }

    /// The bytes above the floor, to write.
    #[optimize(speed)] pub fn bytes_mut(&mut self) -> &mut [u8] {
        self.place.bytes_mut(self)
    }
}

/// The owner of a buffer held whole, for whoever gives it another buffer in place of that one.
///
/// Its own octets begin [`Self::FROM`] above the floor, whichever buffer it has.
pub trait Keeps<B: Brand, const BYTES: usize> {
    /// How far above the floor its own octets begin.
    const FROM: usize;

    /// The buffer it has.
    fn whole(&mut self) -> &mut Whole<B, BYTES>;
}

#[cfg(all(test, not(feature = "loom")))]
mod tests;
