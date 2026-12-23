//! An open dictionary `RATE` of a native field.

#[expect(
    dead_code,
    unused_imports,
    clippy::upper_case_acronyms,
    reason = "a synthetic chip's rendering, of which a test uses a part"
)]
mod pac {
    include!(concat!(env!("OUT_DIR"), "/open_dictionary.rs"));
}
use oer_build_registers_model_rendered::{printed, println};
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
