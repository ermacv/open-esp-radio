//! An element-range sequence step over slots 1 and 2.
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
    include!(concat!(env!("OUT_DIR"), "/element_range.rs"));
}
use oer_tools_registers_model_rendered::{printed, println};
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
