//! CCMP packet-number allocation and receive replay owners.

#[cfg(test)]
use oer_protocols_ieee80211_wire::ccmp::CCMP_PACKET_NUMBER_MAX;
use oer_protocols_ieee80211_wire::qos::Tid;

use crate::packet_number::{PacketNumberCandidate, PacketNumberFrontier, advance};

use oer_protocols_ieee80211_wire::ccmp::CcmpPacketNumber;

/// A lane a TID.
pub const CCMP_REPLAY_LANE_COUNT: usize = 16;

/// The 48-bit transmit PN space of one key is used up.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CcmpTxPacketNumberError {
    /// The next PN would exceed
    /// [`CCMP_PACKET_NUMBER_MAX`](oer_protocols_ieee80211_wire::ccmp::CCMP_PACKET_NUMBER_MAX); the key must be
    /// replaced.
    Exhausted,
}

/// The unique allocator of one installed key's transmit packet numbers.
///
/// A new key has emitted no PN; its first MPDU carries one, and each after it one more (IEEE Std
/// 802.11-2020, 12.5.3.3.2). Each call
/// hands out the next PN exactly once, so a retransmission of the same MPDU
/// reuses the header it was first encoded with instead of allocating again.
/// Once [`CCMP_PACKET_NUMBER_MAX`](oer_protocols_ieee80211_wire::ccmp::CCMP_PACKET_NUMBER_MAX) could be exceeded, every later call fails
/// without wrapping or changing state.
#[derive(Debug, Eq, PartialEq)]
pub struct CcmpTxPacketNumber {
    last: CcmpPacketNumber,
}

impl CcmpTxPacketNumber {
    /// The numbers of a key as it is installed, which protected nothing yet.
    /// They live with the installation: a key installed again under fresh
    /// numbers would repeat a nonce.
    pub const fn of_new_key() -> Self {
        Self {
            last: CcmpPacketNumber::ZERO,
        }
    }

    /// An allocator whose last handed-out PN is `last`: the next MPDU
    /// carries the one after it. A key whose counter lives on across an owner
    /// change continues from its last PN this way.
    #[cfg(test)]
    const fn continuing_after(last: CcmpPacketNumber) -> Self {
        Self { last }
    }

    /// Every number is spent, for the suite of a crate above that asks what a
    /// key does then. Nothing can be drawn after it, so it repeats no number.
    #[cfg(feature = "test-support")]
    pub const fn exhaust(&mut self) {
        use oer_protocols_ieee80211_wire::ccmp::CCMP_PACKET_NUMBER_MAX;
        const LAST: CcmpPacketNumber = match CcmpPacketNumber::new(CCMP_PACKET_NUMBER_MAX) {
            Some(last) => last,
            None => panic!("the largest packet number fits its field"),
        };
        self.last = LAST;
    }

    /// The last PN handed out; zero before the first.
    pub const fn last(&self) -> CcmpPacketNumber {
        self.last
    }

    /// Whether [`Self::allocate`] hands out a PN now: read only, nothing is
    /// drawn, so a caller checks it before it changes anything else of the
    /// MPDU it numbers.
    pub fn available(&self) -> bool {
        advance(self.last, 1).is_ok()
    }

    /// Hand out the PN of the next MPDU this key protects: the one door that
    /// spends a number.
    ///
    /// # Errors
    ///
    /// The key's numbers are spent; nothing was handed out.
    pub fn allocate(&mut self) -> Result<CcmpPacketNumber, CcmpTxPacketNumberError> {
        let next = advance(self.last, 1).map_err(|_| CcmpTxPacketNumberError::Exhausted)?;
        self.last = next;
        Ok(next)
    }
}

/// One strictly increasing receive packet-number frontier: a lane of a
/// pairwise or group key, the management frames of one association, or an
/// ESP-NOW peer's key.
///
/// A packet number is admitted only above the highest one already accepted
/// (IEEE Std 802.11-2020 12.5.3.4.4, PN and replay detection); a repeated or
/// earlier number is refused without changing the frontier. A new key starts
/// a new frontier from its receive sequence, so a frontier never moves back.
#[derive(Debug, Eq, PartialEq)]
pub struct CcmpReplayFrontier {
    frontier: PacketNumberFrontier<CcmpPacketNumber>,
}

impl CcmpReplayFrontier {
    /// A frontier whose highest accepted packet number is `initial`.
    pub const fn new(initial: CcmpPacketNumber) -> Self {
        Self {
            frontier: PacketNumberFrontier::new(initial),
        }
    }

    /// Check `packet_number` and lend this frontier until commit or
    /// cancellation. The borrow prevents replacement, removal and a second
    /// concurrent admission; no unbound candidate or revision counter is
    /// needed.
    pub fn prepare(
        &mut self,
        packet_number: CcmpPacketNumber,
    ) -> Result<CcmpReplayCandidate<'_>, CcmpReplayed> {
        Ok(CcmpReplayCandidate {
            candidate: self
                .frontier
                .prepare(packet_number)
                .map_err(|replayed| CcmpReplayed {
                    packet_number: replayed.packet_number,
                    highest: replayed.highest,
                })?,
        })
    }

    /// Check and advance at once, for a frame published as soon as it is
    /// authenticated.
    pub fn commit_immediate(
        &mut self,
        packet_number: CcmpPacketNumber,
    ) -> Result<(), CcmpReplayed> {
        self.prepare(packet_number)?.commit();
        Ok(())
    }

    /// The highest accepted packet number.
    pub const fn highest(&self) -> CcmpPacketNumber {
        self.frontier.highest()
    }
}

