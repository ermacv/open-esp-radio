//! Gate, reset, shared and mux links of `RADIO0` and `RADIO1` into the counter's `MODE` word.

#[expect(
    dead_code,
    unused_imports,
    clippy::upper_case_acronyms,
    reason = "a synthetic chip's rendering, of which a test uses a part"
)]
mod pac {
    include!(concat!(env!("OUT_DIR"), "/linked.rs"));
}
use oer_build_registers_model_rendered::{printed, println};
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

#[test]
fn a_clock_source_of_a_known_rate_is_a_constant_of_it() {
    assert_eq!(
        pac::clock_sources::XTAL,
        oer_portable_values_counter::Hertz::constant::<40_000_000>()
    );
}
