#![no_std]
use oer_soc_espressif_esp32s31_drivers_psram::{PsramDevices, PsramProfile, PsramWaits, bring_up};
use oer_ip_espressif_cache_block::SyncEngine;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::CachesPlaced;
use oer_ip_espressif_spi_mem_s_block::PsramMmu;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::PsramControllerPlaced;
use oer_soc_espressif_family_boot::{mmu::MappedRange, wait::BootDeadline};
use oer_portable_time_contracts_clock::Clock;

pub fn loan<K: Clock<oer_soc_espressif_family_boot::wait::Boot> + ?Sized>(
    devices: PsramDevices<'_>,
    again: PsramDevices<'_>,
    observed: MappedRange,
    mmu: PsramMmu<PsramControllerPlaced>,
    cache: SyncEngine<'_, CachesPlaced>,
    engine: SyncEngine<'_, CachesPlaced>,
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
