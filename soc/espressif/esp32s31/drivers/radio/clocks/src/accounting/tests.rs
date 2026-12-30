//! The ESP32-S31 table through the chip-neutral accounting: each module has
//! its vendor dependency edges, lowest first, where no other held module
//! lists them.

use std::vec::Vec;

use super::*;
use oer_soc_espressif_family_radio_modem_clock::RegisterPort;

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

/// What the accounting asks of its port: the dependencies whose edges it performed.
#[derive(Default)]
struct Edges(Vec<Dependency>);

impl RegisterPort<Dependency> for Edges {
    type Bus = ();
    fn publish_power_state(&mut self) {}
    fn withdraw_power_state(&mut self, (): ()) {}
    fn open(&mut self, dependency: Dependency, (): &()) {
        self.0.push(dependency);
    }
    fn close(&mut self, dependency: Dependency, (): &()) {
        self.0.push(dependency);
    }
}

type Clocks = ModemClocks<()>;

fn acquire(clocks: &mut Clocks, module: ModemClockModule) -> Vec<Dependency> {
    let mut edges = Edges::default();
    clocks.acquire(module, &mut edges);
    edges.0
}

fn release(clocks: &mut Clocks, module: ModemClockModule) -> Vec<Dependency> {
    let mut edges = Edges::default();
    clocks.release(module, &mut edges);
    edges.0
}

fn chip(dependencies: &[Dependency]) -> Vec<Dependency> {
    dependencies.to_vec()
}

#[test]
fn the_ieee802154_set_is_acquired_and_released_low_bit_first() {
    let mut clocks = Clocks::new();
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
    let mut clocks = Clocks::new();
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
    let mut clocks = Clocks::new();
    assert!(acquire(&mut clocks, ModemClockModule::Phy).contains(&analog));
    // The PHY lists the master already: a second lister has no edge.
    assert!(acquire(&mut clocks, ModemClockModule::AnalogI2cMaster).is_empty());
    assert!(release(&mut clocks, ModemClockModule::AnalogI2cMaster).is_empty());
    assert!(release(&mut clocks, ModemClockModule::Phy).contains(&analog));
}
