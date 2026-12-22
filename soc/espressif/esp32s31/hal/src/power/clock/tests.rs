//! The ESP32-S31 table through the chip-neutral accounting: each module has
//! its vendor dependency edges, lowest first, where no other held module
//! lists them.

use std::vec::Vec;

use super::*;

/// The IEEE 802.15.4 module set, low bit first.
const IEEE802154_EDGES: [Dependency; 7] = [
    Dependency::Pll160AndModemSource,
    Dependency::Coexistence,
    Dependency::WifiBb80x1,
    Dependency::Etm,
    Dependency::BtApbAndSecurity,
    Dependency::BtIeee802154CommonBaseband,
    Dependency::Ieee802154ApbAndMac,
];

fn acquire(clocks: &mut ModemClocks, module: ModemClockModule) -> Vec<Dependency> {
    clocks.acquire(module, || ()).members().collect()
}

fn release(clocks: &mut ModemClocks, module: ModemClockModule) -> Vec<Dependency> {
    use oer_soc_espressif_family_radio_modem_clock::Released;
    match clocks.release(module) {
        Released::NotHeld => Vec::new(),
        Released::Held { edges } | Released::Last { edges } => edges.members().collect(),
    }
}

fn chip(dependencies: &[Dependency]) -> Vec<Dependency> {
    dependencies.to_vec()
}

#[test]
fn the_ieee802154_set_is_acquired_and_released_low_bit_first() {
    let mut clocks = ModemClocks::new();
    assert_eq!(
        acquire(&mut clocks, ModemClockModule::Ieee802154),
        IEEE802154_EDGES
    );
    assert_eq!(
        release(&mut clocks, ModemClockModule::Ieee802154),
        IEEE802154_EDGES
    );
}

#[test]
fn a_second_module_enables_only_its_missing_dependencies() {
    use Dependency as D;
    let mut clocks = ModemClocks::new();
    acquire(&mut clocks, ModemClockModule::Wifi);
    // Coexistence, the PLL source and the 80x1 clock are already on for Wi-Fi.
    assert_eq!(
        acquire(&mut clocks, ModemClockModule::Bluetooth),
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
        release(&mut clocks, ModemClockModule::Wifi),
        chip(&[D::WifiApb, D::WifiBb44m, D::WifiMac, D::WifiBb])
    );
    assert_eq!(
        release(&mut clocks, ModemClockModule::Bluetooth),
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
fn the_analog_i2c_master_edge_follows_its_last_lister() {
    let analog = Dependency::AnalogI2cMaster;
    let mut clocks = ModemClocks::new();
    assert!(acquire(&mut clocks, ModemClockModule::Phy).contains(&analog));
    // The PHY lists the master already: a second lister has no edge.
    assert!(acquire(&mut clocks, ModemClockModule::AnalogI2cMaster).is_empty());
    assert!(release(&mut clocks, ModemClockModule::AnalogI2cMaster).is_empty());
    assert!(release(&mut clocks, ModemClockModule::Phy).contains(&analog));
}

/// The PHY's module held twice has the first hold's edges alone, and its
/// release once has them all: the accounting keeps which modules are held.
#[test]
fn a_module_held_twice_is_held_once() {
    let mut clocks = ModemClocks::new();
    let first = acquire(&mut clocks, ModemClockModule::Phy);
    assert!(acquire(&mut clocks, ModemClockModule::Phy).is_empty());
    assert_eq!(release(&mut clocks, ModemClockModule::Phy), first);
    assert!(release(&mut clocks, ModemClockModule::Phy).is_empty());
}
