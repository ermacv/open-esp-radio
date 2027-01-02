//! The chip's table ([`modules`](crate::modules)) through the accounting ([`held`](crate::held)).
use oer_portable_values_bounded::Set;

use crate::held::ModemClockTable;
pub(crate) use crate::modules::{Dependency, ModemClockModule};

/// The S31 table: each module's vendor dependency set.
pub(crate) struct Table;

impl ModemClockTable for Table {
    type Module = ModemClockModule;
    type Dependency = Dependency;

    fn dependencies(module: ModemClockModule) -> Set<Dependency> {
        module.dependencies()
    }
}

/// The radio's modem clocks: the modules held, with the proof `B` that the modem's register bus is open.
pub(crate) type ModemClocks<B> = crate::held::ModemClocks<Table, B>;

#[cfg(test)]
mod tests;
