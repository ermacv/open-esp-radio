//! The radio's partitions as the root gives them out, all in one struct. The HAL has no operation on any of them but the loan of the word that the PLLs share: each
//! driver of the radio makes its registers of its own (`drivers/radio`), and the session puts them together and apart.

use oer_portable_machine_mmio::{ChipPlaces, On, Places, RegisterOwner as _};
use oer_soc_espressif_esp32s31_ip_pmu_block::{ActivePower, Plls};
use oer_soc_espressif_esp32s31_pac::instances;
/// The partitions by their names, which a driver of the radio takes its own by.
pub use oer_soc_espressif_esp32s31_pac::ownership::{
    AnalogBusPeripherals, CoexistencePeripherals, MacLocalTimePeripherals, RadioClockPeripherals,
    RadioPhyPeripherals, SharedRadioPeripherals, TemperatureSensorPeripherals,
    WifiInterruptPeripherals, WifiMacPeripherals, WifiRxDmaPeripherals,
};

#[cfg(any(test, feature = "test-support"))]
pub mod hooked;

/// Every partition of the radio: the root's, or a test's over its memories.
#[must_use = "dropping the radio's partitions permanently loses them"]
pub struct RadioParts<P: Places = ChipPlaces> {
    pub wifi_mac: WifiMacPeripherals<P>,
    pub wifi_rx_dma: WifiRxDmaPeripherals<P>,
    pub wifi_interrupts: WifiInterruptPeripherals<P>,
    pub mac_local_time: MacLocalTimePeripherals<P>,
    pub radio_clocks: RadioClockPeripherals<P>,
    pub radio_phy: RadioPhyPeripherals<P>,
    pub coexistence: CoexistencePeripherals<P>,
    pub shared_radio: SharedRadioPeripherals<P>,
    pub analog_bus: AnalogBusPeripherals<P>,
    pub temperature_sensor: TemperatureSensorPeripherals<P>,
    /// The DMA memory of the program, which the MAC's receive walker is held to.
    pub dma: core::ops::Range<usize>,
}

impl<P: Places> RadioParts<P> {
    /// The PLLs' power in the PMU's active state, whose word the radio's front end shares, lent
    /// while the radio is at rest, by [`RunningClocks::harts`](crate::system::boot::RunningClocks::harts):
    /// who has its parts runs no radio.
    pub(crate) fn pll_power(&mut self) -> ActivePower<Plls, On<'_, P::At<instances::Pmu>>> {
        ActivePower::new(self.radio_phy.pmu_active_ck_power.lent())
    }
}

#[cfg(test)]
mod tests {
    use oer_portable_machine_model::JournalLog;
    use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;

    /// The loan writes the CPU PLL's two fields, and the word reads back so at the next loan.
    #[test]
    fn a_radio_at_rest_lends_the_plls_power() {
        let log = JournalLog::new(FromFacts);
        let mut radio = super::hooked::parts(&log);
        radio.pll_power().keep_cpu_pll();
        assert_eq!(radio.pll_power().keeps_cpu_pll(), [true; 2]);
        radio.pll_power().release_cpu_pll();
        assert_eq!(radio.pll_power().keeps_cpu_pll(), [false; 2]);
    }
}
