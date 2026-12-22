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
    use oer_portable_machine_mmio::LayoutWord;
    // The fields on both sides of OWNER set by their own setters, each from
    // a number of its width; the
    // constant setter replaces OWNER's three bits and keeps the others.
    let image = layouts::RxDescriptorControl::ZERO
        .with_top()
        .with_length(oer_portable_values_bounded::bits::U32::<28>::constant::<
            0x0abc_def0,
        >())
        .with_owner(oer_portable_values_bounded::bits::U8::<3>::constant::<3>())
        .with_owner_constant::<7>();
    assert_eq!(image.owner(), 7);
    assert!(image.top());
    assert_eq!(image.length(), 0x0abc_def0);
    assert_eq!(image.word(), 0xfabc_def0);
    // A one-bit field's pair and value form, its neighbours kept.
    let cleared = image.without_top();
    assert!(!cleared.top());
    assert_eq!((cleared.owner(), cleared.length()), (7, 0x0abc_def0));
    assert!(cleared.with_top().top());
    assert!(cleared.with_top_assigned(true).top());
    assert!(!image.with_top_assigned(false).top());
}
