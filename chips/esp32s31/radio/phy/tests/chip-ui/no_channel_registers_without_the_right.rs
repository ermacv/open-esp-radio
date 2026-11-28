#![no_std]
use core::mem::MaybeUninit;
use oer_chips_esp32s31_hal::radio::domain::{ChipPhy, PhyStateRight, RadioDomain};
use oer_chips_esp32s31_hal::radio::ieee80211::client::WifiClocked;
use oer_chips_esp32s31_radio_phy::{
    NoopPhyTargetObserver, PhyCalibrationIdentity, PhyRegisterConfig, PhyState, RomShortDelay,
    executor::wait::WaitTally,
};

pub async fn beside<'a, T>(
    timer: &'a T,
    radio: &'a mut RadioDomain,
    right: &'a mut PhyStateRight<ChipPhy>,
    memory: &'a mut MaybeUninit<PhyState>,
    clocked: &mut WifiClocked,
    identity: PhyCalibrationIdentity,
) where
    T: oer_portable_cooperate::CooperativeTimer
        + oer_portable_settle::SettleCounter
        + oer_portable_clock::Clock
        + WaitTally,
{
    let mut platform = ();
    let Ok(registered) = oer_chips_esp32s31_radio_phy::register::<_, RomShortDelay, _, _>(
        timer,
        radio,
        right,
        memory,
        &mut platform,
        PhyRegisterConfig::new(identity),
        NoopPhyTargetObserver,
    )
    .await
    else {
        return;
    };
    let mut open = registered.open;
    let mut other = ();
    #[cfg(ui_reject)]
    let _channel = clocked.channel_hal(&mut other, open.radio()); // ui-error: E0061
    let _ = (&mut other, &mut *clocked, open.radio());
}
