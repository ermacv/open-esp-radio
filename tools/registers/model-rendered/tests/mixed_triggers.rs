//! `RAD_MIXED` with a write-one-to-clear lane and two write triggers.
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
    include!(concat!(env!("OUT_DIR"), "/mixed_triggers.rs"));
}
use oer_tools_registers_model_rendered::{printed, println};
use pac::*;

/// The variant's rendering.
const RENDERED: &str = include_str!(concat!(env!("OUT_DIR"), "/mixed_triggers.rs"));

fn triggers() {
    for initial in [0, u32::MAX, 0x8102_0101, 0x0003_0100] {
        let mut memory = [0_u32; 0x40];
        memory[0x50 / 4] = initial;
        {
            let (mut task, _) = radio::radio0_host(&mut memory).expect("host block");
            task.trigger_mixed_start();
        }
        assert_eq!(memory[0x50 / 4], (initial & !0x0003_0100) | 0x0001_0000);
        {
            let (mut task, _) = radio::radio0_host(&mut memory).expect("host block");
            task.trigger_mixed_other();
        }
        assert_eq!(memory[0x50 / 4], (initial & !0x0003_0100) | 0x0002_0000);
    }
    println!("mixed triggers preserve RW and never acknowledge WTC");
}

#[test]
fn mixed_word_triggers_keep_rw_and_unassigned_bits_and_zero_wtc_and_other_wt() {
    let rust = RENDERED;
    assert!(!rust.contains("pub fn modify_mixed("));
    assert!(!rust.contains("pub fn write_mixed("));
    assert!(!rust.contains("unsafe {"));
    triggers();
    assert_eq!(
        printed().trim(),
        "mixed triggers preserve RW and never acknowledge WTC"
    );
}
