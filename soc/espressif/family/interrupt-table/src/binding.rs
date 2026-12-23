//! A binding's failure keeps its owners and names the binding.

use crate::Entry;

/// A binding that found its entry's cell occupied: an earlier binding's part
/// lies there. The token of an entry exists once, so a safe program has none.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BindFault {
    /// The entry's line: with the hart, it names the binding, since a line
    /// on a hart has one entry.
    pub line: u8,
    pub hart: u8,
}

impl BindFault {
    /// The record's four words: the binding (the line in bits 0..8, the
    /// hart in 8..16), then three zero words.
    pub fn observations(self) -> [u32; 4] {
        [u32::from(self.line) | (u32::from(self.hart) << 8), 0, 0, 0]
    }
}

/// No API releases these owners, even if the failure itself is dropped. The
/// image resets without dropping its router or interrupted task owners.
pub struct Quarantined<E: Entry> {
    pub fault: BindFault,
    #[expect(
        clippy::disallowed_types,
        reason = "kept binding: the start of every program without a radio removes it"
    )]
    _token: core::mem::ManuallyDrop<E>,
    #[expect(
        clippy::disallowed_types,
        reason = "kept binding: the start of every program without a radio removes it"
    )]
    _part: core::mem::ManuallyDrop<E::Part>,
}

impl<E: Entry> core::fmt::Debug for Quarantined<E> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_tuple("Quarantined").field(&self.fault).finish()
    }
}

impl<E: Entry> Quarantined<E> {
    #[expect(
        clippy::disallowed_types,
        reason = "kept binding: the start of every program without a radio removes it"
    )]
    pub(crate) fn new(fault: BindFault, token: E, part: E::Part) -> Self {
        Self {
            fault,
            _token: core::mem::ManuallyDrop::new(token),
            _part: core::mem::ManuallyDrop::new(part),
        }
    }
}
