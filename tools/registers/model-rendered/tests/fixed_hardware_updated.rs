//! A fixed image of a hardware-updated configuration word with a trigger.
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
    include!(concat!(env!("OUT_DIR"), "/fixed_hardware_updated.rs"));
}
use oer_tools_registers_model_rendered::{printed, println};
use pac::*;

fn configure() {
    for fill in [0, u32::MAX] {
        let mut memory = [fill; 128];
        {
            let (mut task, _) = radio::radio0_host(&mut memory).expect("host block");
            task.configure_hw();
            let value = task.read_hw();
            assert!(value.cfg());
            assert!(!value.stat());
        }
        // The synthetic trigger is asserted even from a zero image;
        // hardware-updated STAT is replaced and other bits survive.
        assert_eq!(memory[radio::hw::OFFSET / 4], (fill & !2) | 5);
    }
    println!("configured");
}

#[test]
fn a_fixed_hardware_updated_configuration_preserves_undeclared_bits_and_pulses_its_trigger() {
    configure();
    assert_eq!(printed().trim(), "configured");
}
