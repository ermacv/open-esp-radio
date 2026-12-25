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
// stack memory or memory at an absolute symbol's value. Of the two sized items,
// `__runtime_payload_crc32`, is the stage-two header's 4-byte-aligned CRC word
// in the loaded image (`.runtime.header`), readable for the whole runtime;
// every bit pattern is a valid `u32`. So is `__texts_name`, the word before the read-only data
// (`.rodata`), which the image pipeline writes behind the link.
unsafe extern "C" {
    section_markers!();
    stack_markers!();
    vector_markers!();
    pub(crate) safe static _runtime_mtvt: [u8; 0];
    pub(crate) safe static _start_trap: [u8; 0];
    safe static __runtime_payload_crc32: u32;
    safe static __texts_name: u32;
}

/// The image's identity: the stage-two payload CRC-32 the image packer wrote
/// into the header and the bootstrap checked before it started the runtime
/// (`oer_soc_espressif_family_contracts_layout::stage_two`). Two builds of different
/// payloads differ in it but by chance.
pub fn payload_crc32() -> u32 {
    // The packer writes the word after the link: never the linked zero.
    oer_portable_machine_mmio::read_volatile(&__runtime_payload_crc32)
}

/// The name of the image's table of texts, which the image pipeline wrote behind the link: the
/// host shows a line by the table of this name alone.
pub fn texts_name() -> u32 {
    // The pipeline writes the word after the link: never the linked zero.
    oer_portable_machine_mmio::read_volatile(&__texts_name)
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
    pub dma_data: Range<usize>,
    pub dma_bss: Range<usize>,
    /// Each hart's SRAM interrupt stack.
    pub isr_stacks: [Range<usize>; oer_soc_espressif_family_contracts_platform::HARTS],
    /// Each hart's PSRAM task stack; an unused range is empty.
    pub stacks: [Range<usize>; oer_soc_espressif_family_contracts_platform::HARTS],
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
        dma_data: spans.dma_data,
        dma_bss: spans.dma_bss,
        isr_stacks: stack_symbols().map(|stack| stack.irq),
        stacks: stack_symbols().map(|stack| stack.task),
    }
}

/// Linker markers indexed by the chip's complete hart geometry.
pub(crate) struct HartStacks {
    pub irq: Range<usize>,
    pub task: Range<usize>,
    /// The interrupt stack's guard bytes, in an image that places them.
    #[cfg(isr_stack_guard)]
    pub guard: usize,
    /// The guard below the task stack, in an image that places it.
    #[cfg(stack_guard)]
    pub task_guard: Range<usize>,
}

pub(crate) fn stack_symbols() -> [HartStacks; oer_soc_espressif_family_contracts_platform::HARTS] {
    stack_addresses!()
}
