#![no_std]
use oer_chips_esp32s31_drivers_psram::{PsramDevices, PsramProfile, PsramWaits, bring_up};
use oer_chips_esp32s31_ip_i2c_ana_mst_block::{FieldValue, Request};
use oer_chips_esp32s31_ip_memspi2_block::PsramMmu;
use oer_chips_family_boot::{
    mmu::MappedRange,
    analog::AnalogBus,
    cache::{CacheGeometry, CacheSyncRegisters},
    wait::BootDeadline,
};
use oer_portable_clock::Clock;
use oer_portable_mmio::Placement;

pub fn loan<A, B, C, D, E, F, G, N, S, K>(
    devices: PsramDevices<'_, A, B, C, D, E, F, G, N>,
    again: PsramDevices<'_, A, B, C, D, E, F, G, N>,
    observed: MappedRange,
    mmu: PsramMmu,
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
    // A copied range names no owner: it lends nothing.
    let _copy = observed;
    #[cfg(ui_reject)]
    let _region = bring_up(again, observed, cache, geometry, profile, waits, deadline); // ui-error: E0308
    let _region = bring_up(devices, mmu, cache, geometry, profile, waits, deadline);
    #[cfg(not(ui_reject))]
    let _ = again;
}
