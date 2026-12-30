#![no_std]
use oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::SensorSupply;
use oer_soc_espressif_esp32s31_drivers_radio_clocks::WifiBusHeld;
use oer_ip_espressif_tsens_driver::Settled;
use oer_soc_espressif_esp32s31_drivers_radio_phy::{NoopPhyObserver, RfOpen, wait::WaitTally, tracking::Decided};

pub fn hold<T>(mut open: RfOpen<'_, '_, T>, sensor: Settled<'_, '_, SensorSupply, T>, decided: Decided, wifi: &WifiBusHeld)
where
    T: oer_portable_time_contracts_clock::Timer
        + oer_portable_time_contracts_settle::SettleCounter
        + oer_portable_time_contracts_clock::Clock
        + WaitTally,
{
    let _ = open.hardware();
    let pass = open.track(sensor, NoopPhyObserver, decided, wifi);
    #[cfg(ui_reject)]
    let _ = open.hardware(); // ui-error: E0382
    drop(pass);
}
