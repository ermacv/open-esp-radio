//! The caches' clocks (`CACHE_CTRL0`): one device, [`CacheClock`], which goes with the
//! caches.

use oer_portable_machine_mmio::Placement;
use oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::HpSysClkrstCacheClock;

use crate::Placed;

/// The word of the caches' clocks.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct CacheClock<P: Placement = Placed> {
    part: HpSysClkrstCacheClock<P>,
}

impl<P: Placement> CacheClock<P> {
    /// The device over its partition.
    pub const fn new(part: HpSysClkrstCacheClock<P>) -> Self {
        Self { part }
    }

    /// Hold the clocks of the CPU's and the ROM's path to the caches open
    /// (`REG_*_CLK_FORCE_ON`), so that none closes by itself while the caches
    /// rest; the word's gates and resets stay as they are.
    ///
    /// SOURCE: ESP_IDF_4D80C1B2_S31_CACHE_CLK_INIT.
    pub fn hold_open(&mut self) {
        self.part.modify_cache_ctrl0(|w| {
            w.set_reg_cpu_acache_cpu_clk_force_on()
                .set_reg_rom_acache_mem_clk_force_on()
                .set_reg_cpu_cache_cpu_clk_force_on()
                .set_reg_mspi_cache_sys_clk_force_on();
        });
    }
}
