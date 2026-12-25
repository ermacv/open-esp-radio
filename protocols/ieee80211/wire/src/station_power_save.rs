//! Station power-management signalling on the IEEE 802.11 wire.
//!
//! This module constructs the Null Data frame by which an associated station
//! tells its access point that its Power Management mode changed and the
//! legacy PS-Poll control frame used to retrieve one buffered unicast MPDU, and
//! the Null frame by which an access point answers a poll that finds nothing.
//! It owns no timer, retry, sleep, MMIO or executor state. In particular,
//! merely encoding either frame never grants permission to stop the radio:
//! the runtime must retain the corresponding acknowledged exchange.

use crate::data::PeerQos;
use crate::frame::QosControl;
use crate::qos::Tid;
use crate::sequence::SequenceNumber;
use oer_portable_values_bounded::Length;
use oer_protocols_ieee802_wire::Eui48;

/// Length of a legacy Null Data MPDU, excluding the hardware-owned FCS.
pub const STA_NULL_DATA_FRAME_LEN: usize = 24;

const NULL_DATA_TO_DS_FRAME_CONTROL: crate::frame::FrameControlFields =
    crate::frame::FrameControlFields::from_bytes([0x48, 0x01]);

/// Power-management state advertised by a station to its access point.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StaPowerManagement {
    /// The station remains continuously available to receive frames.
    Active,
    /// The access point must buffer traffic while the station sleeps.
    PowerSave,
}

/// Complete inputs for one station-originated legacy Null Data frame.
///
/// The address geometry is fixed by the To-DS data-frame form: Address 1 and
/// Address 3 are the BSSID, while Address 2 is the station transmitter.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StaNullDataFrame {
    pub station_address: Eui48,
    pub bssid: Eui48,
    pub sequence_number: SequenceNumber,
    pub power_management: StaPowerManagement,
}

impl StaNullDataFrame {
    /// The MPDU without its FCS.
    ///
    /// This is the same standard frame shape exposed by Linux mac80211's
    /// `ieee80211_nullfunc_get`: Data/NullFunc + ToDS, BSSID/STA/BSSID address
    /// geometry, with the caller selecting the Power Management bit.
    pub fn to_bytes(self) -> [u8; STA_NULL_DATA_FRAME_LEN] {
        let mut frame = [0; STA_NULL_DATA_FRAME_LEN];
        let frame_control = NULL_DATA_TO_DS_FRAME_CONTROL.with_power_management(matches!(
            self.power_management,
            StaPowerManagement::PowerSave
        ));
        crate::encoding::write_array::<0, _, _>(&mut frame, &frame_control.to_bytes());
        crate::encoding::write_array::<4, _, _>(&mut frame, &self.bssid.octets());
        crate::encoding::write_array::<10, _, _>(&mut frame, &self.station_address.octets());
        crate::encoding::write_array::<16, _, _>(&mut frame, &self.bssid.octets());
        crate::encoding::write_array::<22, _, _>(
            &mut frame,
            &self.sequence_number.sequence_control().to_bytes(),
        );
        frame
    }
}

/// The longest [`ApNullFrame`].
pub const AP_NULL_FRAME_CAPACITY: usize = STA_NULL_DATA_FRAME_LEN + QOS_CONTROL_LEN;
const QOS_CONTROL_LEN: usize = 2;

/// A Null of an access point's to one of its clients: no data, and the header alone says whether
/// more waits. A QoS Null to a client that has QoS, of the highest priority.
///
/// SOURCE: IEEE Std 802.11-2024, 9.2.4.5 (QoS Control), 9.3.2.1 (Data frames, the addresses of a
/// frame from the DS).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ApNullFrame {
    pub client: Eui48,
    pub bssid: Eui48,
    pub sequence_number: SequenceNumber,
    pub qos: PeerQos,
}

impl ApNullFrame {
    /// The MPDU without its FCS, and its length.
    pub fn to_bytes(self) -> ([u8; AP_NULL_FRAME_CAPACITY], Length<AP_NULL_FRAME_CAPACITY>) {
        let mut frame = [0; AP_NULL_FRAME_CAPACITY];
        let control = NULL_DATA_TO_DS_FRAME_CONTROL
            .with_to_ds_bit(false)
            .with_from_ds_bit(true)
            .with_qos(self.qos == PeerQos::Qos);
        crate::encoding::write_array::<0, _, _>(&mut frame, &control.to_bytes());
        crate::encoding::write_array::<4, _, _>(&mut frame, &self.client.octets());
        crate::encoding::write_array::<10, _, _>(&mut frame, &self.bssid.octets());
        crate::encoding::write_array::<16, _, _>(&mut frame, &self.bssid.octets());
        crate::encoding::write_array::<22, _, _>(
            &mut frame,
            &self.sequence_number.sequence_control().to_bytes(),
        );
        match self.qos {
            PeerQos::NonQos => (frame, Length::constant::<STA_NULL_DATA_FRAME_LEN>()),
            PeerQos::Qos => {
                let control =
                    QosControl::from_bytes([0; QOS_CONTROL_LEN]).with_tid(Tid::constant::<7>());
                crate::encoding::write_array::<24, _, _>(&mut frame, &control.to_bytes());
                (frame, Length::constant::<AP_NULL_FRAME_CAPACITY>())
            }
        }
    }
}

#[cfg(test)]
mod tests;
