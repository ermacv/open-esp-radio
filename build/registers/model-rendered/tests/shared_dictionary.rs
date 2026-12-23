//! Two fields of one dictionary `LANE`.

#[expect(
    dead_code,
    unused_imports,
    clippy::upper_case_acronyms,
    reason = "a synthetic chip's rendering, of which a test uses a part"
)]
mod pac {
    include!(concat!(env!("OUT_DIR"), "/shared_dictionary.rs"));
}
use oer_build_registers_model_rendered::{printed, println};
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
