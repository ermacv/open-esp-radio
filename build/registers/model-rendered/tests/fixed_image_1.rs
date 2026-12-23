//! The mask image of `mask_and_clear_events` set to 1.

#[expect(
    dead_code,
    unused_imports,
    clippy::upper_case_acronyms,
    reason = "a synthetic chip's rendering, of which a test uses a part"
)]
mod pac {
    include!(concat!(env!("OUT_DIR"), "/fixed_image_1.rs"));
}
use oer_build_registers_model_rendered::{printed, println};
use pac::*;

const _: () = assert!(radio::MASK_AND_CLEAR_EVENTS_IMAGE == 1);
fn mask_and_clear() {
    let mut memory = [u32::MAX; 0x40];
    {
        let (_, mut irq) = radio::radio0_host(&mut memory).expect("host block");
        irq.mask_and_clear_events();
    }
    // The policy change updates both the masked lanes and the
    // W1C payload, while unrelated enable bits survive.
    assert_eq!(memory[0x14 / 4], !1);
    assert_eq!(memory[0x10 / 4], radio::MASK_AND_CLEAR_EVENTS_IMAGE);
    println!("matched");
}

#[test]
fn fixed_policy_images_are_const_inputs_and_drive_their_writes() {
    mask_and_clear();
    assert_eq!(printed().trim(), "matched");
}
