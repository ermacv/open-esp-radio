//! Association/peer-scoped receive retry history.
//!
//! Received bytes reach this module; nothing here panics on them.

use oer_protocols_ieee80211_wire::qos::Tid;
use oer_protocols_ieee80211_wire::sequence::SequenceControl;

/// The Retry subfield of an MPDU's Frame Control (IEEE Std 802.11-2020,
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
    last_sequence_control: [SequenceControl; 17],
    valid: u32,
}

impl RxDuplicateFilter {
    pub const fn new() -> Self {
        Self {
            last_sequence_control: [SequenceControl::from_bytes([0; 2]); 17],
            valid: 0,
        }
    }

    /// Whether an MPDU is a retransmission of the last one accepted in its
    /// sequence space. Nothing changes: an MPDU refused by a later check was
    /// never accepted, and its retry is no duplicate.
    #[inline(always)]
    pub fn is_duplicate(
        &self,
        retry: RetrySubfield,
        sequence_control: SequenceControl,
        tid: Option<Tid>,
    ) -> bool {
        let (bit, last) = space(&self.last_sequence_control, tid);
        retry == RetrySubfield::Set && self.valid & bit != 0 && *last == sequence_control
    }

    /// An MPDU of `sequence_control` passed every check: it is the last one
    /// accepted in its sequence space.
    #[inline(always)]
    pub fn accept(&mut self, sequence_control: SequenceControl, tid: Option<Tid>) {
        let (bit, last) = space_mut(&mut self.last_sequence_control, tid);
        *last = sequence_control;
        self.valid |= bit;
    }
}

/// The validity bit and history entry of `tid`'s sequence space: the legacy
/// space (bit 0) for a non-QoS MPDU, else that TID's (bits 1 to 16).
fn space(history: &[SequenceControl; 17], tid: Option<Tid>) -> (u32, &SequenceControl) {
    let [legacy, tids @ ..] = history;
    match tid {
        Some(tid) => (tid_bit(tid), tid.select(tids)),
        None => (1, legacy),
    }
}

/// The mutable entry of [`space`].
fn space_mut(history: &mut [SequenceControl; 17], tid: Option<Tid>) -> (u32, &mut SequenceControl) {
    let [legacy, tids @ ..] = history;
    match tid {
        Some(tid) => (tid_bit(tid), tid.select_mut(tids)),
        None => (1, legacy),
    }
}

/// The validity bit of `tid`: bit `tid + 1`.
const fn tid_bit(tid: Tid) -> u32 {
    // An identifier is at most 15, so the shift is at most 16.
    2_u32 << tid.get()
}

impl Default for RxDuplicateFilter {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests;
