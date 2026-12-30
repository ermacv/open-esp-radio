//! The radio's root over a journal of register accesses, or over what stands before one: for the tests of whoever
//! makes an owner of its partitions.

use oer_portable_machine_mmio::hook::{Hook, HookedPlaces};
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::BootClocks;
use oer_soc_espressif_esp32s31_pac::ownership::{
    AnalogBusPeripherals, BootPeripherals, CoexistencePeripherals, MacLocalTimePeripherals,
    RadioClockPeripherals, RadioPhyPeripherals, SharedRadioPeripherals,
    TemperatureSensorPeripherals, WifiInterruptPeripherals, WifiMacPeripherals,
    WifiRxDmaPeripherals,
};

use super::{
    clocks::{RadioClocks, Reference},
    partitions::RadioParts,
    places::RadioPlaces,
};
/// The modules of the modem's clocks, by which a test asks what is held.
pub use oer_soc_espressif_esp32s31_knowledge::modem_clock::ModemClockModule;

/// Whether `module` is held, which the clocks tell a test alone: a guard is what a product knows it by.
pub fn holds<P: RadioPlaces>(clocks: &RadioClocks<P>, module: ModemClockModule) -> bool {
    clocks.holds(module)
}

/// The radio's partitions over the memories of `log`, a journal or what stands before one.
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
    }
}

/// The radio's share of a clock tree over the memories of `log`. No access.
pub fn reference<H: Hook>(log: &H) -> Reference {
    let boot = BootPeripherals::hooked(log);
    let (_trunk, shares) = BootClocks::new(boot.hp_sys_clkrst_boot_clock).share_out();
    shares.radio
}
