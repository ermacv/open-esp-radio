//! An element-range sequence step over slots 1 and 2.

#[expect(
    dead_code,
    unused_imports,
    clippy::upper_case_acronyms,
    reason = "a synthetic chip's rendering, of which a test uses a part"
)]
mod pac {
    include!(concat!(env!("OUT_DIR"), "/element_range.rs"));
}
use oer_build_registers_model_rendered::{printed, println};
use pac::*;

/// The variant's rendering.
const RENDERED: &str = include_str!(concat!(env!("OUT_DIR"), "/element_range.rs"));

fn store() {
    let mut memory = [0x1111_1111_u32; 0x40];
    {
        let (mut task, _irq) = radio::radio0_host(&mut memory).expect("memory holds the block");
        task.store_slots();
    }
    println!("{:08x?}", &memory[0x40 / 4..0x50 / 4]);
}

#[test]
fn an_element_range_is_one_accessor_over_its_elements_in_order() {
    let rust = RENDERED;
    assert_eq!(rust.matches("pub fn store_slots(").count(), 1, "{rust}");
    assert!(!rust.contains("pub fn store_slots_rad_slot"), "{rust}");
    store();
    // Elements 1 and 2 hold the whole image, undeclared bits included;
    // elements 0 and 3 are untouched.
    assert_eq!(printed().trim(), "[11111111, deadbeef, deadbeef, 11111111]");
}
