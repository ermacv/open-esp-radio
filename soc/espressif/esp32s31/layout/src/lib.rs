#![no_std]
#![forbid(unsafe_code)]

//! Staged-boot address map of ESP32-S31-Function-CoreBoard-1, the windows of its memory
//! ([`memory`]) and how the devices beside the SoC are wired ([`devices`]).
//!
//! The chip-neutral contract (the `Layout` type, the stage-two header, the
//! zeroed sections and the shared linker scripts) is
//! `oer-soc-espressif-family-contracts-layout`. This crate's build generates the board's
//! [`LAYOUT`] from the chip facts (`oer-build-chip-facts`: its layers from the
//! ISA to the board, `soc/espressif/esp32s31/facts/`) and the chip's stack policy,
//! for the bootstrap and the board; each value's `SOURCE:` is in those
//! files. The links read the same layout from the facts
//! (`oer-build-chip-render`'s `link`).
//!
//! An invalid derived window is rejected during constant evaluation:
//!
//! ```compile_fail,E0080
//! use oer_soc_espressif_esp32s31_layout::LAYOUT;
//! use oer_soc_espressif_family_memory_map::Layout;
//! const INVALID: Layout = Layout { bootstrap_psram_bytes: u32::MAX, ..LAYOUT };
//! const _: () = if let Some(fault) = INVALID.fault() { panic!("{}", fault.message()); };
//! ```

include!(concat!(env!("OUT_DIR"), "/layout.rs"));

/// The flash and PSRAM MMU windows, each its virtual addresses, and the
/// MMU's page, rendered from the chip facts by the build recipe.
pub mod memory {
    include!(concat!(env!("OUT_DIR"), "/memory.rs"));
}

/// Where the chip's part, module and board wire the devices beside the
/// SoC: each device's chip select on its memory controller's command port,
/// the voltages the PSRAM runs at, and the mode the boot reads the flash in,
/// rendered from the chip facts by the build recipe.
pub mod devices {
    use oer_portable_bus_contracts_command_port::{ChipSelectLine, SpiMode};
    use oer_portable_values_voltage::{Microvolts, SupplyRange};

    include!(concat!(env!("OUT_DIR"), "/devices.rs"));
}

// The family's stage-two header is the one the facts state: its magic, ABI
// version and size, and every word where the facts' order puts it, the CRC
// the bootstrap computes among them.
const _: () = {
    use core::mem::offset_of;
    use oer_soc_espressif_family_stage_two::{self as code, Header};
    if code::MAGIC != stage_two::MAGIC
        || code::ABI_VERSION != stage_two::ABI_VERSION
        || code::HEADER_BYTES != stage_two::HEADER_BYTES
    {
        panic!("the family's stage-two magic, ABI version or size is not the facts'");
    }
    let words = [
        (offset_of!(Header, magic), stage_two::MAGIC_OFFSET),
        (
            offset_of!(Header, abi_version),
            stage_two::ABI_VERSION_OFFSET,
        ),
        (
            offset_of!(Header, load_address),
            stage_two::IMAGE_START_OFFSET,
        ),
        (offset_of!(Header, entry), stage_two::ENTRY_OFFSET),
        (
            offset_of!(Header, payload_end),
            stage_two::PAYLOAD_END_OFFSET,
        ),
        (offset_of!(Header, bss_start), stage_two::BSS_START_OFFSET),
        (offset_of!(Header, bss_end), stage_two::BSS_END_OFFSET),
        (
            offset_of!(Header, header_size),
            stage_two::HEADER_SIZE_OFFSET,
        ),
        (offset_of!(Header, text_start), stage_two::TEXT_START_OFFSET),
        (offset_of!(Header, text_end), stage_two::TEXT_END_OFFSET),
        (offset_of!(Header, harts), stage_two::USED_HARTS_OFFSET),
        (
            offset_of!(Header, payload_crc32),
            stage_two::PAYLOAD_CRC32_OFFSET,
        ),
        (
            code::CRC_OFFSET.get() as usize,
            stage_two::PAYLOAD_CRC32_OFFSET,
        ),
    ];
    let mut rest: &[(usize, usize)] = &words;
    while let [(code, stated), tail @ ..] = rest {
        if *code != *stated {
            panic!("a word of the family's stage-two header is not where the facts' order puts it");
        }
        rest = tail;
    }
};

#[cfg(test)]
mod tests {
    extern crate std;

    #[test]
    fn the_boot_stage_word_is_the_last_retained_word_below_the_tail_and_nowhere_else() {
        use oer_soc_espressif_family_memory_map::{Layout, LayoutFault};
        let layout = super::LAYOUT;
        assert_eq!(layout.boot_stage_word, 0x2e00_7fe4);
        assert_eq!(layout.fault(), None);
        for word in [
            layout.boot_stage_word + 2,
            layout.boot_stage_word + 4,
            layout.retained.origin() - 4,
            layout.retained.end(),
        ] {
            let moved = Layout {
                boot_stage_word: word,
                ..layout
            };
            assert_eq!(moved.fault(), Some(LayoutFault::BootStageWord), "{word:#x}");
        }
    }
}
