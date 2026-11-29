//! S31 newtype binding of the hardware-free profile to the family modem
//! clock accounting.
#![forbid(unsafe_code)]
use oer_chips_esp32s31_knowledge::modem_clock::Dependency as ChipDependency;
pub(crate) use oer_chips_esp32s31_knowledge::modem_clock::ModemClockModule;
use oer_chips_family_radio_modem_clock::{DependencySet, ModemClockDependency};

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
}

/// A chip module as the family accounting's module.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Module(pub(crate) ModemClockModule);

impl oer_chips_family_radio_modem_clock::ModemClockModule for Module {
    type Dependency = Dependency;
    const ALL: &'static [Self] = &const {
        let mut wrapped = [Self(ModemClockModule::Phy); ModemClockModule::ALL.len()];
        let mut source = ModemClockModule::ALL.as_slice();
        let mut destination = wrapped.as_mut_slice();
        while let (Some((module, remaining)), Some((slot, tail))) =
            (source.split_first(), destination.split_first_mut())
        {
            *slot = Self(*module);
            source = remaining;
            destination = tail;
        }
        wrapped
    };

    fn index(self) -> oer_chips_family_radio_modem_clock::ModuleIndex {
        use oer_chips_family_radio_modem_clock::ModuleIndex;
        match self.0 {
            ModemClockModule::AnalogI2cMaster => ModuleIndex::constant::<0>(),
            ModemClockModule::Phy => ModuleIndex::constant::<1>(),
            ModemClockModule::ModemAdcCommonFe => ModuleIndex::constant::<2>(),
            ModemClockModule::Coexistence => ModuleIndex::constant::<3>(),
            ModemClockModule::Wifi => ModuleIndex::constant::<4>(),
            ModemClockModule::Bluetooth => ModuleIndex::constant::<5>(),
            ModemClockModule::PhyCalibration => ModuleIndex::constant::<6>(),
            ModemClockModule::Ieee802154 => ModuleIndex::constant::<7>(),
            ModemClockModule::ModemEtm => ModuleIndex::constant::<8>(),
            ModemClockModule::BluetoothApb => ModuleIndex::constant::<9>(),
        }
    }

    fn dependencies(self) -> DependencySet<Dependency> {
        module_dependencies(self.0)
    }
}

/// The radio's modem clocks: the modules held.
pub(crate) type ModemClocks = oer_chips_family_radio_modem_clock::ModemClocks<
    Module,
    crate::radio::modem::power_state::ModemPowerFound,
>;

/// The tables' orders are their indices: each dependency's and each
/// module's discriminant is its position.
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
    let mut rest = ModemClockModule::ALL.as_slice();
    let mut position = 0;
    while let Some((module, tail)) = rest.split_first() {
        if *module as usize != position {
            panic!("a modem clock module's index is not its position")
        }
        position += 1;
        rest = tail;
    }
};

pub(crate) fn module_dependencies(module: ModemClockModule) -> DependencySet<Dependency> {
    DependencySet::of_iter(module.dependencies().iter().copied().map(Dependency))
}

mod executor;
#[cfg(test)]
pub(crate) use executor::ModemClockPort;
pub(crate) use executor::ModemExecution;

#[cfg(test)]
mod tests;
