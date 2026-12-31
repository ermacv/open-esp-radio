#![no_std]
use oer_soc_espressif_esp32s31_drivers_psram::{PsramDevices, PsramProfile, PsramWaits, bring_up};
use oer_ip_espressif_cache_block::SyncEngine;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::CachesPlaced;
use oer_ip_espressif_spi_mem_s_block::PsramMmu;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::PsramControllerPlaced;
use oer_soc_espressif_family_boot::wait::BootDeadline;
use oer_portable_time_contracts_clock::Clock;
use oer_portable_machine_mmio::Host;

/// The devices with their first clocked in memory of the caller's.
pub type Elsewhere<'a> = PsramDevices<'a, Host<'a>>;

pub fn loan<K: Clock<oer_soc_espressif_family_boot::wait::Boot> + ?Sized>(
    devices: PsramDevices<'_>,
    elsewhere: Elsewhere<'_>,
    own: PsramMmu<PsramControllerPlaced>,
    mmu: PsramMmu<PsramControllerPlaced>,
    cache: SyncEngine<'_, CachesPlaced>,
    engine: SyncEngine<'_, CachesPlaced>,
    profile: PsramProfile,
    waits: PsramWaits,
    deadline: &BootDeadline<'_, K>,
) {
    // The loan rests on the chip's own devices: one placed in memory brings
    // up nothing.
    #[cfg(ui_reject)]
    let _region = bring_up(elsewhere, mmu, engine, profile, waits, deadline); // ui-error: E0308
    let _region = bring_up(devices, own, cache, profile, waits, deadline);
    #[cfg(not(ui_reject))]
    let _ = (elsewhere, mmu, engine);
}
