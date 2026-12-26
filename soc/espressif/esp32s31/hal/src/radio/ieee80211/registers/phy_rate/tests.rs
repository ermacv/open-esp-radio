//! The Wi-Fi-owned PHY words over host memory.

use super::{NoiseFloor, decode_noise_floor_quarter_db};
use crate::radio::ieee80211::registers::HostWords;

#[test]
fn noise_floor_decodes_like_the_rom_and_the_blob() {
    // Code 0x000 is -0x1000 sixteenths of a dB.
    assert_eq!(decode_noise_floor_quarter_db(0), -0x400);
    assert_eq!(decode_noise_floor_quarter_db(0xfff), -1);
    let dbm = |quarter_db| NoiseFloor::of_quarter_db(quarter_db).dbm();
    assert_eq!(dbm(-370), -92);
    assert_eq!(dbm(-384), -96);
    // To the nearest: a half goes up.
    assert_eq!((dbm(-363), dbm(-362)), (-91, -90));
    // The field's least is under what an octet holds, and never a high floor.
    assert_eq!((dbm(-512), dbm(-0x400)), (i8::MIN, i8::MIN));
}

#[test]
fn low_rate_path_switches_all_three_edges() {
    let mut memory = HostWords::filled(0);
    memory
        .owners()
        .registers
        .configure_phy_low_rate(crate::types::PhyLowRate::Enabled);
    {
        let owners = memory.owners();
        let rate = &owners.registers.baseband_rx;
        assert_eq!(
            rate.read_low_rate_primary_control().low_rate_enable_first(),
            crate::types::PhyLowRate::Enabled
        );
        assert_eq!(
            rate.read_low_rate_primary_control()
                .low_rate_enable_second(),
            crate::types::PhyLowRate::Enabled
        );
        assert_eq!(
            rate.read_low_rate_secondary_control().low_rate_enable(),
            crate::types::PhyLowRate::Enabled
        );
    }
    let enabled = memory.clone();
    memory
        .owners()
        .registers
        .configure_phy_low_rate(crate::types::PhyLowRate::Disabled);
    assert_eq!(enabled.changes(&memory).len(), 2);
    assert_eq!(memory, HostWords::filled(0));
}

#[test]
fn noise_floor_snapshot_reads_the_measurement_code() {
    let memory = HostWords::filled(u32::MAX);
    let mut memory = memory;
    let owners = memory.owners();
    assert_eq!(owners.registers.noise_floor_snapshot(), (0xfff, -1));
    assert_eq!(owners.registers.noise_floor().dbm(), 0);
}
