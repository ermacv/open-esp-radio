#![no_std]
use oer_chips_esp32s31_hal::radio::domain::{ChipPhy, RadioDomain};
use oer_chips_esp32s31_radio_phy::{
    NoopPhyTargetObserver, PhyCalibrationIdentity, PhyRegisterConfig, RomShortDelay,
    executor::wait::WaitTally,
    owner::{PhyHandle, RfCold},
};

pub async fn down<T>(
    timer: &T,
    radio: &mut RadioDomain,
    mut phy: PhyHandle<'_, ChipPhy>,
    cold: RfCold<ChipPhy>,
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
        cold,
        &mut (),
        PhyRegisterConfig::new(identity),
        NoopPhyTargetObserver,
    )
    .await
    else {
        return;
    };
    let open = registered.open;
    #[cfg(ui_reject)]
    let _down = oer_chips_esp32s31_radio_phy::take_down::<RomShortDelay>(timer, radio, phy); // ui-error: E0505
    let _ = open.state();
}
