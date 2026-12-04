//! The mask image of `mask_and_clear_events` set to 2.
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
    include!(concat!(env!("OUT_DIR"), "/fixed_image_2.rs"));
}
use oer_tools_registers_model_rendered::{printed, println};
use pac::*;

const _: () = assert!(radio::MASK_AND_CLEAR_EVENTS_IMAGE == 2);
fn mask_and_clear() {
    let mut memory = [u32::MAX; 0x40];
    {
        let (_, mut irq) = radio::radio0_host(&mut memory).expect("host block");
        irq.mask_and_clear_events();
    }
    // The policy change updates both the masked lanes and the
    // W1C payload, while unrelated enable bits survive.
    assert_eq!(memory[0x14 / 4], u32::MAX & !2);
    assert_eq!(memory[0x10 / 4], radio::MASK_AND_CLEAR_EVENTS_IMAGE);
    println!("matched");
}

#[test]
fn fixed_policy_images_are_const_inputs_and_drive_their_writes() {
    mask_and_clear();
    assert_eq!(printed().trim(), "matched");
}
