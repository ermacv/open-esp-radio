#![no_std]
use oer_soc_espressif_esp32s31_drivers_psram::{PsramDevices, PsramProfile, PsramWaits, bring_up};
use oer_soc_espressif_esp32s31_ip_cache_block::SyncEngine;
use oer_soc_espressif_esp32s31_ip_memspi2_block::PsramMmu;
use oer_soc_espressif_family_boot::{mmu::MappedRange, wait::BootDeadline};
use oer_portable_time_contracts_clock::Clock;

pub fn loan<K: Clock<oer_soc_espressif_family_boot::wait::Boot> + ?Sized>(
    devices: PsramDevices<'_>,
    again: PsramDevices<'_>,
    observed: MappedRange,
    mmu: PsramMmu,
    cache: SyncEngine<'_>,
    engine: SyncEngine<'_>,
    profile: PsramProfile,
    waits: PsramWaits,
    deadline: &BootDeadline<'_, K>,
) {
    // A copied range names no owner: it lends nothing.
    let _copy = observed;
    #[cfg(ui_reject)]
    let _region = bring_up(again, observed, engine, profile, waits, deadline); // ui-error: E0308
    let _region = bring_up(devices, mmu, cache, profile, waits, deadline);
    #[cfg(not(ui_reject))]
    let _ = (again, engine);
}
