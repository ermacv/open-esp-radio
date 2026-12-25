#![no_std]
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::ChipPlacement;
use oer_soc_espressif_esp32s31_drivers_temperature_sensor::Settled;
use oer_soc_espressif_esp32s31_drivers_radio_phy::{RfOpen, wait::WaitTally};

pub fn after_close<T>(open: RfOpen<'_, '_, T>, sensor: Settled<'_, '_, ChipPlacement, T>)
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
