#![no_std]
use oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::SensorSupply;
use oer_soc_espressif_esp32s31_drivers_radio_clocks::WifiBusHeld;
use oer_ip_espressif_tsens_driver::Settled;
use oer_soc_espressif_esp32s31_drivers_radio_phy::{NoopPhyObserver, RfOpen, wait::WaitTally};

/// A channel selection takes the view: its success gives the next, its
/// failure leaves RF out; the view it took is not used after it.
pub fn after_selection<T>(open: RfOpen<'_, '_, T>, sensor: Settled<'_, '_, SensorSupply, T>, wifi: &WifiBusHeld)
where
    T: oer_portable_time_contracts_clock::Timer
        + oer_portable_time_contracts_settle::SettleCounter
        + oer_portable_time_contracts_clock::Clock
        + WaitTally,
{
    let channel = open.channel();
    let _selected = open.select_channel(sensor, channel, wifi, &mut NoopPhyObserver);
    #[cfg(ui_reject)]
    let _ = open.state(); // ui-error: E0382
}
