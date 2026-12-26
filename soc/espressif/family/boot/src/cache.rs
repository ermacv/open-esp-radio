//! What the boot reports of a chip's caches: a refused range. A chip's
//! cache driver runs the operations.

use oer_protocols_host_link_line::text;
use oer_protocols_host_link_wire::Text;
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
    pub fn reason(self) -> Text {
        match self {
            Self::EmptyRange => text!("cache-range-empty"),
            Self::RangeOverflow => text!("cache-range-overflow"),
            Self::RangeTooLarge => text!("cache-range-size"),
        }
    }
}
