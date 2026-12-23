use super::*;
use oer_protocols_ieee80211_contracts_lower_mac::{
    ChannelContextId, MacRxMetadata, MonitorTapPoint,
};

#[test]
fn bounded_filter_combines_type_rssi_and_address_without_payload_matching() {
    let selected = [0x02, 1, 2, 3, 4, 5];
    let mut bytes = [0_u8; 32];
    bytes[0] = 0x08; // data
    bytes[4..10].copy_from_slice(&selected);
    let frame = MonitorFrame::<()> {
        tap: MonitorTapPoint::Normalized,
        channel_context: ChannelContextId::PRIMARY,
        bytes: &bytes,
        metadata: MacRxMetadata {
            rssi_dbm: RxEvidence::HardwareObserved(oer_protocols_ieee80211_wire::power::Dbm::new(
                -51,
            )),
            ..MacRxMetadata::unavailable()
        },
        logical_length: bytes.len(),
    };
    let filter = MonitorFilter::all()
        .frame_types(MonitorFrameType::Data.set())
        .minimum_rssi(oer_protocols_ieee80211_wire::power::Dbm::new(-60))
        .any_address(Eui48::new(selected));

    assert!(filter.accepts(&frame));
    assert!(
        !filter
            .minimum_rssi(oer_protocols_ieee80211_wire::power::Dbm::new(-40))
            .accepts(&frame)
    );
    assert!(
        !filter
            .frame_types(MonitorFrameType::Management.set())
            .accepts(&frame)
    );

    let mut four_address_bytes = bytes;
    four_address_bytes[4..10].fill(0);
    four_address_bytes[24..30].copy_from_slice(&selected);
    assert!(!filter.accepts(&MonitorFrame {
        bytes: &four_address_bytes,
        ..frame
    }));
    four_address_bytes[1] = 0x03;
    assert!(filter.accepts(&MonitorFrame {
        bytes: &four_address_bytes,
        ..frame
    }));
}

#[test]
fn qos_control_and_payload_of_a_three_address_frame_are_no_address4() {
    let selected = [0x02, 1, 2, 3, 4, 5];
    // QoS Data, From DS: QoS Control at 24..26, then the body.
    let mut bytes = [0_u8; 40];
    bytes[..2].copy_from_slice(&[0x88, 0x02]);
    bytes[24..30].copy_from_slice(&selected);
    let frame = MonitorFrame::<()> {
        tap: MonitorTapPoint::Normalized,
        channel_context: ChannelContextId::PRIMARY,
        bytes: &bytes,
        metadata: MacRxMetadata::unavailable(),
        logical_length: bytes.len(),
    };
    let filter = MonitorFilter::all().any_address(Eui48::new(selected));
    assert!(!filter.accepts(&frame));
    // An Ack holds only its RA: octets after it are not a TA.
    let mut ack = [0_u8; 16];
    ack[..2].copy_from_slice(&[0xd4, 0x00]);
    ack[10..16].copy_from_slice(&selected);
    assert!(!filter.accepts(&MonitorFrame {
        bytes: &ack,
        ..frame
    }));
    // An RTS holds its TA there.
    ack[0] = 0xb4;
    assert!(filter.accepts(&MonitorFrame {
        bytes: &ack,
        ..frame
    }));
    // So do a Trigger and an NDP Announcement.
    for frame_control in [0x24, 0x54] {
        ack[0] = frame_control;
        assert!(filter.accepts(&MonitorFrame {
            bytes: &ack,
            ..frame
        }));
    }
    // A Control Frame Extension's layout is not interpreted: no match.
    ack[0] = 0x64;
    assert!(!filter.accepts(&MonitorFrame {
        bytes: &ack,
        ..frame
    }));
}

#[test]
fn unavailable_rssi_does_not_satisfy_a_threshold() {
    let bytes = [
        0x80_u8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ];
    let frame = MonitorFrame::<()> {
        tap: MonitorTapPoint::Normalized,
        channel_context: ChannelContextId::PRIMARY,
        bytes: &bytes,
        metadata: MacRxMetadata::unavailable(),
        logical_length: bytes.len(),
    };

    assert!(
        !MonitorFilter::all()
            .minimum_rssi(oer_protocols_ieee80211_wire::power::Dbm::new(-100))
            .accepts(&frame)
    );
}
