use std::vec::Vec;

use super::*;
use oer_portable_values_bounded::{Member, Set};

oer_portable_values_bounded::members! {
    /// A dependency table shaped after the ESP32-S31 vendor device order.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Fixture {
        ModemAdcCommonFe,
        ModemPrivateFe,
        Pll160AndModemSource,
        Coexistence,
        AnalogI2cMaster,
        WifiApb,
        WifiBb44m,
        WifiMac,
        WifiBb,
        WifiBb80x1,
        Etm,
        BtMac,
        BtPeripheral,
        BtApbAndSecurity,
        BtIeee802154CommonBaseband,
        Ieee802154ApbAndMac,
    }
}

oer_portable_values_bounded::members! {
    /// Module sets shaped after the ESP32-S31 ones.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Module {
        AnalogI2cMaster,
        Phy,
        Wifi,
        Bluetooth,
        Ieee802154,
    }
}

/// The fixture's table.
struct Table;

impl ModemClockTable for Table {
    type Module = Module;
    type Dependency = Fixture;

    fn dependencies(module: Module) -> Set<Fixture> {
        use Fixture::*;
        match module {
            Module::AnalogI2cMaster => Set::of_each([AnalogI2cMaster]),
            Module::Phy => Set::of_each([
                ModemAdcCommonFe,
                ModemPrivateFe,
                Pll160AndModemSource,
                WifiBb80x1,
                AnalogI2cMaster,
            ]),
            Module::Wifi => Set::of_each([
                WifiMac,
                WifiApb,
                WifiBb,
                WifiBb44m,
                Coexistence,
                WifiBb80x1,
                Pll160AndModemSource,
            ]),
            Module::Bluetooth => Set::of_each([
                BtMac,
                BtIeee802154CommonBaseband,
                Etm,
                Coexistence,
                WifiBb80x1,
                Pll160AndModemSource,
                BtApbAndSecurity,
                BtPeripheral,
            ]),
            Module::Ieee802154 => Set::of_each([
                Ieee802154ApbAndMac,
                BtIeee802154CommonBaseband,
                Etm,
                Coexistence,
                WifiBb80x1,
                Pll160AndModemSource,
                BtApbAndSecurity,
            ]),
        }
    }
}

/// The IEEE 802.15.4 module set, low bit first.
const IEEE802154_EDGES: [Fixture; 7] = [
    Fixture::Pll160AndModemSource,
    Fixture::Coexistence,
    Fixture::WifiBb80x1,
    Fixture::Etm,
    Fixture::BtApbAndSecurity,
    Fixture::BtIeee802154CommonBaseband,
    Fixture::Ieee802154ApbAndMac,
];

/// What the fixture's publication gives, and its withdrawal takes.
struct Bus;

type Clocks = ModemClocks<Table, Bus>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Event {
    Publish,
    Withdraw,
    Open(Fixture),
    Close(Fixture),
}

/// What the accounting asks of its port, in its order.
#[derive(Default)]
struct Port {
    events: Vec<Event>,
}

impl RegisterPort<Fixture> for Port {
    type Bus = Bus;
    fn publish_power_state(&mut self) -> Bus {
        self.events.push(Event::Publish);
        Bus
    }
    fn withdraw_power_state(&mut self, _bus: Bus) {
        self.events.push(Event::Withdraw);
    }
    fn open(&mut self, dependency: Fixture, _bus: &Bus) {
        self.events.push(Event::Open(dependency));
    }
    fn close(&mut self, dependency: Fixture, _bus: &Bus) {
        self.events.push(Event::Close(dependency));
    }
}

/// `module` held: what was opened, and whether the power state was published, before all of it.
fn acquire(clocks: &mut Clocks, module: Module) -> (Vec<Fixture>, bool) {
    let mut port = Port::default();
    clocks.acquire(module, &mut port);
    let first = port.events.first() == Some(&Event::Publish);
    let opened = port.events.iter().skip(usize::from(first));
    let opened = opened.map(|event| match event {
        Event::Open(dependency) => *dependency,
        other => panic!("a hold opens and nothing else: {other:?}"),
    });
    (opened.collect(), first)
}

/// `module` released: what was closed, and whether the power state was withdrawn, behind all of it.
fn release(clocks: &mut Clocks, module: Module) -> (Vec<Fixture>, bool) {
    let mut port = Port::default();
    clocks.release(module, &mut port);
    let last = port
        .events
        .pop_if(|event| *event == Event::Withdraw)
        .is_some();
    let closed = port.events.into_iter().map(|event| match event {
        Event::Close(dependency) => dependency,
        other => panic!("a release closes and nothing else: {other:?}"),
    });
    (closed.collect(), last)
}

fn edges(set: Set<Fixture>) -> Vec<Fixture> {
    set.members().collect()
}

fn none_on(clocks: &Clocks) -> bool {
    <Fixture as Member>::ALL
        .iter()
        .all(|dependency| !clocks.on(*dependency))
}

