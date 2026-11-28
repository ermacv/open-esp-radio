use std::vec::Vec;

use super::*;

/// A dependency table shaped after the ESP32-S31 vendor device order: one
/// dependency that is not refcounted and five retained while Wi-Fi is
/// initialized.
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

    fn refcounted(self) -> bool {
        !matches!(self, Self::AnalogI2cMaster)
    }

    fn retained_while_wifi_initialized(self) -> bool {
        matches!(
            self,
            Self::WifiApb | Self::WifiBb44m | Self::WifiMac | Self::WifiBb | Self::WifiBb80x1
        )
    }
}

/// Module sets shaped after the ESP32-S31 ones.
#[derive(Clone, Copy)]
enum Module {
    AnalogI2cMaster,
    Phy,
    Wifi,
    Bluetooth,
    Ieee802154,
}

impl Module {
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

type Counts = ModemClockCounts<Fixture, u8>;

fn edges(set: DependencySet<Fixture>) -> Vec<Fixture> {
    set.low_bit_first().collect()
}

fn all_zero(counts: &Counts) -> bool {
    Fixture::LOW_BIT_FIRST
        .iter()
        .all(|dependency| counts.holders(*dependency) == 0)
}

#[test]
fn the_fixture_table_is_in_index_order() {
    for (position, dependency) in Fixture::LOW_BIT_FIRST.iter().enumerate() {
        assert_eq!(dependency.index().get(), position);
    }
}

#[test]
fn one_module_acquires_and_releases_its_set_lowest_device_first() {
    let mut counts = Counts::new();
    let set = Module::Ieee802154.dependencies();
    assert_eq!(edges(counts.acquire(set, || 0)), IEEE802154_EDGES);
    for dependency in IEEE802154_EDGES {
        assert_eq!(counts.holders(dependency), 1);
    }
    assert_eq!(edges(counts.release(set).0), IEEE802154_EDGES);
    assert!(all_zero(&counts));
}

#[test]
fn a_second_module_enables_only_its_missing_dependencies() {
    let mut counts = Counts::new();
    let wifi = Module::Wifi.dependencies();
    let bluetooth = Module::Bluetooth.dependencies();
    counts.acquire(wifi, || 0);
    // Coexistence, the PLL source and the 80x1 clock are already on for Wi-Fi.
    assert_eq!(
        edges(counts.acquire(bluetooth, || 0)),
        [
            Fixture::Etm,
            Fixture::BtMac,
            Fixture::BtPeripheral,
            Fixture::BtApbAndSecurity,
            Fixture::BtIeee802154CommonBaseband,
        ]
    );
    assert_eq!(counts.holders(Fixture::Pll160AndModemSource), 2);
    // Leaving Wi-Fi keeps every dependency Bluetooth still uses.
    assert_eq!(
        edges(counts.release(wifi).0),
        [
            Fixture::WifiApb,
            Fixture::WifiBb44m,
            Fixture::WifiMac,
            Fixture::WifiBb,
        ]
    );
    assert_eq!(counts.holders(Fixture::Pll160AndModemSource), 1);
    counts.release(bluetooth).0;
    assert!(all_zero(&counts));
}

#[test]
fn the_analog_i2c_master_edge_follows_every_module_request() {
    let mut counts = Counts::new();
    let phy = Module::Phy.dependencies();
    let analog = Module::AnalogI2cMaster.dependencies();
    assert!(edges(counts.acquire(phy, || 0)).contains(&Fixture::AnalogI2cMaster));
    // The platform owner counts analog-I2C references, so each request
    // reaches it even while the dependency is already enabled.
    assert_eq!(
        edges(counts.acquire(analog, || 0)),
        [Fixture::AnalogI2cMaster]
    );
    assert_eq!(counts.holders(Fixture::AnalogI2cMaster), 2);
    assert_eq!(edges(counts.release(analog).0), [Fixture::AnalogI2cMaster]);
    assert!(edges(counts.release(phy).0).contains(&Fixture::AnalogI2cMaster));
    assert!(all_zero(&counts));
}

#[test]
fn initialized_wifi_keeps_its_clocks_and_re_enables_them_on_the_next_request() {
    let mut counts = Counts::new();
    counts.set_wifi_initialized(WifiInitialization::Initialized);
    let wifi = Module::Wifi.dependencies();
    counts.acquire(wifi, || 0);
    // Only the dependencies outside the Wi-Fi clock group are switched off.
    assert_eq!(
        edges(counts.release(wifi).0),
        [Fixture::Pll160AndModemSource, Fixture::Coexistence]
    );
    assert!(all_zero(&counts));
    // The next zero-to-one request enables them again, including the
    // baseband reset carried by the WifiBb edge.
    assert!(edges(counts.acquire(wifi, || 0)).contains(&Fixture::WifiBb));
    counts.set_wifi_initialized(WifiInitialization::Uninitialized);
    assert_eq!(
        edges(counts.release(wifi).0),
        [
            Fixture::Pll160AndModemSource,
            Fixture::Coexistence,
            Fixture::WifiApb,
            Fixture::WifiBb44m,
            Fixture::WifiMac,
            Fixture::WifiBb,
            Fixture::WifiBb80x1,
        ]
    );
}

#[test]
fn a_count_reaches_the_bound_and_returns_to_zero() {
    let mut counts = Counts::new();
    let set = DependencySet::of(&[Fixture::Etm]);
    assert_eq!(edges(counts.acquire(set, || 0)), [Fixture::Etm]);
    for _ in 1..u8::MAX {
        assert!(edges(counts.acquire(set, || 0)).is_empty());
    }
    assert_eq!(counts.holders(Fixture::Etm), u8::MAX);
    for _ in 1..u8::MAX {
        assert!(edges(counts.release(set).0).is_empty());
    }
    assert_eq!(edges(counts.release(set).0), [Fixture::Etm]);
    assert_eq!(counts.holders(Fixture::Etm), 0);
}

#[test]
fn the_bound_admits_u8_max_holders_and_refuses_more() {
    assert!(holders_fit(&[]));
    assert!(holders_fit(&[0, 3, 255]));
    assert!(!holders_fit(&[3, 256, 0]));
    assert!(!holders_fit(&[256]));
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

/// The first hold of anything publishes, and the last release of
/// everything gives back what the publication found; a release with
/// holders left gives nothing.
#[test]
fn the_power_state_is_published_at_the_first_hold_and_given_back_at_the_last() {
    let mut counts = Counts::new();
    let phy = Module::Phy.dependencies();
    let wifi = Module::Wifi.dependencies();
    let mut publications = 0;
    counts.acquire(phy, || {
        publications += 1;
        5
    });
    counts.acquire(wifi, || {
        publications += 1;
        9
    });
    assert_eq!(publications, 1, "a second holder does not publish again");
    assert_eq!(counts.release(phy).1, Released::Held);
    assert_eq!(counts.release(wifi).1, Released::Last(5));
    assert!(all_zero(&counts));
    counts.acquire(wifi, || 6);
    assert_eq!(
        counts.release(wifi).1,
        Released::Last(6),
        "the next epoch's own"
    );
    assert_eq!(counts.release(wifi), (DependencySet::EMPTY, Released::Held));
}
