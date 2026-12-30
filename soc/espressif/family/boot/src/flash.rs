//! The flash's reports in the boot: what the chip's flash driver did with
//! the controllers and the clock it found, the timing it chose, and why
//! it failed.
//!
//! The driver is the chip's (on the S31, `drivers/flash`): it takes the
//! controllers, maps the image, reads the flash and tunes its timing over
//! its IP blocks. The bootstrap prints these values and stops by the
//! failure ([`BootFailure::Flash`](crate::BootFailure::Flash)).

use oer_portable_values_bounded::Index;
use oer_protocols_host_link_line::text;
use oer_protocols_host_link_wire::Text;
/// Why a flash read or the flash timing was refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FlashFailure {
    /// The read's address is not word aligned.
    Misaligned,
    /// The read reaches past the flash.
    OutsideFlash,
    /// No run of three candidates passed both reads.
    NoStableWindow,
    /// A page read back otherwise through the cache at the chosen timing.
    CacheMismatch,
}

impl FlashFailure {
    /// The `reason=` word of the failure line.
    pub fn reason(self) -> Text {
        match self {
            Self::Misaligned => text!("flash-misaligned"),
            Self::OutsideFlash => text!("flash-outside"),
            Self::NoStableWindow => text!("flash-no-stable-window"),
            Self::CacheMismatch => text!("flash-cache-mismatch"),
        }
    }
}

/// What a compare of words with the ones wanted found.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Words {
    /// Every word reads as wanted.
    Equal,
    /// A word reads otherwise.
    Differs,
}

impl Words {
    /// The word of the boot line for what the take did with what it
    /// found: equal words kept, others set up.
    pub fn start(self) -> Text {
        match self {
            Self::Equal => text!("kept"),
            Self::Differs => text!("set-up"),
        }
    }
}

/// What the take found, and so did: the controllers and the flash clock,
/// each kept where its words were equal and set up where they differed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FlashStart {
    /// The controllers' set-up words.
    pub controllers: Words,
    /// The flash clock.
    pub clock: Words,
}

/// The sweep's result.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FlashTiming {
    /// The applied candidate.
    pub chosen: Candidate,
    /// The candidates that passed the direct read.
    pub direct: Candidates,
    /// The candidates that also passed the cached read.
    pub cached: Candidates,
}

/// The most timings one sweep tries.
pub const MOST_CANDIDATES: usize = 16;

/// A candidate's place in the sweep's order.
pub type Candidate = Index<MOST_CANDIDATES>;

/// A set of a sweep's candidates.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Candidates(u16);

impl Candidates {
    /// No candidate.
    pub const NONE: Self = Self(0);

    /// This set and `candidate`.
    #[must_use]
    pub const fn with(self, candidate: Candidate) -> Self {
        Self(self.0 | Self::bit(candidate))
    }

    /// Whether `candidate` is of the set.
    pub const fn holds(self, candidate: Candidate) -> bool {
        self.0 & Self::bit(candidate) != 0
    }

    /// The set as a boot line shows it: a bit a candidate, the first one's
    /// the lowest.
    pub const fn shown(self) -> u32 {
        self.0 as u32
    }

    /// `candidate`'s bit: its place is below the word's bits.
    const fn bit(candidate: Candidate) -> u16 {
        1_u16.wrapping_shl(candidate.to_u32())
    }
}
