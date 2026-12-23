//! A partition image of `SecondPeripherals`.

#[expect(
    dead_code,
    unused_imports,
    clippy::upper_case_acronyms,
    reason = "a synthetic chip's rendering, of which a test uses a part"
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
