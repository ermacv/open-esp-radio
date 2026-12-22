//! `RAD_ENABLE` an indexed field of two harts.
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
    include!(concat!(env!("OUT_DIR"), "/indexed_fields.rs"));
}
use pac::*;

fn indexed() {
    let mut memory = [0_u32; 0x40];
    let (mut task, _) = radio::radio0_host(&mut memory).unwrap();
    task.modify_config(|w| {
        w.set_hart_enable(oer_portable_values_bounded::Index::constant::<1>());
    });
    assert!(
        task.read_config()
            .hart_enable(oer_portable_values_bounded::Index::constant::<1>())
    );
    assert!(
        !task
            .read_config()
            .hart_enable(oer_portable_values_bounded::Index::constant::<0>())
    );
}

#[test]
fn indexed_fields_follow_the_block_prefix_rule() {
    indexed();
}

#[test]
fn an_indexed_bit_is_set_cleared_and_assigned_in_its_own_lane_alone() {
    use oer_portable_values_bounded::Index;
    let mut memory = [0_u32; 0x40];
    let (mut task, _) = radio::radio0_host(&mut memory).unwrap();
    task.modify_config(|w| {
        w.set_hart_enable(Index::constant::<0>())
            .set_hart_enable(Index::constant::<1>());
    });
    task.modify_config(|w| {
        w.clear_hart_enable(Index::constant::<1>());
    });
    let config = task.read_config();
    assert!(config.hart_enable(Index::constant::<0>()), "lane 0 is kept");
    assert!(
        !config.hart_enable(Index::constant::<1>()),
        "lane 1 is cleared"
    );
    task.modify_config(|w| {
        w.assign_hart_enable(Index::constant::<1>(), true)
            .assign_hart_enable(Index::constant::<0>(), false);
    });
    let config = task.read_config();
    assert!(!config.hart_enable(Index::constant::<0>()));
    assert!(config.hart_enable(Index::constant::<1>()));
}
