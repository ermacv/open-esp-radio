//! The S31 modem clock table through the family accounting: its modules
//! and dependencies are the knowledge's enums, a set's members.
#![forbid(unsafe_code)]
use oer_portable_values_bounded::Set;
pub(crate) use oer_soc_espressif_esp32s31_knowledge::modem_clock::{Dependency, ModemClockModule};
use oer_soc_espressif_family_radio_modem_clock::ModemClockTable;

/// The S31 table: each module's vendor dependency set.
pub(crate) struct Table;

impl ModemClockTable for Table {
    type Module = ModemClockModule;
    type Dependency = Dependency;

    fn dependencies(module: ModemClockModule) -> Set<Dependency> {
        module.dependencies()
    }
}

/// The radio's modem clocks: the modules held.
pub(crate) type ModemClocks = oer_soc_espressif_family_radio_modem_clock::ModemClocks<Table>;

mod executor;
#[cfg(test)]
pub(crate) use executor::ModemClockPort;
pub(crate) use executor::ModemExecution;

#[cfg(test)]
mod tests;
