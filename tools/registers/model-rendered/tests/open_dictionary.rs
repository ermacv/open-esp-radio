//! An open dictionary `RATE` of a native field.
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
    include!(concat!(env!("OUT_DIR"), "/open_dictionary.rs"));
}
use oer_tools_registers_model_rendered::{printed, println};
use pac::*;

/// The variant's rendering.
const RENDERED: &str = include_str!(concat!(env!("OUT_DIR"), "/open_dictionary.rs"));

fn rate() {
    let rate: u8 = radio::dictionaries::Rate::Extended.into();
    println!("{rate}");
}

#[test]
fn an_open_dictionary_converts_into_its_fields_native_setter_type() {
    let rust = RENDERED;
    assert!(rust.contains("impl From<Rate> for u8 {"), "{rust}");
    rate();
    assert_eq!(printed().trim(), "160");
}
