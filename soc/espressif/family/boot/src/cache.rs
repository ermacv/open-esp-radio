//! What the boot reports of a chip's caches: a refused range. A chip's
//! cache driver runs the operations.

/// Why a cache operation's range was refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CacheFailure {
    /// No byte.
    EmptyRange,
    /// It ends past the address space.
    RangeOverflow,
    /// More bytes than one command takes.
    RangeTooLarge,
}

impl CacheFailure {
    /// The `reason=` word of the failure line.
    pub const fn reason(self) -> &'static str {
        match self {
            Self::EmptyRange => "cache-range-empty",
            Self::RangeOverflow => "cache-range-overflow",
            Self::RangeTooLarge => "cache-range-size",
        }
    }
}
