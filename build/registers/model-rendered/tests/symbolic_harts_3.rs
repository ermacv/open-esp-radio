//! The counter's `STEP` one field a hart, on 3 harts.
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
    include!(concat!(env!("OUT_DIR"), "/symbolic_harts_3.rs"));
}
use pac::*;

fn preserve() {
    let mut words = [u32::MAX; 4];
    let mut mode = counter::Mode::host(&mut words).unwrap();
    for hart in Hart::ALL {
        mode.modify_mode(|w| {
            w.set_step(
                hart.index(),
                oer_portable_values_bounded::bits::U32::constant::<0>(),
            );
        });
        let r = mode.read_mode();
        for peer in Hart::ALL {
            assert_eq!(
                r.step(peer.index()).get(),
                if peer.get() <= hart.get() { 0 } else { 15 }
            );
        }
    }
    drop(mode);
    assert_eq!(
        words[2] >> (4 * HARTS),
        u32::MAX >> (4 * HARTS),
        "unassigned bits kept"
    );
}

#[test]
fn symbolic_hart_fields_preserve_every_other_lane_for_n_one_and_three() {
    preserve();
}
