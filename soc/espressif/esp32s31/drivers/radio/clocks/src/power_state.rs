//! The modem's power state: the edge of "any holder" of the modem clock
//! accounting.
//!
//! Whoever writes a modem register needs the modem's register bus clock,
//! the active ICG code and the ICG state maps. So the first hold of any
//! modem clock dependency publishes them, and the last release of
//! everything withdraws them to known idle values, the bus clock last:
//! the register reset values, read nowhere first. The radio is the words'
//! one writer at run time; the vendor's bootloader opens the bus clock
//! before the radio exists, and the radio closes it at rest.

use oer_soc_espressif_esp32s31_ip_modem_lpcon_block::LowPowerSources;
use oer_soc_espressif_esp32s31_ip_modem_syscon_block::ModemGates;

use super::ClockParts;

/// The modem's register bus is open, for as long as any module of the modem's clocks is held: the publication gives the
/// value, the accounting keeps it, and the withdrawal takes it.
///
/// ```compile_fail,E0423
/// use oer_soc_espressif_esp32s31_drivers_radio_clocks::ModemBusHeld;
/// let _made = ModemBusHeld(());
/// ```
pub struct ModemBusHeld(());

impl ModemBusHeld {
    /// Of a module that its guard holds.
    pub(super) const fn by_a_module() -> Self {
        Self(())
    }
}

impl<P: crate::places::ClockPlaces> ClockParts<P> {
    /// The first hold of anything: the bus clock, the active ICG code and
    /// both maps.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2 `bootloader_esp32s31.c:53` (the bus
    /// clock); `port/esp32s31/pmu_init.c:93-95,137-139` (the code and its
    /// updates); `modem_clock.c:42-45` with `modem_clock_domain_icg_config`
    /// (the maps). The vendor sets each once and never undoes it.
    pub(crate) fn publish(&mut self) -> ModemBusHeld {
        self.modem_clocks().open_register_bus();
        let bus = ModemBusHeld(());
        self.gating().gate_as_active();
        ModemGates::new(self.words.modem_syscon_clocks.opened(&bus)).publish_maps();
        LowPowerSources::new(self.words.modem_lpcon_power.opened(&bus)).publish_maps();
        bus
    }

    /// The last release of everything: the maps empty, the code its reset
    /// value and, last, the bus clock disabled.
    ///
    /// SOURCE: S31_MODEM_SYSCON_STRUCT, S31_MODEM_LPCON_STRUCT and
    /// S31_PMU_HEADERS (each field's reset value 0: `IcgStateMap::EMPTY`,
    /// `HpActiveDigIcgModemCode::Sleep`, `RegModemClkEn::Disabled`);
    /// HW_S31_RADIO_POWER_ON_WORDS_20261128 (the power-on code and maps
    /// read the same; the bus clock the vendor's bootloader opens).
    pub(crate) fn withdraw(&mut self, bus: ModemBusHeld) {
        LowPowerSources::new(self.words.modem_lpcon_power.opened(&bus)).empty_maps();
        ModemGates::new(self.words.modem_syscon_clocks.opened(&bus)).empty_maps();
        self.gating().gate_as_asleep();
        let ModemBusHeld(()) = bus;
        self.modem_clocks().close_register_bus();
    }
}

#[cfg(test)]
mod tests;
