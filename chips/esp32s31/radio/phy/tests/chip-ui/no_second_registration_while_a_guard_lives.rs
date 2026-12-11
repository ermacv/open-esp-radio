#![no_std]
use core::mem::MaybeUninit;
use oer_chips_esp32s31_hal::radio::domain::{ChipPhy, PhyStateRight, RadioDomain};
use oer_chips_esp32s31_radio_phy::{
    NoopPhyTargetObserver, PhyCalibrationIdentity, PhyRegisterConfig, PhyState, RomShortDelay,
    executor::wait::WaitTally,
};

pub async fn again<'a, T>(
    timer: &'a T,
    radio: &'a mut RadioDomain,
    right: &'a mut PhyStateRight<ChipPhy>,
    memory: &'a mut MaybeUninit<PhyState>,
    other: (&'a mut PhyStateRight<ChipPhy>, &'a mut MaybeUninit<PhyState>),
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
    let open = registered.open;
    let _ = &other;
    #[cfg(ui_reject)]
    let _again = oer_chips_esp32s31_radio_phy::register::<_, RomShortDelay, _, _>(
        timer,
        radio, // ui-error: E0499
        other.0,
        other.1,
        &mut platform,
        PhyRegisterConfig::new(identity),
        NoopPhyTargetObserver,
    );
    let _ = open.state();
}
