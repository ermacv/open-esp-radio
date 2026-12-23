//! `RAD_ENABLE` with every value named.

#[expect(
    dead_code,
    unused_imports,
    clippy::upper_case_acronyms,
    reason = "a synthetic chip's rendering, of which a test uses a part"
)]
mod pac {
    include!(concat!(env!("OUT_DIR"), "/named_values.rs"));
}
use oer_build_registers_model_rendered::{printed, println};
use pac::*;

/// The variant's rendering.
const RENDERED: &str = include_str!(concat!(env!("OUT_DIR"), "/named_values.rs"));

fn enable() {
    let mut memory = [0_u32; 0x40];
    memory[0] = 1;
    let (task, _irq) = radio::radio0_host(&mut memory).expect("memory holds the block");
    println!("{:?}", task.read_config().enable());
}

#[test]
fn a_field_whose_every_value_is_named_reads_as_its_name() {
    let rust = RENDERED;
    // Complete: the getter returns the name; no number and no `_variant`.
    assert!(
        rust.contains("pub const fn enable(self) -> Enable {"),
        "{rust}"
    );
    assert!(
        !rust.contains("pub const fn enable(self) -> bool"),
        "{rust}"
    );
    assert!(!rust.contains("enable_variant"), "{rust}");
    // Partial: the number, and the name if it is one.
    assert!(
        rust.contains("pub const fn mode(self) -> oer_portable_values_bounded::bits::U32<2> {"),
        "{rust}"
    );
    assert!(
        rust.contains("pub const fn mode_variant(self) -> Option<Mode> {"),
        "{rust}"
    );
    enable();
    assert_eq!(printed().trim(), "On");
}
