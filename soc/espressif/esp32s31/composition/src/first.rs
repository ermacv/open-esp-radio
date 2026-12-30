//! MEASURE (770/16), not for main: the data cache's critical word first, on at every even start.

use oer_soc_espressif_esp32s31_drivers_cache::L1Cache;
use oer_soc_espressif_family_platform_runtime::starts;

pub fn begins(cache: &mut L1Cache) {
    let start = starts::this().map_or(0, starts::Start::get);
    cache.data_word_first(core::hint::black_box(start) == u32::MAX);
}
