#![no_std]
use oer_soc_espressif_esp32s31_drivers_radio_phy::{Phy, Rf, wait::WaitTally};

/// One view of RF at a time: it borrows the guard.
pub fn beside<T>(phy: &mut Phy<'_, '_, T>)
where
    T: oer_portable_time_contracts_clock::Timer
        + oer_portable_time_contracts_settle::SettleCounter
        + oer_portable_time_contracts_clock::Clock
        + WaitTally,
{
    let Rf::Open(open) = phy.rf() else {
        return;
    };
    #[cfg(ui_reject)]
    let _other = phy.rf(); // ui-error: E0499
    let _ = open.channel();
}
