//! The ESP32-S31 table through the chip-neutral accounting: each module has
//! its vendor dependency edges, lowest first, at its counts' boundaries.

use std::vec::Vec;

use oer_chips_family_radio_modem_clock::DependencySet;

use super::*;

/// The IEEE 802.15.4 module set, low bit first.
const IEEE802154_EDGES: [Dependency; 7] = [
    Dependency(crate::power::clock::ChipDependency::Pll160AndModemSource),
    Dependency(crate::power::clock::ChipDependency::Coexistence),
    Dependency(crate::power::clock::ChipDependency::WifiBb80x1),
    Dependency(crate::power::clock::ChipDependency::Etm),
    Dependency(crate::power::clock::ChipDependency::BtApbAndSecurity),
    Dependency(crate::power::clock::ChipDependency::BtIeee802154CommonBaseband),
    Dependency(crate::power::clock::ChipDependency::Ieee802154ApbAndMac),
];

fn acquire(
    counts: &mut ModemClockCounts,
    dependencies: DependencySet<Dependency>,
) -> Vec<Dependency> {
    counts
        .acquire(
            dependencies,
            crate::radio::modem::power_state::ModemPowerFound::for_test,
        )
        .low_bit_first()
        .collect()
}

fn release(
    counts: &mut ModemClockCounts,
    dependencies: DependencySet<Dependency>,
) -> Vec<Dependency> {
    counts.release(dependencies).0.low_bit_first().collect()
}

#[test]
fn the_table_is_in_index_order() {
    for (position, dependency) in Dependency::LOW_BIT_FIRST.iter().enumerate() {
        assert_eq!(dependency.index().get(), position);
    }
}

fn chip(dependencies: &[ChipDependency]) -> Vec<Dependency> {
    dependencies.iter().copied().map(Dependency).collect()
}

fn set(module: ModemClockModule) -> DependencySet<Dependency> {
    crate::power::clock::module_dependencies(module)
}

#[test]
fn the_ieee802154_set_is_acquired_and_released_low_bit_first() {
    let mut counts = ModemClockCounts::new();
    assert_eq!(
        acquire(&mut counts, set(ModemClockModule::Ieee802154)),
        IEEE802154_EDGES
    );
    assert_eq!(
        release(&mut counts, set(ModemClockModule::Ieee802154)),
        IEEE802154_EDGES
    );
}

#[test]
fn a_second_module_enables_only_its_missing_dependencies() {
    use ChipDependency as D;
    let mut counts = ModemClockCounts::new();
    acquire(&mut counts, set(ModemClockModule::Wifi));
    // Coexistence, the PLL source and the 80x1 clock are already on for Wi-Fi.
    assert_eq!(
        acquire(&mut counts, set(ModemClockModule::Bluetooth)),
        chip(&[
            D::Etm,
            D::BtMac,
            D::BtPeripheral,
            D::BtApbAndSecurity,
            D::BtIeee802154CommonBaseband
        ])
    );
    // Leaving Wi-Fi keeps every dependency Bluetooth still uses.
    assert_eq!(
        release(&mut counts, set(ModemClockModule::Wifi)),
        chip(&[D::WifiApb, D::WifiBb44m, D::WifiMac, D::WifiBb])
    );
    assert_eq!(
        release(&mut counts, set(ModemClockModule::Bluetooth)),
        chip(&[
            D::Pll160AndModemSource,
            D::Coexistence,
            D::WifiBb80x1,
            D::Etm,
            D::BtMac,
            D::BtPeripheral,
            D::BtApbAndSecurity,
            D::BtIeee802154CommonBaseband,
        ])
    );
}

#[test]
fn the_analog_i2c_master_edge_follows_every_module_request() {
    let analog = Dependency(ChipDependency::AnalogI2cMaster);
    let mut counts = ModemClockCounts::new();
    assert!(acquire(&mut counts, set(ModemClockModule::Phy)).contains(&analog));
    // The platform owner counts analog-I2C references, so each request
    // reaches it even while the dependency is already enabled.
    assert_eq!(
        acquire(&mut counts, set(ModemClockModule::AnalogI2cMaster)),
        [analog]
    );
    assert_eq!(
        release(&mut counts, set(ModemClockModule::AnalogI2cMaster)),
        [analog]
    );
    assert!(release(&mut counts, set(ModemClockModule::Phy)).contains(&analog));
}

#[test]
fn initialized_wifi_keeps_its_clocks_and_re_enables_them_on_the_next_request() {
    let mut counts = ModemClockCounts::new();
    counts
        .set_wifi_initialized(oer_chips_family_radio_modem_clock::WifiInitialization::Initialized);
    acquire(&mut counts, set(ModemClockModule::Wifi));
    // Only the dependencies outside the Wi-Fi clock group are switched off.
    assert_eq!(
        release(&mut counts, set(ModemClockModule::Wifi)),
        chip(&[
            ChipDependency::Pll160AndModemSource,
            ChipDependency::Coexistence
        ])
    );
    // The next zero-to-one request enables them again, including the
    // baseband reset carried by the WifiBb edge.
    assert!(
        acquire(&mut counts, set(ModemClockModule::Wifi))
            .contains(&Dependency(ChipDependency::WifiBb))
    );
}

/// The build's bound counts the modules the radio holds: the PHY's,
/// calibration's and Wi-Fi's; the shared PLL source and 80x1 clock have all
/// three, the PHY's own front-end clocks one.
#[test]
fn the_held_modules_bound_each_dependency_s_holders() {
    assert_eq!(holders(ChipDependency::Pll160AndModemSource), 3);
    assert_eq!(holders(ChipDependency::WifiBb80x1), 3);
    assert_eq!(holders(ChipDependency::ModemPrivateFe), 1);
    assert_eq!(holders(ChipDependency::Ieee802154ApbAndMac), 0);
    assert!(held(ChipDependency::Coexistence));
    assert!(!held(ChipDependency::BtMac));
}
