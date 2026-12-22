//! `RAD_ENABLE` with every value named.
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
