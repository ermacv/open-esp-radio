//! The BlockAck frame, as its recipient reads it.

use std::collections::BTreeMap;

use oer_portable_values_wire::Reader;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_wire::frame::{AddressFields, ControlSubtype, FrameType};
use oer_protocols_ieee80211_wire::{
    block_ack::{BlockAckVariant, frame::BarControlFields},
    qos::Tid,
    sequence::{SequenceControl, SequenceNumber},
};

use crate::pcap::{Records, Refusal};
use crate::radiotap::{self, Fcs};

/// A Compressed BlockAck.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct BlockAck<'a> {
    /// Who sent the frames.
    pub(crate) originator: Eui48,
    /// Who answers for them.
    pub(crate) recipient: Eui48,
    pub(crate) tid: Tid,
    starting: SequenceNumber,
    bitmap: &'a [u8],
}

impl<'a> BlockAck<'a> {
    /// Read the control frame `frame`, whose subtype says BlockAck; none for another variant,
    /// a fragmented one, or a frame that is cut.
    ///
    /// The BA Control field has its Type and TID where BAR Control has them.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 9.3.1.8.1 (the frame and its BA Control field),
    /// 9.3.1.8.2 (the Compressed variant) and Table 9-38 (the bitmap's length by the Fragment
    /// Number subfield: 0 for 8 octets, 4 for 32).
    pub(crate) fn read(frame: &'a [u8]) -> Option<Self> {
        let mut reader = Reader::new(frame);
        // Frame Control and Duration.
        reader.take(4).ok()?;
        let originator = Eui48::read(&mut reader).ok()?;
        let recipient = Eui48::read(&mut reader).ok()?;
        let control = BarControlFields::from_bytes(reader.read().ok()?);
        if control.bar_type() != BlockAckVariant::Compressed {
            return None;
        }
        let starting = SequenceControl::from_bytes(reader.read().ok()?);
        let octets = match starting.fragment().get() {
            0 => 8,
            4 => 32,
            _ => return None,
        };
        Some(Self {
            originator,
            recipient,
            tid: control.tid(),
            starting: SequenceNumber::from_sequence_control(starting),
            bitmap: reader.take(octets).ok()?,
        })
    }

    /// The numbers it acknowledges, in their order.
    pub(crate) fn acknowledged(self) -> impl Iterator<Item = SequenceNumber> {
        self.bitmap
            .iter()
            .flat_map(|octet| (0..8).map(move |bit| octet >> bit & 1 == 1))
            .zip(0_u16..)
            .filter(|(acknowledged, _)| *acknowledged)
            .map(move |(_, after)| self.starting.wrapping_add(after))
    }
}

/// How many BlockAcks `station` answered with in the capture `octets`, by the TID: it has an agreement of each that is here.
/// Those that came damaged are left out.
///
/// # Errors
/// It is no pcap file of radiotap, or it is cut.
pub fn block_acks(octets: &[u8], station: Eui48) -> Result<BTreeMap<u8, u64>, Refusal> {
    let mut answers = BTreeMap::new();
    for record in Records::new(octets)? {
        let record = record?;
        let Some(received) = radiotap::read(record.octets).filter(|one| one.fcs != Fcs::Failed)
        else {
            continue;
        };
        let is_one = AddressFields::parse(received.frame).is_ok_and(|addresses| {
            let control = addresses.control();
            control.kind() == FrameType::Control
                && control.control_subtype() == ControlSubtype::BlockAck
        });
        if let Some(answer) = is_one.then(|| BlockAck::read(received.frame)).flatten()
            && answer.recipient == station
        {
            let count: &mut u64 = answers.entry(answer.tid.get()).or_default();
            *count = count.saturating_add(1);
        }
    }
    Ok(answers)
}
