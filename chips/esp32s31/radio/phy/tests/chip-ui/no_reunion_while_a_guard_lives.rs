#![no_std]
use core::mem::MaybeUninit;
use oer_chips_esp32s31_hal::radio::domain::RadioDomain;
use oer_chips_esp32s31_hal::system::root::{ProtocolPartitions, RadioHardware};
use oer_chips_esp32s31_radio_phy::{
    NoopPhyTargetObserver, PhyCalibrationIdentity, PhyRegisterConfig, PhyState, RomShortDelay,
    executor::wait::WaitTally,
};
use oer_portable_memory::Occupied;

pub async fn reunite<T>(
    timer: &T,
    mut shared: Occupied<'_, RadioDomain>,
    mut partitions: ProtocolPartitions,
    memory: &mut MaybeUninit<PhyState>,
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
        &mut shared,
        &mut partitions.phy,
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
    #[cfg(ui_reject)]
    let _hardware = RadioHardware::reunite(
        shared, // ui-error: E0505
        partitions, // ui-error: E0505
    );
    let _ = open.state();
}
