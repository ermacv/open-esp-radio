#![no_std]
use oer_soc_espressif_esp32s31_drivers_psram::{PsramDevices, PsramProfile, PsramWaits, bring_up};
use oer_soc_espressif_esp32s31_ip_cache_block::SyncEngine;
use oer_soc_espressif_esp32s31_ip_memspi2_block::{EntryIndex, PsramMmu};
use oer_soc_espressif_family_boot::wait::BootDeadline;
use oer_portable_time_contracts_clock::Clock;
use oer_portable_machine_mmio::Placement;

pub fn loan<A, B, C, D, E, F, G, N, S, K>(
    devices: PsramDevices<'_, A, B, C, D, E, F, G, N>,
    again: PsramDevices<'_, A, B, C, D, E, F, G, N>,
    mmu: PsramMmu,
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
    // The loan retires the MMU's owner: nothing maps the window again.
    let _region = bring_up(devices, mmu, cache, profile, waits, deadline);
    #[cfg(ui_reject)]
    let _remap = PsramMmu::read_entry(&mut { mmu }, EntryIndex::constant::<0>()); // ui-error: E0382
    let _ = (again, engine);
}
