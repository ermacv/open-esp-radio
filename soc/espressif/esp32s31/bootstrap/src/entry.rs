use oer_portable_values_address_space::{Address, Offset};
use oer_soc_espressif_esp32s31_platform_layout::LAYOUT;
use oer_soc_espressif_family_boot::mmu::Flash;
use oer_soc_espressif_family_platform_bootstrap::{self as staged, startup};

staged::panic_handler!();

staged::app_descriptor!(
    "0.1.0",
    "oer-esp32s31-bootstrap",
    LAYOUT.mmu_page_bytes
);

const RUNTIME_ENTRY: usize = staged::runtime_entry(include_bytes!(env!("PSRAM_RUNTIME_BIN")));
// The harts the runtime uses: the bootstrap opens a used secondary's
// instruction bus to the cache before the handoff.
const RUNTIME_HARTS: staged::UsedHarts =
    staged::runtime_harts(include_bytes!(env!("PSRAM_RUNTIME_BIN")));
// The image is here, so here its length is counted against the boot's budget.
const _: () = {
    let image = include_bytes!(env!("PSRAM_RUNTIME_BIN"));
    let Some(octets) = staged::runtime_staged(image) else {
        panic!("what an image takes fits 32 bits");
    };
    if !profile::is_in_time_unread(octets) {
        panic!("a start of this image that nobody reads fits the boot's budget");
    }
};
const FLASH_CAPACITY: Offset =
    Offset::new(include!(concat!(env!("OUT_DIR"), "/flash-capacity.rs")));
// The flash address the XIP window's base shows: the application
// partition the vendor's second stage writes this image to.
const FLASH_IMAGE: Address<Flash> =
    Address::new(include!(concat!(env!("OUT_DIR"), "/flash-image.rs")));

// The link section is sound: the linker owns this immutable payload
// section in flash.
#[expect(unsafe_code, reason = "the payload lies in its own flash section")]
#[unsafe(link_section = oer_soc_espressif_family_contracts_layout::section!(".psram.runtime.payload"))]
static RUNTIME_PAYLOAD: [u8; include_bytes!(env!("PSRAM_RUNTIME_BIN")).len()] =
    *include_bytes!(env!("PSRAM_RUNTIME_BIN"));

// The link section is sound: a disjoint, cold flash span, never executed
// or read after tuning.
#[expect(unsafe_code, reason = "the reference lies in its own flash section")]
#[unsafe(link_section = oer_soc_espressif_family_contracts_layout::section!(".flash_tuning.reference"))]
static FLASH_TUNING_REFERENCE: profile::TuningPages = const {
    let mut pages: profile::TuningPages = [[0; _]; _];
    let mut state = 0x31a5_c33c_u32;
    let mut index = 0_usize;
    let mut remaining: &mut [u32] = pages.as_flattened_mut();
    while let [word, rest @ ..] = remaining {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        *word = state ^ (index as u32).rotate_left((index & 31) as u32);
        remaining = rest;
        index += 1;
    }
    pages
};

// The export is sound: the reset entry calls this symbol after stack/BSS
// initialization and its PMA program, with that program's outcome in its
// four argument registers, and no other definition has its name.
// Inside a constant's block it has no name here: only the entry reaches it.
const _: () = {
    #[expect(
        unsafe_code,
        reason = "the reset entry calls it by its name, and it starts the cold boot"
    )]
    #[unsafe(no_mangle)]
    extern "C" fn bootstrap_main(pma: u32, index: u32, written: u32, read: u32) -> ! {
        let resources = start::Resources {
            layout: &LAYOUT,
            payload: &RUNTIME_PAYLOAD,
            harts: RUNTIME_HARTS,
            tuning_reference: &FLASH_TUNING_REFERENCE,
            flash_capacity: FLASH_CAPACITY,
            flash_image: FLASH_IMAGE,
            pma: startup::pma_outcome(pma, index, written, read),
        };
        // SAFETY: the payload is the runtime image the pipeline linked for
        // this chip and layout and packed into this build; its entry and
        // harts above are read from the same bytes. The reset entry calls
        // this once, on hart 0.
        unsafe { start::run::<RUNTIME_ENTRY>(resources) }
    }
};
