use std::vec::Vec;

use super::*;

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

impl ModemClockDependency for Fixture {
    const LOW_BIT_FIRST: &'static [Self] = &[
        Self::ModemAdcCommonFe,
        Self::ModemPrivateFe,
        Self::Pll160AndModemSource,
        Self::Coexistence,
        Self::AnalogI2cMaster,
        Self::WifiApb,
        Self::WifiBb44m,
        Self::WifiMac,
        Self::WifiBb,
        Self::WifiBb80x1,
        Self::Etm,
        Self::BtMac,
        Self::BtPeripheral,
        Self::BtApbAndSecurity,
        Self::BtIeee802154CommonBaseband,
        Self::Ieee802154ApbAndMac,
    ];

    fn index(self) -> crate::DependencyIndex {
        use crate::DependencyIndex;
        match self {
            Self::ModemAdcCommonFe => DependencyIndex::constant::<0>(),
            Self::ModemPrivateFe => DependencyIndex::constant::<1>(),
            Self::Pll160AndModemSource => DependencyIndex::constant::<2>(),
            Self::Coexistence => DependencyIndex::constant::<3>(),
            Self::AnalogI2cMaster => DependencyIndex::constant::<4>(),
            Self::WifiApb => DependencyIndex::constant::<5>(),
            Self::WifiBb44m => DependencyIndex::constant::<6>(),
            Self::WifiMac => DependencyIndex::constant::<7>(),
            Self::WifiBb => DependencyIndex::constant::<8>(),
            Self::WifiBb80x1 => DependencyIndex::constant::<9>(),
            Self::Etm => DependencyIndex::constant::<10>(),
            Self::BtMac => DependencyIndex::constant::<11>(),
            Self::BtPeripheral => DependencyIndex::constant::<12>(),
            Self::BtApbAndSecurity => DependencyIndex::constant::<13>(),
            Self::BtIeee802154CommonBaseband => DependencyIndex::constant::<14>(),
            Self::Ieee802154ApbAndMac => DependencyIndex::constant::<15>(),
        }
    }
}

/// Module sets shaped after the ESP32-S31 ones.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Module {
    AnalogI2cMaster,
    Phy,
    Wifi,
    Bluetooth,
    Ieee802154,
}

