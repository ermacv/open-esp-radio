//! `RADIO1.RAD_EVENTS` a record word.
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
    include!(concat!(env!("OUT_DIR"), "/record_word.rs"));
}
use oer_tools_registers_model_rendered::{printed, println};
use pac::*;

fn record() {
    let mut memory = [0_u32; 0x40];
    memory[0x0c / 4] = 0xfedc_ba98;
    let before = memory;
    {
        let owner = radio::SecondEvents::host(&mut memory).expect("memory holds the block");
        let copy = owner;
        let whole: u32 = owner.read_events().record_word();
        println!("{whole:08x} {:08x}", copy.read_events().record_word());
    }
    assert_eq!(memory, before);
}

#[test]
fn a_record_word_is_the_read_value_whole_with_its_unknown_bits() {
    record();
    assert_eq!(printed().trim(), "fedcba98 fedcba98");
}
