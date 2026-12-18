#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

//! Staged-boot address map of ESP32-S31-Function-CoreBoard-1.
//!
//! The chip-neutral contract (the `Layout` type, the stage-two header, the
//! zeroed sections and the shared linker scripts) is
//! `oer-chips-family-platform-layout`. This crate's build generates the board's
//! [`LAYOUT`] from the chip facts (`oer-tools-chip-facts`: its layers from the
//! ISA to the board, `chips/esp32s31/facts/`) and the chip's stack policy,
//! for the bootstrap and the board; each value's `SOURCE:` is in those
//! files. The links read the same layout from the facts
//! (`oer-tools-chip-render`'s `link`).
//!
//! An invalid derived window is rejected during constant evaluation:
//!
//! ```compile_fail,E0080
//! use oer_chips_esp32s31_platform_layout::LAYOUT;
//! use oer_chips_family_platform_layout::Layout;
//! const INVALID: Layout = Layout { bootstrap_psram_bytes: u32::MAX, ..LAYOUT };
//! const _: () = if let Some(fault) = INVALID.fault() { panic!("{}", fault.message()); };
//! ```

include!(concat!(env!("OUT_DIR"), "/layout.rs"));

#[cfg(test)]
mod tests {
    extern crate std;

    #[test]
    fn the_boot_stage_word_is_the_last_retained_word_below_the_tail_and_nowhere_else() {
        use oer_chips_family_platform_layout::{Layout, LayoutFault};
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
