use super::*;
use crate::sequence::seq;
use std::vec::Vec;

const STATION: [u8; 6] = [2, 3, 4, 5, 6, 7];
const BSSID: [u8; 6] = [0x20, 0x21, 0x22, 0x23, 0x24, 0x25];

/// The octets of the station's Null.
fn null(power_management: StaPowerManagement, qos: PeerQos) -> Vec<u8> {
    null_saying(power_management, qos, QueueSaid::NoTxopAsked)
}

fn null_saying(power_management: StaPowerManagement, qos: PeerQos, queue: QueueSaid) -> Vec<u8> {
    let frame = StaNullFrame {
        station_address: Eui48::new(STATION),
        bssid: Eui48::new(BSSID),
        sequence_number: seq(0x123),
        power_management,
        qos,
        queue,
    };
    let (octets, length) = frame.to_bytes();
    length.prefix(&octets).to_vec()
}

#[test]
fn a_stations_null_is_to_the_ds_and_of_its_access_points_qos() {
    let mut expected = std::vec![0x48, 0x01, 0, 0];
    expected.extend(BSSID);
    expected.extend(STATION);
    expected.extend(BSSID);
    expected.extend([0x30, 0x12]);
    assert_eq!(null(StaPowerManagement::Active, PeerQos::NonQos), expected);
    expected[0] = 0xc8;
    expected.extend([7, 0]);
    assert_eq!(null(StaPowerManagement::Active, PeerQos::Qos), expected);
}

/// To an HE access point the size of the queue is unknown, and a Null without QoS has no place for it.
#[test]
fn a_qos_null_to_an_he_access_point_says_an_unknown_queue() {
    let to_he = |qos| null_saying(StaPowerManagement::Active, qos, QueueSaid::Unknown);
    let mut expected = null(StaPowerManagement::Active, PeerQos::Qos);
    expected[24..].copy_from_slice(&[0x17, 0xff]);
    assert_eq!(to_he(PeerQos::Qos), expected);
    let without = null(StaPowerManagement::Active, PeerQos::NonQos);
    assert_eq!(to_he(PeerQos::NonQos), without);
}

#[test]
fn power_save_changes_only_the_power_management_bit() {
    for qos in [PeerQos::NonQos, PeerQos::Qos] {
        let mut active = null(StaPowerManagement::Active, qos);
        active[1] |= 0x10;
        assert_eq!(null(StaPowerManagement::PowerSave, qos), active);
    }
}

#[test]
fn an_access_points_null_is_from_the_ds_and_of_its_clients_qos() {
    let null = |qos| {
        let frame = ApNullFrame {
            client: Eui48::new([4; 6]),
            bssid: Eui48::new([2; 6]),
            sequence_number: SequenceNumber::new(7).unwrap(),
            qos,
        };
        let (octets, length) = frame.to_bytes();
        length.prefix(&octets).to_vec()
    };
    let mut expected = std::vec![0x48, 0x02, 0, 0];
    expected.extend([4; 6]);
    expected.extend([2; 12]);
    expected.extend([0x70, 0]);
    assert_eq!(null(PeerQos::NonQos), expected);
    expected[0] = 0xc8;
    expected.extend([7, 0]);
    assert_eq!(null(PeerQos::Qos), expected);
}
