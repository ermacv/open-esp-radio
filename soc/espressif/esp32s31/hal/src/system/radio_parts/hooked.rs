//! The radio's root over a journal of register accesses, or over what stands before one: for the tests of whoever
//! makes an owner of its partitions.

use oer_portable_machine_mmio::hook::{Hook, HookedPlaces};
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{BootClocks, Share, holder, node};
use oer_soc_espressif_esp32s31_pac::ownership::{
    AnalogBusPeripherals, BootPeripherals, CoexistencePeripherals, MacLocalTimePeripherals,
    RadioClockPeripherals, RadioPhyPeripherals, SharedRadioPeripherals,
    TemperatureSensorPeripherals, WifiInterruptPeripherals, WifiMacPeripherals,
    WifiRxDmaPeripherals,
};

use super::RadioParts;

/// The radio's partitions over the memories of `log`, a journal or what stands before one. They
/// have no DMA memory, which a test that needs it gives.
pub fn parts<H: Hook>(log: &H) -> RadioParts<HookedPlaces<'_, H>> {
    RadioParts {
        wifi_mac: WifiMacPeripherals::hooked(log),
        wifi_rx_dma: WifiRxDmaPeripherals::hooked(log),
        wifi_interrupts: WifiInterruptPeripherals::hooked(log),
        mac_local_time: MacLocalTimePeripherals::hooked(log),
        radio_clocks: RadioClockPeripherals::hooked(log),
        radio_phy: RadioPhyPeripherals::hooked(log),
        coexistence: CoexistencePeripherals::hooked(log),
        shared_radio: SharedRadioPeripherals::hooked(log),
        analog_bus: AnalogBusPeripherals::hooked(log),
        temperature_sensor: TemperatureSensorPeripherals::hooked(log),
        dma: 0..0,
    }
}

/// The radio's share of a clock tree over the memories of `log`. No access.
pub fn reference<H: Hook>(log: &H) -> Share<node::Reference160, holder::Radio> {
    let boot = BootPeripherals::hooked(log);
    let (_trunk, shares) = BootClocks::new(boot.hp_sys_clkrst_boot_clock).share_out();
    shares.radio
}
