//! The descriptor's `OWNER` three bits wide.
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
    include!(concat!(env!("OUT_DIR"), "/layout_constant.rs"));
}
use pac::*;

#[test]
fn layout_constant_values_are_checked_even_in_runtime_builders() {
    use oer_portable_mmio::LayoutWord;
    // An image is made in the generated crate alone: from its zero and its
    // fields. The constant setter replaces the field's three bits.
    let image = layouts::RxDescriptorControl::ZERO
        .with_owner(3)
        .expect("three fits the field")
        .with_owner_constant::<7>();
    assert_eq!(image.owner(), 7);
    assert_eq!(image.word(), 0x7000_0000);
}
