//! The access counters of the L1 cache, as the adoption gives them: what each counts is the block's page.

use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::CachesPlaced;

pub use oer_ip_espressif_cache_block::counters::{Bus, DataBus, InstructionBus};

/// The counters at the chip's place of the caches.
pub type CacheCounters = oer_ip_espressif_cache_block::counters::CacheCounters<CachesPlaced>;
