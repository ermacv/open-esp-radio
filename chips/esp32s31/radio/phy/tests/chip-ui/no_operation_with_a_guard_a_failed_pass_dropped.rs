#![no_std]
use oer_chips_esp32s31_radio_phy::{NoopPhyTargetObserver, RfOpen, RomShortDelay, executor::wait::WaitTally};

pub async fn after_failure<T>(open: RfOpen<'_, T, RomShortDelay>)
where
    T: oer_portable_cooperate::CooperativeTimer
        + oer_portable_settle::SettleCounter
        + oer_portable_clock::Clock
        + WaitTally,
{
    let mut platform = ();
    let Err(_failure) =
        oer_chips_esp32s31_radio_phy::track(open, &mut platform, NoopPhyTargetObserver).await
    else {
        return;
    };
    #[cfg(ui_reject)]
    let _ = open.state(); // ui-error: E0382
}
