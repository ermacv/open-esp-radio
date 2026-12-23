//! Named values of fields open for writing.

#[expect(
    dead_code,
    unused_imports,
    clippy::upper_case_acronyms,
    reason = "a synthetic chip's rendering, of which a test uses a part"
)]
mod pac {
    include!(concat!(env!("OUT_DIR"), "/named_value_conversion.rs"));
}
use oer_build_registers_model_rendered::{printed, println};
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
