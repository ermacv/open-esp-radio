//! Block Ack negotiation and receive reorder owners.

use oer_protocols_ieee80211_contracts_lower_mac::BlockAckReport;
use oer_protocols_ieee80211_wire::block_ack::{BlockAckAction, parse_block_ack_action};
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;

use crate::sequence::SequenceSpace;

/// What a BlockAck tells of the frames that were sent under its agreement.
///
/// SOURCE: IEEE Std 802.11-2024, 10.25.6.8 (the originator changes the status of what it has in its
/// transmit buffer, inside its window).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Told {
    /// It is of them.
    OfThem(BlockAckReport),
    /// Its window begins at this number, past the one behind the newest that was sent. No frame of
    /// ours moved it there: it says nothing of ours, and its recipient drops them as old. A
    /// BlockAckReq in our name does it, which nothing protects.
    Past(SequenceNumber),
}

impl Told {
    /// What `report` tells where `newest` is the newest number that went.
    pub fn of(report: BlockAckReport, newest: SequenceNumber) -> Self {
        if newest.wrapping_add(1).precedes(report.start_sequence) {
            Self::Past(report.start_sequence)
        } else {
            Self::OfThem(report)
        }
    }

    /// What of the frame `sequence`, which went, is told.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 10.25.6.8. A number before the start keeps its status: the start is
    /// where the recipient's scoreboard begins, which may lie past frames that it did not receive, while
    /// its reorder waits for them yet.
    ///
    /// SOURCE(esp32s31): the vendor sends such a frame again too, `libpp.a[pp.o]::ppResortTxAMPDU`.
    pub const fn of_frame(self, sequence: SequenceNumber) -> Fate {
        let Self::OfThem(report) = self else {
            return Fate::Missed;
        };
        let distance = report.start_sequence.forward_distance(sequence);
        if distance >= BlockAckReport::BITMAP_BITS {
            Fate::NotTold
        } else if report.bitmap & (1_u64 << distance) != 0 {
            Fate::Delivered
        } else {
            Fate::Missed
        }
    }
}

/// What a BlockAck tells of one frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fate {
    Delivered,
    /// Its bit is not set, or the BlockAck is of no frame of ours.
    Missed,
    /// Its number lies outside the bitmap, before its start: it goes again as one that was missed.
    NotTold,
}

/// The numbers that a BlockAck acknowledged before a frame of them went: its recipient keeps bits of
/// what it received long ago. The same bits would tell a lost frame of these numbers as delivered.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EarlyBits {
    /// The last of them; the first is behind the newest that went.
    pub last: SequenceNumber,
    /// How many bits are set.
    pub count: u8,
}

impl EarlyBits {
    /// Those of `report` behind `newest`, the newest number that went; `None` where it has none.
    pub fn of(report: BlockAckReport, newest: SequenceNumber) -> Option<Self> {
        let first = report
            .start_sequence
            .forward_distance(newest.wrapping_add(1));
        let set =
            (first..BlockAckReport::BITMAP_BITS).filter(|at| report.bitmap & (1_u64 << at) != 0);
        set.fold(None, |before: Option<Self>, at| {
            Some(Self {
                last: report.start_sequence.wrapping_add(at),
                count: before.map_or(0, |before| before.count).saturating_add(1),
            })
        })
    }
}

pub mod banks;
pub mod originator;
pub mod recipient;
pub mod reorder;
pub mod session;

pub use banks::{
    AddbaOutcome, AgreementStop, BankShare, RX_BLOCK_ACK_WINDOW, ReorderCause, RxAgreements,
    RxArrival, RxBlockAckEvent, RxBlockAckReply, RxBlockAckRoom, RxBlockAckStorage,
    RxBlockAckTypes, RxDisposition, RxLane, RxOffer, RxReplyOwed, WindowFits,
};
pub use originator::{
    DialogTokenSequence, TX_BLOCK_ACK_MAX_TIDS, TxBlockAckEnded, TxBlockAckOriginator,
    TxBlockAckOriginatorConfig, TxBlockAckOriginatorError, TxBlockAckOriginatorPolicy,
    TxBlockAckOriginatorResponse, TxBlockAckResponseDisposition, TxBlockAckRetry, TxNotQueued,
};
pub use recipient::{
    AddbaResponse, AddbaStatus, AdmittedFrame, Age, AmsduInAmpdu, Arrival, Carried, RxAddbaRequest,
    RxBlockAckError, RxBlockAckNegotiation, RxBlockAckSession,
};
pub use reorder::{
    AdmittedMpdu, MAX_RX_REORDER_WINDOW, Passage, Received, RxReorderBuffer, RxReorderError,
    RxReorderMoved, RxReorderMpdu, Stay,
};
pub use session::{
    AddbaRequest, AgreementAsk, MAX_TX_BLOCK_ACK_WINDOW, OperationalTxBlockAck, TxBlockAckAlarm,
    TxBlockAckAlarmed, TxBlockAckConfig, TxBlockAckError, TxBlockAckResponse, TxBlockAckSession,
};

#[cfg(test)]
mod tests;
