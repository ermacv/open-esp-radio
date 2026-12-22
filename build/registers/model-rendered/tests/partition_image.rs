//! A partition image of `SecondPeripherals`.
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        clippy::expect_used,
        clippy::unwrap_used,
        clippy::panic,
        clippy::indexing_slicing,
        clippy::erasing_op,
        clippy::identity_op,
        clippy::upper_case_acronyms,
        clippy::cast_possible_truncation,
        clippy::cast_lossless,
        unused,
        clippy::double_parens,
        reason = "test code: what the in-tests options of clippy.toml do not cover, in the \
                  programs outside the tests' functions and in the synthetic chip's \
                  rendering, which each test uses in part"
    )
)]

mod pac {
    include!(concat!(env!("OUT_DIR"), "/partition_image.rs"));
}
use oer_build_registers_model_rendered::{printed, println};
use pac::*;

/// The variant's rendering.
const RENDERED: &str = include_str!(concat!(env!("OUT_DIR"), "/partition_image.rs"));

fn image() {
    let mut config = [0_u32; 0x40];
    config[0] = 0xdead_beef;
    let mut events = [0_u32; 0x40];
    events[0x0c / 4] = 0x8000_0003;
    let second = radio::Second::host(&mut config).expect("memory holds the block");
    let view = radio::SecondEvents::host(&mut events).expect("memory holds the block");
    println!(
        "{:x?} {:x?}",
        radio::Second::<oer_portable_machine_mmio::Host<'_>>::SECOND_IMAGE_OFFSETS,
        radio::SecondEvents::<oer_portable_machine_mmio::Host<'_>>::SECOND_IMAGE_OFFSETS,
    );
    println!(
        "{:08x} {:08x}",
        second.second_image(0).expect("word 0"),
        view.second_image(0).expect("word 0")
    );
    println!("{:?}", second.second_image(1));
}

#[test]
fn a_partition_image_reads_each_part_s_readable_words_whole() {
    let rust = RENDERED;
    // Radio 0's partition reads no image.
    assert_eq!(
        rust.matches("pub const SECOND_IMAGE_OFFSETS").count(),
        2,
        "{rust}"
    );
    image();
    assert_eq!(
        printed().lines().collect::<Vec<_>>(),
        ["[0] [c]", "deadbeef 80000003", "None"]
    );
}
