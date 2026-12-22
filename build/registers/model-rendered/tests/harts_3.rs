//! The hart geometry of 3 harts.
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
    include!(concat!(env!("OUT_DIR"), "/harts_3.rs"));
}
use pac::*;

#[test]
fn hart_geometry_accepts_one_and_three_and_rejects_runtime_constant_misuse() {
    assert_eq!(HARTS, 3);
    assert_eq!(Hart::ALL.len(), HARTS);
    assert_eq!(Hart::SECONDARIES.len(), HARTS - 1);
    for (raw, hart) in Hart::ALL.into_iter().enumerate() {
        assert_eq!(Hart::new(u32::try_from(raw).unwrap()), Ok(hart));
        assert_eq!(hart.index().get(), raw);
    }
    assert_eq!(Hart::new(3), Err(InvalidHart { raw: 3 }));
    assert_eq!(Hart::new(u32::MAX), Err(InvalidHart { raw: u32::MAX }));
}
