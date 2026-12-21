#![no_std]
use oer_chips_esp32s31_drivers_psram::{PsramDevices, PsramProfile, PsramWaits, bring_up};
use oer_chips_esp32s31_ip_i2c_ana_mst_block::{FieldValue, Request};
use oer_chips_esp32s31_ip_memspi2_block::PsramMmu;
use oer_chips_family_boot::{
    analog::AnalogBus,
    cache::{CacheGeometry, CacheSyncRegisters},
    wait::BootDeadline,
};
use oer_portable_clock::Clock;
use oer_portable_mmio::Placement;

pub fn loan<A, B, C, D, E, F, G, N, S, K, M: Placement>(
    devices: PsramDevices<'_, A, B, C, D, E, F, G, N>,
    again: PsramDevices<'_, A, B, C, D, E, F, G, N>,
    foreign: PsramMmu<M>,
    own: PsramMmu,
    cache: &mut S,
    geometry: CacheGeometry<S::Map>,
    profile: PsramProfile,
    waits: PsramWaits,
    deadline: &BootDeadline<'_, K>,
) where
    A: Placement,
    B: Placement,
    C: Placement,
    D: Placement,
    E: Placement,
    F: Placement,
    G: Placement,
    N: AnalogBus<Value = FieldValue<Request>>,
    N::Fault: Copy,
    S: CacheSyncRegisters,
    S::Map: Copy,
    K: Clock + ?Sized,
{
    // The loan takes the fixed-place MMU alone, never one placed elsewhere.
    #[cfg(ui_reject)]
    let _region = bring_up(again, foreign, cache, geometry, profile, waits, deadline); // ui-error: E0308
    let _region = bring_up(devices, own, cache, geometry, profile, waits, deadline);
    #[cfg(not(ui_reject))]
    let _ = (again, foreign);
}
