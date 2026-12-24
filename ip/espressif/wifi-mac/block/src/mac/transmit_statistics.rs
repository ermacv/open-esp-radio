//! The transmit counters.

use oer_portable_machine_mmio::Placement;

use super::Mac;

/// The four words the vendor's `dbg_lmac_hw_statis_dump` prints of the
/// transmission.
///
/// The labels `track` and `trcts` are the vendor's own: the library shows which
/// word each names, and no longer name for it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TransmitStatistics {
    pub tx_rts: u32,
    pub tx_cts: u32,
    pub track: u32,
    pub trcts: u32,
}

impl TransmitStatistics {
    /// What each counter gained since `earlier`, over its wrap.
    pub const fn wrapping_delta_since(self, earlier: Self) -> Self {
        Self {
            tx_rts: self.tx_rts.wrapping_sub(earlier.tx_rts),
            tx_cts: self.tx_cts.wrapping_sub(earlier.tx_cts),
            track: self.track.wrapping_sub(earlier.track),
            trcts: self.trcts.wrapping_sub(earlier.trcts),
        }
    }
}

impl<P: Placement> Mac<P> {
    /// The transmit counters, each word read once.
    ///
    /// SOURCE(esp32s31): complete `libpp[pp_debug.o]::dbg_lmac_hw_statis_dump`.
    pub fn transmit_statistics(&self) -> TransmitStatistics {
        let words = &self.tx_statistics;
        TransmitStatistics {
            tx_rts: words.read_tx_rts().value(),
            tx_cts: words.read_tx_cts().value(),
            track: words.read_track().value(),
            trcts: words.read_trcts().value(),
        }
    }
}

#[cfg(test)]
mod tests;
