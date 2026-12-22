//! A second source of `RADIO0`, served by its handler's part.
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
    include!(concat!(env!("OUT_DIR"), "/two_sources.rs"));
}
use pac::*;

#[test]
fn a_part_of_several_sources_names_them_all_and_no_single_one() {
    assert_eq!(
        <radio::Irq as oer_portable_machine_mmio::InterruptSources>::SOURCES,
        [0, 3].map(oer_portable_machine_mmio::SourceNumber::new)
    );
}
