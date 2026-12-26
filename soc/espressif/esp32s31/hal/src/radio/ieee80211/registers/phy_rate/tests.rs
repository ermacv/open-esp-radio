//! The Wi-Fi-owned PHY words over host memory.

use oer_portable_values_bounded::bits::U32;

use super::NoiseFloor;
use crate::radio::ieee80211::registers::HostWords;

/// The vendor's two roundings of each code, by division: down to a quarter, then to the nearest dBm.
#[test]
fn every_code_of_the_noise_floor_is_rounded_as_the_rom_and_the_blob_do() {
    let dbm = |code| NoiseFloor::of_code(U32::new(code).unwrap()).dbm();
    for code in 0..0x1000_u32 {
        let quarters = (i64::from(code) - 0x1000).div_euclid(4);
        let whole = (quarters + 2).div_euclid(4);
        assert_eq!(i64::from(dbm(code)), whole.max(-128), "{code:#x}");
    }
    // -96 and -92 dBm, and the last code below zero, which rounds to it.
    assert_eq!([0xa00, 0xa40, 0xfff].map(dbm), [-96, -92, 0]);
    // On both sides of a half, which goes up.
    assert_eq!([0xa57, 0xa58].map(dbm), [-91, -90]);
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

/// The floor is the field's, whatever stands in the word above it.
#[test]
fn the_noise_floor_is_read_of_its_field_alone() {
    for (above, dbm) in [(0xffff_f000, -96), (0, -96)] {
        let mut memory = HostWords::filled(above | 0xa00);
        assert_eq!(memory.owners().registers.noise_floor().dbm(), dbm);
    }
    let mut memory = HostWords::filled(u32::MAX);
    assert_eq!(memory.owners().registers.noise_floor().dbm(), 0);
}
