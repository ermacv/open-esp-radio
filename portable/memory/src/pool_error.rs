//! The refusal of a pool slot.

use oer_portable_bounded::LengthError;

/// Refusal to lend a pool slot; no storage ownership transfers on failure.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PoolError {
    Index {
        index: u8,
        slots: usize,
    },
    State {
        index: u8,
        expected: u8,
        observed: u8,
    },
    Length(LengthError),
    Full,
}
