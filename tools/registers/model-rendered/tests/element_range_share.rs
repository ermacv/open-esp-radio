//! The task holding slots 0 and 1 of four, and a range over them.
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
    include!(concat!(env!("OUT_DIR"), "/element_range_share.rs"));
}
use oer_tools_registers_model_rendered::{printed, println};
use pac::*;

fn store() {
    let mut memory = [0x1111_1111_u32; 0x40];
    {
        let (mut task, _irq) = radio::radio0_host(&mut memory).expect("memory holds the block");
        task.store_slots();
    }
    println!("{:08x?}", &memory[0x40 / 4..0x50 / 4]);
}

#[test]
fn an_element_range_over_a_part_s_share_of_an_array_writes_only_that_share() {
    store();
    assert_eq!(printed().trim(), "[deadbeef, deadbeef, 11111111, 11111111]");
}