impl Default for CcmpReplayFrontier {
    fn default() -> Self {
        Self::new(CcmpPacketNumber::ZERO)
    }
}

/// A packet number that does not exceed its frontier.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CcmpReplayed {
    /// The refused packet number.
    pub packet_number: CcmpPacketNumber,
    /// The highest packet number the frontier had accepted.
    pub highest: CcmpPacketNumber,
}

/// A checked packet number holding its exact replay frontier exclusively.
/// It cannot be copied, transferred to another key/association, or retained
/// across replacement of the borrowed key state. Dropping it cancels the
/// check without advancing the frontier.
#[derive(Debug)]
#[must_use = "commit before publication, or drop to cancel admission"]
pub struct CcmpReplayCandidate<'a> {
    candidate: PacketNumberCandidate<'a, CcmpPacketNumber>,
}

impl CcmpReplayCandidate<'_> {
    /// The already checked packet number.
    pub const fn packet_number(&self) -> CcmpPacketNumber {
        self.candidate.packet_number()
    }
    /// Publish once, advancing only the originally borrowed frontier.
    /// No other check or key replacement can have made this token stale.
    pub fn commit(self) {
        self.candidate.commit();
    }
}

/// A [`CcmpReplayCandidate`] of one lane of a key's receive frontiers.
#[derive(Debug)]
#[must_use = "commit before publication, or drop to cancel admission"]
pub struct CcmpRxReplayCandidate<'a> {
    candidate: CcmpReplayCandidate<'a>,
    lane: Tid,
}

impl CcmpRxReplayCandidate<'_> {
    /// The lane it was admitted to: its TID, or TID 0 for a frame without QoS.
    pub const fn lane(&self) -> Tid {
        self.lane
    }
    /// The already checked packet number.
    pub const fn packet_number(&self) -> CcmpPacketNumber {
        self.candidate.packet_number()
    }
    /// Publish once, advancing only the originally borrowed lane.
    pub fn commit(self) {
        self.candidate.commit();
    }
}

/// Per-key CCMP receive frontiers, a lane a TID. A non-QoS data frame counts in TID 0's (IEEE Std
/// 802.11-2024, 12.5.2.4.4, note 3).
///
/// This is deliberately not a sliding arrival-order window. The 802.11
/// sequence-space owner must first release frames in order within each TID;
/// only then is a strictly increasing CCMP PN meaningful. Separate lanes keep
/// unrelated access categories from rejecting each other's valid PNs.
#[derive(Debug, Eq, PartialEq)]
pub struct CcmpRxReplayState {
    lanes: [CcmpReplayFrontier; CCMP_REPLAY_LANE_COUNT],
}

impl CcmpRxReplayState {
    /// Each lane's highest is `initial`.
    pub fn new(initial: CcmpPacketNumber) -> Self {
        Self {
            lanes: core::array::from_fn(|_| CcmpReplayFrontier::new(initial)),
        }
    }

    /// Every packet number up to `used` was used by the sender: a lane whose highest is below
    /// it goes up to it, and none goes back.
    pub fn raise(&mut self, used: CcmpPacketNumber) {
        for lane in &mut self.lanes {
            if lane.highest() < used {
                *lane = CcmpReplayFrontier::new(used);
            }
        }
    }

    /// Check one lane and lend its frontier until commit or cancellation.
    pub fn prepare(
        &mut self,
        lane: Tid,
        packet_number: CcmpPacketNumber,
    ) -> Result<CcmpRxReplayCandidate<'_>, CcmpReplayError> {
        let candidate = lane.select_mut(&mut self.lanes).prepare(packet_number)?;
        Ok(CcmpRxReplayCandidate { candidate, lane })
    }

    /// Check and advance the authenticated packet number under the same
    /// exclusive replay owner, before publishing the frame to its consumer.
    #[inline(always)]
    pub fn commit_immediate(
        &mut self,
        lane: Tid,
        packet_number: CcmpPacketNumber,
    ) -> Result<(), CcmpReplayError> {
        self.prepare(lane, packet_number)?.commit();
        Ok(())
    }

    pub const fn highest(&self, lane: Tid) -> CcmpPacketNumber {
        lane.select(&self.lanes).highest()
    }
}

impl Default for CcmpRxReplayState {
    fn default() -> Self {
        Self::new(CcmpPacketNumber::ZERO)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CcmpReplayError {
    Replayed {
        packet_number: CcmpPacketNumber,
        highest: CcmpPacketNumber,
    },
}

impl From<CcmpReplayed> for CcmpReplayError {
    fn from(
        CcmpReplayed {
            packet_number,
            highest,
        }: CcmpReplayed,
    ) -> Self {
        Self::Replayed {
            packet_number,
            highest,
        }
    }
}

#[cfg(test)]
mod tests;
