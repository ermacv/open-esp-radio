use core::mem::size_of;
use oer_chips_esp32s31_hal::system::platform::Port;
use oer_chips_esp32s31_platform_layout::LAYOUT;
use oer_chips_family_boot::flash;
use oer_chips_family_platform_bootstrap::{self as staged, startup};
use static_cell::ConstStaticCell;

// The bootstrap's reports and panic go through the HAL's early writer.
staged::panic_handler!(Port);

staged::app_descriptor!(
    "0.1.0",
    "oer-esp32s31-bootstrap",
    LAYOUT.mmu_page_bytes
);

// The sweep's page is the family's fact the linker script aligns the
// tuning span to; the sweep keeps its own constant, held equal here.
const _: () = if oer_chips_esp32s31_platform_layout::LINK.flash_tuning_page_bytes
    != flash::TUNING_PAGE_BYTES
{
    panic!("the flash tuning sweep's page differs from the layout's");
};
const FLASH_TUNING_REFERENCE_WORDS: usize =
    LAYOUT.flash_tuning_reference_bytes as usize / size_of::<u32>();
const RUNTIME_ENTRY: usize = staged::runtime_entry(include_bytes!(env!("PSRAM_RUNTIME_BIN")));
// The harts the runtime uses: the bootstrap opens a used secondary's
// instruction bus to the cache before the handoff.
const RUNTIME_HARTS: u32 = staged::runtime_harts(include_bytes!(env!("PSRAM_RUNTIME_BIN")));
const FLASH_CAPACITY_BYTES: u32 = include!(concat!(env!("OUT_DIR"), "/flash-capacity.rs"));
// The flash offset the XIP window's base shows: the application
// partition the vendor's second stage writes this image to.
const FLASH_IMAGE: u32 = include!(concat!(env!("OUT_DIR"), "/flash-image.rs"));

// The link section is sound: the linker owns this immutable payload
// section in flash.
#[unsafe(link_section = oer_chips_family_platform_layout::section!(".psram.runtime.payload"))]
static RUNTIME_PAYLOAD: [u8; include_bytes!(env!("PSRAM_RUNTIME_BIN")).len()] =
    *include_bytes!(env!("PSRAM_RUNTIME_BIN"));

// The link section is sound: a disjoint, cold flash span, never executed
// or read after tuning.
#[unsafe(link_section = oer_chips_family_platform_layout::section!(".flash_tuning.reference"))]
static FLASH_TUNING_REFERENCE: [u32; FLASH_TUNING_REFERENCE_WORDS] = const {
    let mut words = [0_u32; FLASH_TUNING_REFERENCE_WORDS];
    let mut state = 0x31a5_c33c_u32;
    let mut index = 0_usize;
    let mut remaining: &mut [u32] = &mut words;
    while let [word, rest @ ..] = remaining {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        *word = state ^ (index as u32).rotate_left((index & 31) as u32);
        remaining = rest;
        index += 1;
    }
    words
};

// The full-page sweep reference is owned static SRAM, never the boot stack.
static FLASH_TUNING_SCRATCH: ConstStaticCell<[u32; flash::TUNING_SCRATCH_WORDS]> =
    ConstStaticCell::new([0; flash::TUNING_SCRATCH_WORDS]);

// The export is sound: the reset entry calls this symbol after stack/BSS
// initialization and its PMA program, with that program's outcome in its
// four argument registers, and no other definition has its name.
#[unsafe(no_mangle)]
extern "C" fn bootstrap_main(pma: u32, index: u32, written: u32, read: u32) -> ! {
    startup::run::<profile::S31, RUNTIME_ENTRY, RUNTIME_HARTS>(startup::Resources {
        layout: &LAYOUT,
        payload: &RUNTIME_PAYLOAD,
        tuning_reference: &FLASH_TUNING_REFERENCE,
        flash_capacity: FLASH_CAPACITY_BYTES,
        flash_image: FLASH_IMAGE,
        pma: startup::pma_outcome(pma, index, written, read),
        scratch: || FLASH_TUNING_SCRATCH.try_take().map(|words| words.as_mut_slice()),
    })
}
