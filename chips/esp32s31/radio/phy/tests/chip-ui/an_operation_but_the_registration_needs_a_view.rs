#![no_std]
use oer_chips_esp32s31_hal::radio::domain::{ChipPhy, RadioDomain};
use oer_chips_esp32s31_radio_phy::{RomShortDelay, executor::wait::WaitTally, owner::PhyHandle};

pub fn close<T>(timer: &T, radio: &mut RadioDomain, phy: &mut PhyHandle<'_, ChipPhy>)
where
    T: oer_portable_cooperate::CooperativeTimer
        + oer_portable_settle::SettleCounter
        + oer_portable_clock::Clock
        + WaitTally,
{
    #[cfg(ui_reject)]
    let _closed = oer_chips_esp32s31_radio_phy::close::<(), RomShortDelay>(
        timer,
        radio,
        phy, // ui-error: E0308
        &mut (),
    );
    let _ = (timer, radio, phy);
}
