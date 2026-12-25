//! What a port shows: its link, and a received frame.

use crate::{FrameLengthError, LinkState};
use oer_protocols_ieee802_wire::{EtherType, Eui48};

/// The publication epoch changes on a new association, not on channel absences.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LinkSnapshot {
    pub state: LinkState,
    pub epoch: u64,
}

impl LinkSnapshot {
    pub const DOWN: Self = Self {
        state: LinkState::Down,
        epoch: 0,
    };
}

/// A borrowed view of an owned Ethernet-II frame, excluding the FCS.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EthernetFrameView<'a> {
    pub destination: Eui48,
    pub source: Eui48,
    pub ether_type: EtherType,
    pub payload: &'a [u8],
}

/// Storage stays with the concrete frame owner. A view borrows it only, and
/// the owner alone reaches its bytes, so a view takes it exclusively.
pub trait EthernetFrame {
    fn view(&mut self) -> Result<EthernetFrameView<'_>, FrameLengthError>;
}

/// Why a device copied a received frame instead of lending its buffer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CopyReason {
    /// The frame's form: its buffer carried more than this frame, such as
    /// several MSDUs, or a frame the device also hands elsewhere, or a
    /// device that lends no buffer at all.
    Format,
    /// The device would have lent the buffer and could not: it was out of
    /// lending room or stopping.
    Pressure,
}
