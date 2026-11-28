//! S31 newtype binding of the hardware-free profile to the family modem
//! clock accounting, and the build-time bound of its counts.
#![forbid(unsafe_code)]
use oer_chips_esp32s31_knowledge::modem_clock::Dependency as ChipDependency;
pub(crate) use oer_chips_esp32s31_knowledge::modem_clock::ModemClockModule;
use oer_chips_family_radio_modem_clock::{DependencySet, ModemClockDependency, holders_fit};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Dependency(ChipDependency);

impl ModemClockDependency for Dependency {
    const LOW_BIT_FIRST: &'static [Self] = &const {
        let mut wrapped =
            [Self(ChipDependency::ModemAdcCommonFe); ChipDependency::LOW_BIT_FIRST.len()];
        let mut source = ChipDependency::LOW_BIT_FIRST.as_slice();
        let mut destination = wrapped.as_mut_slice();
        while let (Some((dependency, remaining)), Some((slot, tail))) =
            (source.split_first(), destination.split_first_mut())
        {
            *slot = Self(*dependency);
            source = remaining;
            destination = tail;
        }
        wrapped
    };

    fn index(self) -> oer_chips_family_radio_modem_clock::DependencyIndex {
        use oer_chips_family_radio_modem_clock::DependencyIndex;
        match self.0 {
            ChipDependency::ModemAdcCommonFe => DependencyIndex::constant::<0>(),
            ChipDependency::ModemPrivateFe => DependencyIndex::constant::<1>(),
            ChipDependency::Pll160AndModemSource => DependencyIndex::constant::<2>(),
            ChipDependency::Coexistence => DependencyIndex::constant::<3>(),
            ChipDependency::AnalogI2cMaster => DependencyIndex::constant::<4>(),
            ChipDependency::WifiApb => DependencyIndex::constant::<5>(),
            ChipDependency::WifiBb44m => DependencyIndex::constant::<6>(),
            ChipDependency::WifiMac => DependencyIndex::constant::<7>(),
            ChipDependency::WifiBb => DependencyIndex::constant::<8>(),
            ChipDependency::WifiBb80x1 => DependencyIndex::constant::<9>(),
            ChipDependency::Etm => DependencyIndex::constant::<10>(),
            ChipDependency::BtMac => DependencyIndex::constant::<11>(),
            ChipDependency::BtPeripheral => DependencyIndex::constant::<12>(),
            ChipDependency::BtApbAndSecurity => DependencyIndex::constant::<13>(),
            ChipDependency::BtIeee802154CommonBaseband => DependencyIndex::constant::<14>(),
            ChipDependency::Ieee802154ApbAndMac => DependencyIndex::constant::<15>(),
        }
    }

    fn refcounted(self) -> bool {
        self.0.refcounted()
    }
    fn retained_while_wifi_initialized(self) -> bool {
        self.0.retained_while_wifi_initialized()
    }
}

/// The radio's modem clock counts.
pub(crate) type ModemClockCounts = oer_chips_family_radio_modem_clock::ModemClockCounts<
    Dependency,
    crate::radio::modem::power_state::ModemPowerFound,
>;

/// The modules the radio owner holds, each by its one token: the PHY's
/// (`PhyModuleHeld`, made from the split's one `PhyModuleFree`), its
/// calibration's (`CalibrationClocks`, which borrows the PHY's hold
/// exclusively) and Wi-Fi's (`WifiClocksOn`, made from the split's one
/// Wi-Fi partition). So a dependency has at most as many holders as these
/// modules list it.
pub(crate) const HELD_MODULES: [ModemClockModule; 3] = [
    ModemClockModule::Phy,
    ModemClockModule::PhyCalibration,
    ModemClockModule::Wifi,
];

/// The table's order is its indices: each dependency's discriminant is its
/// position.
const _: () = {
    let mut rest = ChipDependency::LOW_BIT_FIRST.as_slice();
    let mut position = 0;
    while let Some((dependency, tail)) = rest.split_first() {
        if *dependency as usize != position {
            panic!("a modem clock dependency's index is not its position")
        }
        position += 1;
        rest = tail;
    }
};

/// Whether `module` lists `dependency`.
const fn lists(module: ModemClockModule, dependency: ChipDependency) -> bool {
    let mut rest = module.dependencies();
    while let Some((listed, tail)) = rest.split_first() {
        if *listed as u8 == dependency as u8 {
            return true;
        }
        rest = tail;
    }
    false
}

/// Whether a held module lists `dependency`.
pub(crate) const fn held(dependency: ChipDependency) -> bool {
    holders(dependency) > 0
}

/// The most holders `clock` has: one edge-pair of the accounting a held
/// dependency that needs it, and, for a dependency whose count another owner
/// keeps (the analog-I2C master), one a held module that lists it.
pub(crate) const fn platform_clock_holders(clock: crate::power::platform::PlatformClock) -> u16 {
    let mut rest = ChipDependency::LOW_BIT_FIRST.as_slice();
    let mut total = 0;
    while let Some((dependency, tail)) = rest.split_first() {
        if let Some(needed) = platform_clock_of(*dependency)
            && needed as u8 == clock as u8
        {
            total += if dependency.refcounted() {
                if held(*dependency) { 1 } else { 0 }
            } else {
                holders(*dependency)
            };
        }
        rest = tail;
    }
    total
}

/// How many held modules list `dependency`.
const fn holders(dependency: ChipDependency) -> u16 {
    let mut rest = HELD_MODULES.as_slice();
    let mut count = 0;
    while let Some((module, tail)) = rest.split_first() {
        if lists(*module, dependency) {
            count += 1;
        }
        rest = tail;
    }
    count
}

/// Each dependency's most holders, in table order.
const DEPENDENCY_HOLDERS: [u16; ChipDependency::LOW_BIT_FIRST.len()] = {
    let mut holders_of = [0; ChipDependency::LOW_BIT_FIRST.len()];
    let mut rest = ChipDependency::LOW_BIT_FIRST.as_slice();
    let mut slots = holders_of.as_mut_slice();
    while let (Some((dependency, tail)), Some((slot, slots_tail))) =
        (rest.split_first(), slots.split_first_mut())
    {
        *slot = holders(*dependency);
        rest = tail;
        slots = slots_tail;
    }
    holders_of
};

/// The bound the counts' `wrapping_` steps name: no dependency has more
/// holders than its `u8` count holds.
const _: () = if !holders_fit(&DEPENDENCY_HOLDERS) {
    panic!("a modem clock dependency has more holders than its count holds")
};

pub(crate) fn module_dependencies(module: ModemClockModule) -> DependencySet<Dependency> {
    DependencySet::of_iter(module.dependencies().iter().copied().map(Dependency))
}

mod executor;
#[cfg(test)]
pub(crate) use executor::ModemClockPort;
pub(crate) use executor::ModemExecution;
pub(crate) use executor::platform_clock_of;

#[cfg(test)]
mod tests;
