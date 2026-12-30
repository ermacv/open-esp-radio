//! The radio's partitions as the root gives them out, all in one struct. The HAL has no operation on any of them: each
//! driver of the radio makes its registers of its own (`drivers/radio`), and the session puts them together and apart.

use oer_portable_machine_mmio::{ChipPlaces, Places};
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
