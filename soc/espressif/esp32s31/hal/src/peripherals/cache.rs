//! The access counters of the L1 cache, as the adoption gives them: what each counts is the block's page.

pub use oer_soc_espressif_esp32s31_ip_cache_block::counters::{
    Bus, CacheCounters, DataBus, InstructionBus,
};
