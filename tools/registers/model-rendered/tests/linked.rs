//! Gate, reset, shared and mux links of `RADIO0` and `RADIO1` into the counter's `MODE` word.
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
    include!(concat!(env!("OUT_DIR"), "/linked.rs"));
}
use oer_tools_registers_model_rendered::{printed, println};
use pac::*;

/// The variant's rendering.
const RENDERED: &str = include_str!(concat!(env!("OUT_DIR"), "/linked.rs"));

fn controls() {
    let mut memory = [0_u32, 0, 0x5, 0];
    {
        let mut mode = counter::Mode::host(&mut memory).expect("memory holds the block");
        mode.set_radio0_bus_clock(counter::mode::RadioClkEn::Open);
        mode.set_radio_common_clock(counter::mode::CommonClkEn::Open);
        mode.set_radio0_block_reset(counter::mode::RadioRst::Asserted);
        mode.set_radio0_block_reset(counter::mode::RadioRst::Released);
    }
    println!("{:#x}", memory[2]);
}

#[test]
fn a_root_link_is_a_control_on_the_part_holding_its_word() {
    let rendered = RENDERED;
    for method in [
        "pub fn set_radio0_bus_clock(&mut self, gate: mode::RadioClkEn)",
        "pub fn set_radio0_block_reset(&mut self, reset: mode::RadioRst)",
        "pub fn set_radio_common_clock(&mut self, gate: mode::CommonClkEn)",
    ] {
        assert!(rendered.contains(method), "{method} is generated");
    }
    controls();
    assert_eq!(
        printed().trim(),
        "0x55",
        "the gates open, the reset pulses, STEP keeps 5"
    );
}

#[test]
fn a_shared_field_or_a_mux_has_no_control_named_after_one_user() {
    let rendered = RENDERED;
    for method in [
        "fn set_radio0_common_clock",
        "fn set_radio1_common_clock",
        "fn set_radio0_step_",
    ] {
        assert!(!rendered.contains(method), "{method} is not generated");
    }
}
