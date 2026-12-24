use super::*;
use crate::sequence::seq;

const STATION: [u8; 6] = [2, 3, 4, 5, 6, 7];
const BSSID: [u8; 6] = [0x20, 0x21, 0x22, 0x23, 0x24, 0x25];

fn frame(power_management: StaPowerManagement) -> StaNullDataFrame {
    StaNullDataFrame {
        station_address: Eui48::new(STATION),
        bssid: Eui48::new(BSSID),
        sequence_number: seq(0x123),
        power_management,
    }
}

#[test]
fn active_null_data_has_exact_to_ds_address_geometry() {
    let output = frame(StaPowerManagement::Active).to_bytes();
    assert_eq!(u16::from_le_bytes(output[0..2].try_into().unwrap()), 0x0148);
    assert_eq!(&output[2..4], &[0, 0]);
    assert_eq!(&output[4..10], &BSSID);
    assert_eq!(&output[10..16], &STATION);
    assert_eq!(&output[16..22], &BSSID);
    assert_eq!(&output[22..24], &0x1230_u16.to_le_bytes());
}

#[test]
fn power_save_changes_only_the_power_management_bit() {
    let mut active = frame(StaPowerManagement::Active).to_bytes();
    let sleeping = frame(StaPowerManagement::PowerSave).to_bytes();

    assert_eq!(
        u16::from_le_bytes(sleeping[0..2].try_into().unwrap()),
        0x1148
    );
    active[1] |= 0x10;
    assert_eq!(sleeping, active);
}
