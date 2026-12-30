//! MEASURE (770/9), not for main: the code's cache loads ahead, its arbitration by the start's number.

use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_drivers_cache::{CacheArbitration, L1Cache};
use oer_soc_espressif_esp32s31_hal::system::cores::Cores;
use oer_soc_espressif_family_platform_runtime::starts;

/// By turns, so that one image and one layout has the three: as the product has it; on a miss, and on a miss and a hit,
/// each with the arbitration at 0. A run that ends well takes two starts.
pub fn begins(cache: &mut L1Cache, cores: &mut Cores) {
    let start = starts::this().map_or(0, starts::Start::get);
    cores.clear_timeouts();
    let trigger = match core::hint::black_box((start / 2) % 3) {
        0 => {
            cache.arbitrate_instructions(CacheArbitration::Random);
            return;
        }
        1 => 0,
        _ => 2,
    };
    cache.arbitrate_instructions(CacheArbitration::HoldUntilFetched);
    cache.load_ahead(0x5003_0000, 0x9_8000, U32::field::<0>(trigger));
}
