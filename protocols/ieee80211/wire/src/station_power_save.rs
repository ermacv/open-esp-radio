//! Station power-management signalling on the IEEE 802.11 wire.
//!
//! This module constructs the Null Data frame by which an associated station
//! tells its access point that its Power Management mode changed and the
//! legacy PS-Poll control frame used to retrieve one buffered unicast MPDU, and
//! the Null frame by which an access point answers a poll that finds nothing.
//! It owns no timer, retry, sleep, MMIO or executor state. In particular,
//! merely encoding either frame never grants permission to stop the radio:
//! the runtime must retain the corresponding acknowledged exchange.

use crate::data::{IEEE80211_LEGACY_DATA_HEADER_LEN, IEEE80211_QOS_DATA_HEADER_LEN, PeerQos};
use crate::frame::{FrameControlFields, QosControl, QueueSaid};
use crate::qos::Tid;
use crate::sequence::SequenceNumber;
use oer_portable_values_bounded::Length;
use oer_protocols_ieee802_wire::Eui48;

/// The longest Null, without its FCS.
pub const NULL_FRAME_CAPACITY: usize = IEEE80211_QOS_DATA_HEADER_LEN;

/// Data, subtype Null, every flag clear.
const NULL_FRAME_CONTROL: FrameControlFields = FrameControlFields::from_bytes([0x48, 0x00]);

/// Power-management state advertised by a station to its access point.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StaPowerManagement {
    /// The station remains continuously available to receive frames.
    Active,
    /// The access point must buffer traffic while the station sleeps.
    PowerSave,
}

/// A Null of a station's to its access point: no data, and its header says whether the station
/// sleeps.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StaNullFrame {
    pub station_address: Eui48,
    pub bssid: Eui48,
    pub sequence_number: SequenceNumber,
    pub power_management: StaPowerManagement,
    /// Whether the access point has QoS.
    pub qos: PeerQos,
    /// What a QoS Null says of the queue.
    pub queue: QueueSaid,
}

impl StaNullFrame {
    /// The MPDU without its FCS, and its length.
    pub fn to_bytes(self) -> ([u8; NULL_FRAME_CAPACITY], Length<NULL_FRAME_CAPACITY>) {
        null_frame(
            NULL_FRAME_CONTROL
                .with_to_ds_bit(true)
                .with_power_management(self.power_management == StaPowerManagement::PowerSave),
            [self.bssid, self.station_address, self.bssid],
            self.sequence_number,
            (self.qos, self.queue),
        )
    }
}

/// A Null of an access point's to one of its clients: no data, and the header alone says whether
/// more waits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ApNullFrame {
    pub client: Eui48,
    pub bssid: Eui48,
    pub sequence_number: SequenceNumber,
    /// Whether the client has QoS.
    pub qos: PeerQos,
}

impl ApNullFrame {
    /// The MPDU without its FCS, and its length.
    pub fn to_bytes(self) -> ([u8; NULL_FRAME_CAPACITY], Length<NULL_FRAME_CAPACITY>) {
        null_frame(
            NULL_FRAME_CONTROL.with_from_ds_bit(true),
            [self.client, self.bssid, self.bssid],
            self.sequence_number,
            (self.qos, QueueSaid::NoTxopAsked),
        )
    }
}

/// A Null to one peer: a QoS Null of the highest priority to one that has QoS, which is to be sent
/// no other (IEEE Std 802.11-2024, 10.2.3.2).
///
/// SOURCE: IEEE Std 802.11-2024, 9.2.4.5 (QoS Control field), 9.3.2.1 (Data frames: the addresses by
/// To DS and From DS).
fn null_frame(
    control: FrameControlFields,
    [receiver, transmitter, third]: [Eui48; 3],
    sequence_number: SequenceNumber,
    (qos, queue): (PeerQos, QueueSaid),
) -> ([u8; NULL_FRAME_CAPACITY], Length<NULL_FRAME_CAPACITY>) {
    let mut frame = [0; NULL_FRAME_CAPACITY];
    let control = control.with_qos(qos == PeerQos::Qos);
    crate::encoding::write_array::<0, _, _>(&mut frame, &control.to_bytes());
    crate::encoding::write_array::<4, _, _>(&mut frame, &receiver.octets());
    crate::encoding::write_array::<10, _, _>(&mut frame, &transmitter.octets());
    crate::encoding::write_array::<16, _, _>(&mut frame, &third.octets());
    crate::encoding::write_array::<22, _, _>(
        &mut frame,
        &sequence_number.sequence_control().to_bytes(),
    );
    match qos {
        PeerQos::NonQos => (
            frame,
            Length::constant::<IEEE80211_LEGACY_DATA_HEADER_LEN>(),
        ),
        PeerQos::Qos => {
            let control = QosControl::from_bytes([0; 2])
                .with_tid(Tid::constant::<7>())
                .saying(queue);
            crate::encoding::write_array::<24, _, _>(&mut frame, &control.to_bytes());
            (frame, Length::constant::<NULL_FRAME_CAPACITY>())
        }
    }
}

#[cfg(test)]
mod tests;