impl ModemClockModule for Module {
    type Dependency = Fixture;
    const ALL: &'static [Self] = &[
        Self::AnalogI2cMaster,
        Self::Phy,
        Self::Wifi,
        Self::Bluetooth,
        Self::Ieee802154,
    ];

    fn index(self) -> ModuleIndex {
        match self {
            Self::AnalogI2cMaster => ModuleIndex::constant::<0>(),
            Self::Phy => ModuleIndex::constant::<1>(),
            Self::Wifi => ModuleIndex::constant::<2>(),
            Self::Bluetooth => ModuleIndex::constant::<3>(),
            Self::Ieee802154 => ModuleIndex::constant::<4>(),
        }
    }

    fn dependencies(self) -> DependencySet<Fixture> {
        use Fixture::*;
        DependencySet::of(match self {
            Self::AnalogI2cMaster => &[AnalogI2cMaster],
            Self::Phy => &[
                ModemAdcCommonFe,
                ModemPrivateFe,
                Pll160AndModemSource,
                WifiBb80x1,
                AnalogI2cMaster,
            ],
            Self::Wifi => &[
                WifiMac,
                WifiApb,
                WifiBb,
                WifiBb44m,
                Coexistence,
                WifiBb80x1,
                Pll160AndModemSource,
            ],
            Self::Bluetooth => &[
                BtMac,
                BtIeee802154CommonBaseband,
                Etm,
                Coexistence,
                WifiBb80x1,
                Pll160AndModemSource,
                BtApbAndSecurity,
                BtPeripheral,
            ],
            Self::Ieee802154 => &[
                Ieee802154ApbAndMac,
                BtIeee802154CommonBaseband,
                Etm,
                Coexistence,
                WifiBb80x1,
                Pll160AndModemSource,
                BtApbAndSecurity,
            ],
        })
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

type Clocks = ModemClocks<Module>;

fn edges(set: DependencySet<Fixture>) -> Vec<Fixture> {
    set.low_bit_first().collect()
}

/// The edges of a release, and whether it was the last.
fn released(released: Released<Fixture>) -> (Vec<Fixture>, Option<bool>) {
    match released {
        Released::NotHeld => (Vec::new(), None),
        Released::Held { edges: set } => (edges(set), Some(false)),
        Released::Last { edges: set } => (edges(set), Some(true)),
    }
}

fn none_on(clocks: &Clocks) -> bool {
    Fixture::LOW_BIT_FIRST
        .iter()
        .all(|dependency| !clocks.on(*dependency))
}

#[test]
fn the_fixture_tables_are_in_index_order() {
    for (position, dependency) in Fixture::LOW_BIT_FIRST.iter().enumerate() {
        assert_eq!(dependency.index().get(), position);
    }
    for (position, module) in Module::ALL.iter().enumerate() {
        assert_eq!(module.index().get(), position);
    }
}

#[test]
fn one_module_acquires_and_releases_its_set_lowest_device_first() {
    let mut clocks = Clocks::new();
    assert_eq!(
        edges(clocks.acquire(Module::Ieee802154, || ())),
        IEEE802154_EDGES
    );
    assert!(clocks.holds(Module::Ieee802154));
    for dependency in IEEE802154_EDGES {
        assert!(clocks.on(dependency));
    }
    assert_eq!(
        released(clocks.release(Module::Ieee802154)).0,
        IEEE802154_EDGES
    );
    assert!(!clocks.holds(Module::Ieee802154));
    assert!(none_on(&clocks));
}

#[test]
fn a_second_module_enables_only_its_missing_dependencies() {
    let mut clocks = Clocks::new();
    clocks.acquire(Module::Wifi, || ());
    // Coexistence, the PLL source and the 80x1 clock are already on for Wi-Fi.
    assert_eq!(
        edges(clocks.acquire(Module::Bluetooth, || ())),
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
        released(clocks.release(Module::Wifi)).0,
        [
            Fixture::WifiApb,
            Fixture::WifiBb44m,
            Fixture::WifiMac,
            Fixture::WifiBb,
        ]
    );
    assert!(clocks.on(Fixture::Pll160AndModemSource));
    assert!(!clocks.on(Fixture::WifiMac));
    clocks.release(Module::Bluetooth);
    assert!(none_on(&clocks));
}

/// A dependency two held modules list has no edge at a third lister's
/// hold or release: it stays on for the other two.
#[test]
fn a_dependency_two_held_modules_list_has_no_edge_at_a_third_lister() {
    let mut clocks = Clocks::new();
    clocks.acquire(Module::Wifi, || ());
    clocks.acquire(Module::Bluetooth, || ());
    let shared = [
        Fixture::Pll160AndModemSource,
        Fixture::Coexistence,
        Fixture::WifiBb80x1,
    ];
    let held = edges(clocks.acquire(Module::Ieee802154, || ()));
    let (out, last) = released(clocks.release(Module::Ieee802154));
    for dependency in shared {
        assert!(!held.contains(&dependency), "{dependency:?} at the hold");
        assert!(!out.contains(&dependency), "{dependency:?} at the release");
        assert!(clocks.on(dependency));
    }
    assert_eq!(out, [Fixture::Ieee802154ApbAndMac]);
    assert_eq!(last, Some(false));
}

#[test]
fn the_analog_i2c_master_edge_follows_its_last_lister() {
    let mut clocks = Clocks::new();
    assert!(edges(clocks.acquire(Module::Phy, || ())).contains(&Fixture::AnalogI2cMaster));
    // The PHY lists the master already: a second lister has no edge.
    assert!(edges(clocks.acquire(Module::AnalogI2cMaster, || ())).is_empty());
    assert!(
        released(clocks.release(Module::AnalogI2cMaster))
            .0
            .is_empty()
    );
    assert!(
        released(clocks.release(Module::Phy))
            .0
            .contains(&Fixture::AnalogI2cMaster)
    );
    assert!(none_on(&clocks));
}

#[test]
fn a_held_module_held_again_and_a_free_one_released_change_nothing() {
    let mut clocks = Clocks::new();
    let mut publications = 0;
    let first = clocks.acquire(Module::Phy, || publications += 1);
    assert!(!edges(first).is_empty());
    assert!(edges(clocks.acquire(Module::Phy, || publications += 1)).is_empty());
    assert_eq!(publications, 1);
    assert_eq!(clocks.release(Module::Wifi), Released::NotHeld);
    assert!(clocks.holds(Module::Phy));
    assert_eq!(clocks.release(Module::Phy), Released::Last { edges: first });
    assert_eq!(clocks.release(Module::Phy), Released::NotHeld);
    assert!(none_on(&clocks));
}

#[test]
fn a_set_lists_its_members_lowest_device_first_and_nothing_else() {
    let set = DependencySet::of(&[Fixture::WifiMac, Fixture::ModemAdcCommonFe]);
    assert_eq!(edges(set), [Fixture::ModemAdcCommonFe, Fixture::WifiMac]);
    assert!(!set.contains(Fixture::Etm));
    assert_eq!(
        set,
        DependencySet::of_iter([Fixture::ModemAdcCommonFe, Fixture::WifiMac])
    );
    assert_ne!(set, DependencySet::of(&[Fixture::WifiMac]));
}

#[test]
fn a_set_shows_its_members_lowest_device_first() {
    let set = DependencySet::of(&[Fixture::WifiMac, Fixture::ModemAdcCommonFe]);
    assert_eq!(std::format!("{set:?}"), "{ModemAdcCommonFe, WifiMac}");
}

/// The first hold of anything publishes, and only the last release of
/// everything is the last; the next epoch publishes again.
#[test]
fn the_power_state_is_published_at_the_first_hold_and_withdrawn_at_the_last() {
    let mut clocks = Clocks::new();
    let mut publications = 0;
    clocks.acquire(Module::Phy, || publications += 1);
    clocks.acquire(Module::Wifi, || publications += 1);
    assert_eq!(publications, 1, "a second holder does not publish again");
    assert_eq!(released(clocks.release(Module::Phy)).1, Some(false));
    assert_eq!(released(clocks.release(Module::Wifi)).1, Some(true));
    assert!(none_on(&clocks));
    clocks.acquire(Module::Wifi, || publications += 1);
    assert_eq!(publications, 2, "the next epoch publishes again");
    assert_eq!(released(clocks.release(Module::Wifi)).1, Some(true));
}

#[test]
fn a_release_shows_what_it_did() {
    let edges = DependencySet::of(&[Fixture::WifiMac]);
    assert_eq!(
        std::format!("{:?}", Released::<Fixture>::NotHeld),
        "NotHeld"
    );
    assert_eq!(
        std::format!("{:?}", Released::Held { edges }),
        "Held { edges: {WifiMac} }"
    );
    assert_eq!(
        std::format!("{:?}", Released::Last { edges }),
        "Last { edges: {WifiMac} }"
    );
}
