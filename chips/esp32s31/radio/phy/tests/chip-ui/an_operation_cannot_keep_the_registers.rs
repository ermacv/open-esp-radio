#![no_std]
use oer_chips_esp32s31_radio_phy::{NoopPhyTargetObserver, RfOpen, RomShortDelay, executor::wait::WaitTally};

pub fn hold<T>(mut open: RfOpen<'_, T, RomShortDelay>)
where
    T: oer_portable_cooperate::CooperativeTimer
        + oer_portable_settle::SettleCounter
        + oer_portable_clock::Clock
        + WaitTally,
{
    let _ = open.radio();
    let mut platform = ();
    let pass = oer_chips_esp32s31_radio_phy::track(open, &mut platform, NoopPhyTargetObserver);
    #[cfg(ui_reject)]
    open.radio().enable_wifi_rx(); // ui-error: E0382
    drop(pass);
}
