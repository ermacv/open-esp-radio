//! Where the runtime linker script placed the image's sections and stacks,
//! as an image checks them at boot.

use core::ops::Range;
use core::ptr::addr_of;

include!(concat!(env!("OUT_DIR"), "/section-symbols.rs"));
include!(concat!(env!("OUT_DIR"), "/stack-symbols.rs"));
include!(concat!(env!("OUT_DIR"), "/vector-markers.rs"));

#[expect(unsafe_code, reason = "the linker script symbols")]
// The block is sound: the runtime linker script and generated vectors define these address
// markers. Zero-size byte arrays and repr(C) VectorEntry markers read no code,
// stack memory or memory at an absolute symbol's value. The two sized items are
// 4-byte-aligned words that the scripts place, readable for the whole runtime and
// valid by every bit pattern: `__runtime_payload_crc32`, the stage-two header's CRC word
// in the loaded image (`.runtime.header`), and `__runtime_code_spans`, whose length the
// render of the script and of this declaration share, in `.critical.data`.
unsafe extern "C" {
    section_markers!();
    stack_markers!();
    vector_markers!();
    pub(crate) safe static _runtime_mtvt: [u8; 0];
    pub(crate) safe static _start_trap: [u8; 0];
    safe static __runtime_payload_crc32: u32;
}

/// The image's identity: the stage-two payload CRC-32 the image packer wrote
/// into the header and the bootstrap checked before it started the runtime
/// (`oer_soc_espressif_family_contracts_layout::stage_two`). Two builds of different
/// payloads differ in it but by chance.
pub fn payload_crc32() -> u32 {
    // The packer writes the word after the link: never the linked zero.
    oer_portable_machine_mmio::read_volatile(&__runtime_payload_crc32)
}

/// The ends of each span that holds the image's code: its text, the strict code and the hot one.
///
/// The link writes them as words of the SRAM. An array of the symbols' addresses is a constant, and the
/// compiler may put a constant's words into the code that reads it, wherever the array lies: the fatal
/// path would then name memory that it may not touch.
#[cfg(chip_vectors)]
pub(crate) fn code_spans() -> [[u32; 2]; CODE_SPANS] {
    __runtime_code_spans
}

/// The linked image's sections and stacks, as address ranges.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Sections {
    /// The loaded image, from its first byte to the end of its payload.
    pub image: Range<usize>,
    /// Where the initialized data's image is loaded.
    pub data_load_start: usize,
    pub data: Range<usize>,
    /// The PSRAM BSS the bootstrap clears and the runtime clears again.
    pub bss: Range<usize>,
    /// The SRAM interrupt text and data.
    pub isr: Range<usize>,
    /// The whole of the memory an engine reads and writes by itself, and nothing else.
    pub dma: Range<usize>,
}

fn range(start: *const [u8; 0], end: *const [u8; 0]) -> Range<usize> {
    start as usize..end as usize
}

/// The linked image's sections and stacks.
pub fn sections() -> Sections {
    let spans = spans();
    Sections {
        image: spans.image,
        data_load_start: spans.data_load_start,
        data: spans.data,
        bss: spans.bss,
        isr: spans.isr,
        dma: spans.dma,
    }
}

/// Linker markers indexed by the chip's complete hart geometry.
pub(crate) struct HartStacks {
    /// The task stack, in an image that paints it.
    #[cfg(stack_paint)]
    pub task: Range<usize>,
    /// The interrupt stack's guard bytes, in an image that places them.
    #[cfg(isr_stack_guard)]
    pub guard: usize,
    /// The guard below the task stack, in an image that places it.
    #[cfg(stack_guard)]
    pub task_guard: Range<usize>,
}

/// Each hart's interrupt stack, empty where the image gives it none.
#[inline(always)]
pub(crate) fn isr_stacks() -> [Range<usize>; oer_soc_espressif_family_contracts_platform::HARTS] {
    isr_stack_addresses!()
}

pub(crate) fn stack_symbols() -> [HartStacks; oer_soc_espressif_family_contracts_platform::HARTS] {
    stack_addresses!()
}
