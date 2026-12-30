//! MEASURE (770/9), not for main: the code's cache loads ahead, its arbitration by the start's number.

use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_drivers_cache::{CacheArbitration, L1Cache};
use oer_soc_espressif_esp32s31_hal::system::cores::Cores;
use oer_soc_espressif_family_platform_runtime::starts;

/// 0 on a miss, 2 on a miss and a hit, 3 off.
pub const TRIGGER: u32 = 0;
/// `None`: 2 at each third start, 0 at the others. A fault takes one start more, so the runs go by turns.
pub const ALWAYS: Option<CacheArbitration> = None;

/// Switch it on over the image's `.text`, 0x500368c8 to 0x500c3868 as built.
pub fn begins(cache: &mut L1Cache, cores: &mut Cores) {
    let start = starts::this().map_or(0, starts::Start::get);
    let arbitration = ALWAYS.unwrap_or(if start.is_multiple_of(3) {
        CacheArbitration::Random
    } else {
        CacheArbitration::HoldUntilFetched
    });
    cores.clear_timeouts();
    let trigger = core::hint::black_box(TRIGGER);
    cache.arbitrate_instructions(arbitration);
    if trigger != 3 {
        cache.load_ahead(0x5003_0000, 0x9_4000, U32::field::<0>(trigger));
    }
}
