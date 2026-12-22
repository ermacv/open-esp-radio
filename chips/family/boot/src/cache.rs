//! What the boot reports and hands on of a chip's caches: a refused range
//! and code published to instruction fetch. A chip's cache driver runs the
//! operations.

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

/// Proof that a range was published to instruction fetch: its lines written
/// back and the instruction caches' copies dropped. The caller still
/// executes `fence.i` before fetching it.
#[derive(Debug, Eq, PartialEq)]
#[must_use = "the published range is entered only after `fence.i`"]
pub struct PublishedCode {
    start: u32,
    bytes: u32,
}

impl PublishedCode {
    /// The whole lines of `bytes` from `start`, by the chip's cache driver
    /// alone, once the last command of their publication ended.
    pub const fn after_sync(start: u32, bytes: u32) -> Self {
        Self { start, bytes }
    }

    /// The first line's first byte.
    pub const fn start(&self) -> u32 {
        self.start
    }

    /// The lines' bytes.
    pub const fn bytes(&self) -> u32 {
        self.bytes
    }
}
