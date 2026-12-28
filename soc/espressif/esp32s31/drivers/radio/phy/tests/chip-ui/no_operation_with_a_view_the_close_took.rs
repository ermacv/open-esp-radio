#![no_std]
use oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::SensorSupply;
use oer_ip_espressif_tsens_driver::Settled;
use oer_soc_espressif_esp32s31_drivers_radio_phy::{RfOpen, wait::WaitTally};

pub fn after_close<T>(open: RfOpen<'_, '_, T>, sensor: Settled<'_, '_, SensorSupply, T>)
where
    T: oer_portable_time_contracts_clock::Timer
        + oer_portable_time_contracts_settle::SettleCounter
        + oer_portable_time_contracts_clock::Clock
        + WaitTally,
{
    let Ok(_closed) = open.close(sensor) else {
        return;
    };
    #[cfg(ui_reject)]
    let _ = open.state(); // ui-error: E0382
}
