//! Binding failures keep ownership and source observations distinct.

use crate::Entry;

/// Numeric operation identity, safe to capture without reading cached text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum BindFaultCode {
    StorageClaimed = 1,
    HandlerOccupied = 2,
}

/// The operation whose invariant failed after admission of a binding.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BindFaultKind {
    StorageClaimed,
    HandlerOccupied,
}

/// An admitted binding failed without releasing its token or register owners.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BindFault {
    /// The entry's line: with the hart, it names the binding, since a line
    /// on a hart has one entry.
    pub line: u8,
    pub hart: u8,
    pub kind: BindFaultKind,
}

impl BindFault {
    /// The record's four words: the binding (the line in bits 0..8, the
    /// hart in 8..16), then three zero words. The operation is named by the
    /// reason.
    pub fn diagnostic(self) -> (BindFaultCode, [u32; 4]) {
        let name = match self.kind {
            BindFaultKind::StorageClaimed => BindFaultCode::StorageClaimed,
            BindFaultKind::HandlerOccupied => BindFaultCode::HandlerOccupied,
        };
        (name, [binding(self.line, self.hart), 0, 0, 0])
    }
}

/// No API releases these owners, even if the failure itself is dropped.
/// A placed part remains in its permanently claimed allocation. The image resets without dropping its router
/// or interrupted task owners.
pub struct Quarantined<E: Entry> {
    pub fault: BindFault,
    #[expect(clippy::disallowed_types, reason = "kept binding: removed by step 17")]
    _token: core::mem::ManuallyDrop<E>,
    #[expect(clippy::disallowed_types, reason = "kept binding: removed by step 17")]
    _part: core::mem::ManuallyDrop<Part<E::Part>>,
}

enum Part<P: 'static> {
    Owned(P),
    Placed { _owner: &'static mut P },
}

impl<E: Entry> core::fmt::Debug for Quarantined<E> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_tuple("Quarantined").field(&self.fault).finish()
    }
}

impl<E: Entry> Quarantined<E> {
    #[expect(clippy::disallowed_types, reason = "kept binding: removed by step 17")]
    pub(crate) fn owned(fault: BindFault, token: E, part: E::Part) -> Self {
        Self {
            fault,
            _token: core::mem::ManuallyDrop::new(token),
            _part: core::mem::ManuallyDrop::new(Part::Owned(part)),
        }
    }
    #[expect(clippy::disallowed_types, reason = "kept binding: removed by step 17")]
    pub(crate) fn placed(fault: BindFault, token: E, part: &'static mut E::Part) -> Self {
        Self {
            fault,
            _token: core::mem::ManuallyDrop::new(token),
            _part: core::mem::ManuallyDrop::new(Part::Placed { _owner: part }),
        }
    }
}

fn binding(line: u8, hart: u8) -> u32 {
    u32::from(line) | (u32::from(hart) << 8)
}
