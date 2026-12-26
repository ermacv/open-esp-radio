//! The geometry of the MAC's transmit descriptors, whose layout is the unit's.

#![forbid(unsafe_code)]

use crate::layouts::WifiTxDmaDescriptorControl;

/// The largest MPDU length a descriptor's 14-bit `LENGTH` field (bits 27:14
/// of the control word) encodes; the vendor encodes no longer unit.
pub const MAX_ENCODED_MPDU_LEN: usize = WifiTxDmaDescriptorControl::LENGTH_MAX as usize;

#[cfg(test)]
mod tests;
