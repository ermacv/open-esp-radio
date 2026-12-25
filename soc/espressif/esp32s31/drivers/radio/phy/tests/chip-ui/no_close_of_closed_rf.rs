#![no_std]
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::ChipPlacement;
use oer_soc_espressif_esp32s31_drivers_temperature_sensor::Settled;
use oer_soc_espressif_esp32s31_drivers_radio_phy::{RfClosed, RfOpen, wait::WaitTally};

/// Each state of RF has its own operations: a close is open RF's.
pub fn twice<T>(open: RfOpen<'_, '_, T>, sensor: Settled<'_, '_, ChipPlacement, T>)
where
    T: oer_portable_time_contracts_clock::Timer
        + oer_portable_time_contracts_settle::SettleCounter
        + oer_portable_time_contracts_clock::Clock
        + WaitTally,
{
    let Ok(closed) = open.close(sensor) else {
        return;
    };
    #[cfg(ui_reject)]
    let _twice = closed.close(sensor); // ui-error: E0599
    let _: RfClosed<'_, '_, T> = closed;
}
