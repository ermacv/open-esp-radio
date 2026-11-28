#![no_std]
use oer_chips_esp32s31_hal::radio::domain::{ChipPhy, RadioDomain};
use oer_chips_esp32s31_radio_phy::{
    NoopPhyTargetObserver, PhyCalibrationIdentity, PhyRegisterConfig, RomShortDelay,
    executor::wait::WaitTally,
    owner::PhyHandle,
};

pub async fn again<T>(
    timer: &T,
    radio: &mut RadioDomain,
    mut phy: PhyHandle<'_, ChipPhy>,
    identity: PhyCalibrationIdentity,
) where
    T: oer_portable_cooperate::CooperativeTimer
        + oer_portable_settle::SettleCounter
        + oer_portable_clock::Clock
        + WaitTally,
{
    let Ok(registered) = oer_chips_esp32s31_radio_phy::register::<(), RomShortDelay, _>(
        timer,
        radio,
        &mut phy,
        &mut (),
        PhyRegisterConfig::new(identity),
        NoopPhyTargetObserver,
    )
    .await
    else {
        return;
    };
    let open = registered.open;
    let mut platform = ();
    let _ = &mut platform;
    #[cfg(ui_reject)]
    let _again = oer_chips_esp32s31_radio_phy::register::<(), RomShortDelay, _>(
        timer,
        radio,
        &mut phy, // ui-error: E0499
        &mut platform,
        PhyRegisterConfig::new(identity),
        NoopPhyTargetObserver,
    );
    let _ = open.state();
}
