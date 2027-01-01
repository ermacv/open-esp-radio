//! Association/peer-scoped receive retry history.
//!
//! Received bytes reach this module; nothing here panics on them.

use oer_protocols_ieee80211_wire::qos::Tid;
use oer_protocols_ieee80211_wire::sequence::SequenceControl;

/// The Retry subfield of an MPDU's Frame Control (IEEE Std 802.11-2024,
/// 9.2.4.1.4): set in a retransmission.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RetrySubfield {
    Set,
    Clear,
}

/// Per-traffic-class IEEE 802.11 receive history.
///
/// A retransmission is a duplicate only when Retry is set and the complete
/// Sequence Control value matches the last accepted MPDU in the same legacy
/// or QoS/TID sequence space. The owner is role-neutral and is reset at every
/// STA association or AP peer epoch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RxDuplicateFilter {
    /// The last MPDU accepted of those without QoS, and behind it of each TID; `None` before the
    /// first.
    last: [Option<SequenceControl>; 17],
}

impl RxDuplicateFilter {
    pub const fn new() -> Self {
        Self { last: [None; 17] }
    }

    /// Whether an MPDU is a retransmission of the last one accepted in its
    /// sequence space. Nothing changes: an MPDU refused by a later check was
    /// never accepted, and its retry is no duplicate.
    #[inline(always)]
    #[optimize(speed)] pub fn is_duplicate(
        &self,
        retry: RetrySubfield,
        sequence_control: SequenceControl,
        tid: Option<Tid>,
    ) -> bool {
        let [legacy, tids @ ..] = &self.last;
        let last = tid.map_or(legacy, |tid| tid.select(tids));
        retry == RetrySubfield::Set && *last == Some(sequence_control)
    }

    /// An MPDU of `sequence_control` passed every check: it is the last one
    /// accepted in its sequence space.
    #[inline(always)]
    #[optimize(speed)] pub fn accept(&mut self, sequence_control: SequenceControl, tid: Option<Tid>) {
        let [legacy, tids @ ..] = &mut self.last;
        let last = match tid {
            Some(tid) => tid.select_mut(tids),
            None => legacy,
        };
        *last = Some(sequence_control);
    }
}

impl Default for RxDuplicateFilter {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests;
