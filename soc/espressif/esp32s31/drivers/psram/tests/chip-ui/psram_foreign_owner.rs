#![no_std]
use oer_soc_espressif_esp32s31_drivers_psram::{PsramDevices, PsramProfile, PsramWaits, bring_up};
use oer_soc_espressif_esp32s31_ip_cache_block::SyncEngine;
use oer_soc_espressif_esp32s31_ip_memspi2_block::PsramMmu;
use oer_soc_espressif_family_boot::wait::BootDeadline;
use oer_portable_time_contracts_clock::Clock;
use oer_portable_machine_mmio::Placement;

pub fn loan<A, B, C, D, E, F, G, N, S, K, M: Placement>(
    devices: PsramDevices<'_, A, B, C, D, E, F, G, N>,
    again: PsramDevices<'_, A, B, C, D, E, F, G, N>,
    foreign: PsramMmu<M>,
    own: PsramMmu,
    cache: SyncEngine<'_, S>,
    engine: SyncEngine<'_, S>,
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
    N: Placement,
    S: Placement,
    K: Clock + ?Sized,
{
    // The loan takes the fixed-place MMU alone, never one placed elsewhere.
    #[cfg(ui_reject)]
    let _region = bring_up(again, foreign, engine, profile, waits, deadline); // ui-error: E0308
    let _region = bring_up(devices, own, cache, profile, waits, deadline);
    #[cfg(not(ui_reject))]
    let _ = (again, foreign, engine);
}
