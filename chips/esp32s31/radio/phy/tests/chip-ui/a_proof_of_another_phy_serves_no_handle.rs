#![no_std]
use oer_chips_esp32s31_hal::{
    radio::domain::RadioDomain,
};
use oer_chips_esp32s31_radio_phy::{
    NoopPhyTargetObserver, RomShortDelay,
    executor::wait::WaitTally,
    owner::RfOpen,
};

pub fn other<T, Q>(timer: &T, radio: &mut RadioDomain, open: RfOpen<'_, '_, Q>) where
    T: oer_portable_cooperate::CooperativeTimer
        + oer_portable_settle::SettleCounter
        + oer_portable_clock::Clock
        + WaitTally,
{
    let mut platform = ();
    #[cfg(ui_reject)]
    let _pass = oer_chips_esp32s31_radio_phy::track::<(), RomShortDelay, _>(
        timer,
        radio,
        open, // ui-error: E0308
        &mut platform,
        NoopPhyTargetObserver,
    );
    let _ = (timer, radio, open, &mut platform);
}
