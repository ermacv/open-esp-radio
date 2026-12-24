//! The BlockAck frame, as its recipient reads it.

use oer_portable_values_wire::Reader;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_wire::{
    block_ack::frame::BarControlFields,
    qos::Tid,
    sequence::{SequenceControl, SequenceNumber},
};

/// BA Type of a Compressed BlockAck.
///
/// SOURCE: IEEE Std 802.11ax-2021, 9.3.1.8.1, Table 9-28 (BlockAck frame variant encoding).
const COMPRESSED: u8 = 2;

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
    /// SOURCE: IEEE Std 802.11ax-2021, 9.3.1.8.1 (the frame and its BA Control field),
    /// 9.3.1.8.2 (the Compressed variant) and Table 9-30a (the bitmap's length by the Fragment
    /// Number subfield: 0 for 8 octets, 4 for 32).
    pub(crate) fn read(frame: &'a [u8]) -> Option<Self> {
        let mut reader = Reader::new(frame);
        // Frame Control and Duration.
        reader.take(4).ok()?;
        let originator = Eui48::read(&mut reader).ok()?;
        let recipient = Eui48::read(&mut reader).ok()?;
        let control = BarControlFields::from_bytes(reader.read().ok()?);
        if control.bar_type() != COMPRESSED {
            return None;
        }
        let starting = SequenceControl::from_bytes(reader.read().ok()?);
        let octets = match starting.fragment() {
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
