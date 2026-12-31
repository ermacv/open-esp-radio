//! An index as a table keeps it.

use crate::Index;

/// An [`Index`] in one octet: what a list over a table keeps of its elements, and each of them of the next.
///
/// It is made of an index alone, so it names an element of a table of `COUNT` and nothing else.
///
/// A table of more elements than an octet numbers does not build:
///
/// ```compile_fail,E0080
/// use oer_portable_values_bounded::{Index, IndexOctet};
/// let _ = IndexOctet::of(Index::<257>::FIRST);
/// ```
///
/// ```
/// use oer_portable_values_bounded::{Index, IndexOctet};
/// let _ = IndexOctet::of(Index::<256>::FIRST);
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IndexOctet<const COUNT: usize>(u8);

impl<const COUNT: usize> IndexOctet<COUNT> {
    /// `index`, kept.
    pub const fn of(index: Index<COUNT>) -> Self {
        Self(index.to_u8())
    }

    /// The index that it was made of.
    pub const fn at(self) -> Index<COUNT> {
        // Below `COUNT`, as the index was that it was made of.
        Index(self.0 as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_index_comes_back_out_of_its_octet() {
        for index in Index::<256>::every() {
            assert_eq!(IndexOctet::of(index).at(), index);
        }
    }

    #[test]
    fn it_is_an_octet() {
        assert_eq!(size_of::<IndexOctet<256>>(), 1);
    }
}
