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
//! [`LAYOUT`] from the chip facts (`oer-chips-family-facts`: its layers from the
//! ISA to the board, `chips/esp32s31/facts/`) and the chip's stack policy,
//! for the bootstrap, the board, and the build scripts of every image; each
//! value's `SOURCE:` is in those files. With the `build` feature, [`build`]
//! links a binary with the shared scripts and this chip's ROM script
//! (generated in this crate's build directory).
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

#[cfg(feature = "build")]
pub mod build {
    //! Link a binary of this board with the shared linker scripts.
    extern crate std;

    use std::path::Path;

    include!(concat!(env!("OUT_DIR"), "/stack-sizes.rs"));

    fn linker_dir() -> std::path::PathBuf {
        Path::new(env!("OUT_DIR")).to_path_buf()
    }

    /// Link binary `bin` as a stage-two runtime of this board.
    pub fn configure_runtime(bin: &str) -> Result<(), std::boxed::Box<dyn std::error::Error>> {
        oer_chips_family_platform_layout::build::configure_runtime(
            bin,
            &super::LAYOUT,
            &super::LINK,
            const { super::LAYOUT.runtime_psram().expect("runtime PSRAM fits") },
            &linker_dir(),
            STACK_SIZES,
        )
    }

    /// The linker arguments of a stage-two runtime of this board, for the
    /// image pipeline to hand the image linker; `variable` reads the image's
    /// stack allocations and layout seed.
    pub fn runtime_link_arguments(
        variable: &dyn Fn(&str) -> Option<std::string::String>,
    ) -> Result<std::vec::Vec<std::string::String>, std::boxed::Box<dyn std::error::Error>> {
        Ok(oer_chips_family_platform_layout::build::runtime(
            &super::LAYOUT,
            &super::LINK,
            const { super::LAYOUT.runtime_psram().expect("runtime PSRAM fits") },
            &linker_dir(),
            STACK_SIZES,
            variable,
        )?
        .linker_arguments())
    }

    /// Link binary `bin` as this board's Flash-resident bootstrap.
    pub fn configure_bootstrap(bin: &str) -> Result<(), std::string::String> {
        oer_chips_family_platform_layout::build::configure_bootstrap(
            bin,
            &super::LAYOUT,
            const { super::LAYOUT.runtime_psram().expect("runtime PSRAM fits") },
            const {
                super::LAYOUT
                    .bootstrap_flash_text()
                    .expect("bootstrap Flash text fits")
            },
            &super::LINK,
            &linker_dir(),
        )
    }
}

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

    #[test]
    fn the_linker_inputs_are_generated_from_the_tracked_facts() {
        let (facts, _) = oer_chips_family_facts::generate::tracked("esp32s31").expect("chip facts");
        let rom = facts.rom.as_ref().expect("ROM facts");
        let out = std::path::Path::new(env!("OUT_DIR"));
        let script = std::fs::read_to_string(out.join(super::LAYOUT.rom_script))
            .expect("generated ROM script");
        assert_eq!(
            script,
            oer_chips_family_facts::generate::rom_script(rom).expect("ROM generation")
        );
        assert_eq!(
            std::fs::read(out.join("dma-window.x")).expect("staged DMA fragment"),
            include_bytes!("../linker/dma-window.x")
        );
    }
}
