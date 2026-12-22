//! The flash's reports in the boot: what the chip's flash driver did with
//! the controllers and the clock it found, the timing it chose, and why
//! it failed.
//!
//! The driver is the chip's (on the S31, `drivers/flash`): it takes the
//! controllers, maps the image, reads the flash and tunes its timing over
//! its IP blocks. The bootstrap prints these values and stops by the
//! failure ([`BootFailure::Flash`](crate::BootFailure::Flash)).

/// Why a flash read or the flash timing was refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FlashFailure {
    /// The read's address is not word aligned.
    Misaligned,
    /// The read reaches past the flash.
    OutsideFlash,
    /// The bootstrap's exclusive tuning scratch was already claimed.
    ScratchClaimed,
    /// No run of three candidates passed both reads.
    NoStableWindow,
    /// A page read back otherwise through the cache at the chosen timing.
    CacheMismatch,
    /// The sweep failed and fetch could not be suspended again to roll it
    /// back: the clock and the controllers stay at the sweep's.
    RollbackUnsuspended,
}

impl FlashFailure {
    /// The `reason=` word of the failure line.
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Misaligned => "flash-misaligned",
            Self::OutsideFlash => "flash-outside",
            Self::ScratchClaimed => "flash-tuning-scratch-claimed",
            Self::NoStableWindow => "flash-no-stable-window",
            Self::CacheMismatch => "flash-cache-mismatch",
            Self::RollbackUnsuspended => "flash-rollback-unsuspended",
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
    pub const fn start(self) -> &'static str {
        match self {
            Self::Equal => "kept",
            Self::Differs => "set-up",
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
    pub index: u8,
    /// One bit per candidate that passed the direct read.
    pub direct_mask: u16,
    /// One bit per candidate that also passed the cached read.
    pub cache_mask: u16,
}
