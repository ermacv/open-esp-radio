#![no_std]
use oer_soc_espressif_esp32s31_drivers_radio_phy::{Phy, PhyPlace, wait::WaitTally};

pub fn forge<T>(place: &mut PhyPlace<'_, T>)
where
    T: oer_portable_time_contracts_clock::Timer
        + oer_portable_time_contracts_settle::SettleCounter
        + oer_portable_time_contracts_clock::Clock
        + WaitTally,
{
    #[cfg(ui_reject)]
    let _forged = Phy(place); // ui-error: E0423
    let _ = place;
}
