//! Named values of fields open for writing.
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
    include!(concat!(env!("OUT_DIR"), "/named_value_conversion.rs"));
}
use oer_tools_registers_model_rendered::{printed, println};
use pac::*;

/// The variant's rendering.
const RENDERED: &str = include_str!(concat!(env!("OUT_DIR"), "/named_value_conversion.rs"));

fn convert() {
    let argument: u8 = radio::command::Argument::Last.into();
    let level: radio::config::LevelRange = radio::config::Level::High.into();
    println!("{argument} {}", level.get());
}

#[test]
fn a_named_value_of_a_field_open_for_writing_converts_into_its_setters_type() {
    let rust = RENDERED;
    // A native setter: the name becomes the field's number, untruncated.
    assert!(rust.contains("impl From<Argument> for u8 {"), "{rust}");
    // A bounded setter whose range holds every name: the range type.
    assert!(rust.contains("impl From<Level> for LevelRange {"), "{rust}");
    // A field written only by name takes the enum itself: no conversion.
    assert!(!rust.contains("impl From<Mode> for"), "{rust}");
    convert();
    assert_eq!(printed().trim(), "255 5");
}