#[test]
fn one_module_acquires_and_releases_its_set_lowest_device_first() {
    let mut clocks = Clocks::new();
    assert_eq!(acquire(&mut clocks, Module::Ieee802154).0, IEEE802154_EDGES);
    assert!(clocks.holds(Module::Ieee802154));
    for dependency in IEEE802154_EDGES {
        assert!(clocks.on(dependency));
    }
    assert_eq!(release(&mut clocks, Module::Ieee802154).0, IEEE802154_EDGES);
    assert!(!clocks.holds(Module::Ieee802154));
    assert!(none_on(&clocks));
}

#[test]
fn a_second_module_enables_only_its_missing_dependencies() {
    let mut clocks = Clocks::new();
    acquire(&mut clocks, Module::Wifi);
    // Coexistence, the PLL source and the 80x1 clock are already on for Wi-Fi.
    assert_eq!(
        acquire(&mut clocks, Module::Bluetooth).0,
        [
            Fixture::Etm,
            Fixture::BtMac,
            Fixture::BtPeripheral,
            Fixture::BtApbAndSecurity,
            Fixture::BtIeee802154CommonBaseband,
        ]
    );
    // Leaving Wi-Fi keeps every dependency Bluetooth still uses.
    assert_eq!(
        release(&mut clocks, Module::Wifi).0,
        [
            Fixture::WifiApb,
            Fixture::WifiBb44m,
            Fixture::WifiMac,
            Fixture::WifiBb,
        ]
    );
    assert!(clocks.on(Fixture::Pll160AndModemSource));
    assert!(!clocks.on(Fixture::WifiMac));
    release(&mut clocks, Module::Bluetooth);
    assert!(none_on(&clocks));
}

/// A dependency two held modules list has no edge at a third lister's
/// hold or release: it stays on for the other two.
#[test]
fn a_dependency_two_held_modules_list_has_no_edge_at_a_third_lister() {
    let mut clocks = Clocks::new();
    acquire(&mut clocks, Module::Wifi);
    acquire(&mut clocks, Module::Bluetooth);
    let shared = [
        Fixture::Pll160AndModemSource,
        Fixture::Coexistence,
        Fixture::WifiBb80x1,
    ];
    let held = acquire(&mut clocks, Module::Ieee802154).0;
    let (out, last) = release(&mut clocks, Module::Ieee802154);
    for dependency in shared {
        assert!(!held.contains(&dependency), "{dependency:?} at the hold");
        assert!(!out.contains(&dependency), "{dependency:?} at the release");
        assert!(clocks.on(dependency));
    }
    assert_eq!(out, [Fixture::Ieee802154ApbAndMac]);
    assert!(!last);
}

#[test]
fn the_analog_i2c_master_edge_follows_its_last_lister() {
    let mut clocks = Clocks::new();
    assert!(
        acquire(&mut clocks, Module::Phy)
            .0
            .contains(&Fixture::AnalogI2cMaster)
    );
    // The PHY lists the master already: a second lister has no edge.
    assert!(acquire(&mut clocks, Module::AnalogI2cMaster).0.is_empty());
    assert!(release(&mut clocks, Module::AnalogI2cMaster).0.is_empty());
    assert!(
        release(&mut clocks, Module::Phy)
            .0
            .contains(&Fixture::AnalogI2cMaster)
    );
    assert!(none_on(&clocks));
}

#[test]
fn a_set_lists_its_members_lowest_device_first_and_nothing_else() {
    let set = Set::of_each([Fixture::WifiMac, Fixture::ModemAdcCommonFe]);
    assert_eq!(edges(set), [Fixture::ModemAdcCommonFe, Fixture::WifiMac]);
    assert!(!set.contains(Fixture::Etm));
    assert_eq!(
        set,
        Set::of_each([Fixture::ModemAdcCommonFe, Fixture::WifiMac])
    );
    assert_ne!(set, Set::of_each([Fixture::WifiMac]));
}

#[test]
fn a_set_shows_its_members_lowest_device_first() {
    let set = Set::of_each([Fixture::WifiMac, Fixture::ModemAdcCommonFe]);
    assert_eq!(std::format!("{set:?}"), "{ModemAdcCommonFe, WifiMac}");
}

/// The first hold of anything publishes, and only the last release of
/// everything is the last; the next epoch publishes again.
#[test]
fn the_power_state_is_published_at_the_first_hold_and_withdrawn_at_the_last() {
    let mut clocks = Clocks::new();
    assert!(acquire(&mut clocks, Module::Phy).1);
    assert!(
        !acquire(&mut clocks, Module::Wifi).1,
        "a second holder does not publish again"
    );
    assert!(!release(&mut clocks, Module::Phy).1);
    assert!(release(&mut clocks, Module::Wifi).1);
    assert!(none_on(&clocks));
    assert!(
        acquire(&mut clocks, Module::Wifi).1,
        "the next epoch publishes again"
    );
    assert!(release(&mut clocks, Module::Wifi).1);
}

/// The clocks as they stand before anything was held have nothing to close and no bus to give back.
#[test]
fn a_release_of_what_nobody_holds_asks_nothing_of_the_port() {
    let mut clocks = Clocks::new();
    assert_eq!(release(&mut clocks, Module::Phy), (std::vec![], false));
    assert!(none_on(&clocks));
}
