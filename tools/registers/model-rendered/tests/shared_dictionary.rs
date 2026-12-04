//! Two fields of one dictionary `LANE`.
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
    include!(concat!(env!("OUT_DIR"), "/shared_dictionary.rs"));
}
use oer_tools_registers_model_rendered::{printed, println};
use pac::*;

/// The variant's rendering.
const RENDERED: &str = include_str!(concat!(env!("OUT_DIR"), "/shared_dictionary.rs"));

fn lanes() {
    let rx: fn(radio::enable::R) -> radio::dictionaries::Lane = radio::enable::R::rx;
    let tx: fn(radio::enable::R) -> radio::dictionaries::Lane = radio::enable::R::tx;
    let _ = (rx, tx);
    let lanes = [
        radio::dictionaries::Lane::from_field(0b10),
        radio::dictionaries::Lane::from_field(0b10 >> 1),
    ];
    println!("{lanes:?}");
}

#[test]
fn fields_of_one_dictionary_share_its_enum() {
    let rust = RENDERED;
    assert_eq!(rust.matches("pub mod dictionaries {").count(), 1, "{rust}");
    assert_eq!(rust.matches("pub enum Lane {").count(), 1, "{rust}");
    // The fields have no enum of their own: both read and take the dictionary's.
    assert!(!rust.contains("pub enum Rx {"), "{rust}");
    assert!(!rust.contains("pub enum Tx {"), "{rust}");
    assert!(
        rust.contains("pub const fn rx(self) -> super::dictionaries::Lane {"),
        "{rust}"
    );
    assert!(
        rust.contains("pub const fn tx(self) -> super::dictionaries::Lane {"),
        "{rust}"
    );
    lanes();
    assert_eq!(printed().trim(), "[Shut, Open]");
}
