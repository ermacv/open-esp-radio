//! A field narrower than a byte, away from the word's first bit: its
//! getter cuts it out of the word and its setter places it back by its
//! geometry, every other bit kept; a named value converts into the
//! field's number by its constant.
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::expect_used,
        clippy::unwrap_used,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        clippy::panic,
        clippy::indexing_slicing,
        clippy::erasing_op,
        clippy::identity_op,
        clippy::upper_case_acronyms,
        clippy::cast_possible_truncation,
        clippy::cast_lossless,
        clippy::double_parens,
        unused,
        reason = "test code: what the in-tests options of clippy.toml do not cover, in the \
                  synthetic chip's rendering, which the test uses in part"
    )
)]

mod pac {
    include!(concat!(env!("OUT_DIR"), "/narrow_field.rs"));
}
use oer_portable_values_bounded::bits::U32;
use pac::*;

#[test]
fn a_narrow_field_is_cut_and_placed_at_its_bits_and_a_name_is_its_constant() {
    let mut memory = [0_u32; 0x40];
    // LEVEL is bits 6:4 of the configuration word; every other bit is set.
    memory[0] = 0xffff_ff8f;
    {
        let (mut task, _irq) = radio::radio0_host(&mut memory).expect("memory holds the block");
        assert_eq!(task.read_config().level().get(), 0);
        task.modify_config(|w| {
            w.set_level(U32::constant::<5>());
        });
        assert_eq!(task.read_config().level().get(), 5);
        task.modify_config(|w| {
            w.set_level(U32::from(radio::config::Level::High));
        });
        assert_eq!(task.read_config().level().get(), 6);
    }
    // The setter placed six at bit 4 and kept the plain bits on both sides
    // of it (bits 16 and 17, the trigger and a field the modify zeroes,
    // are the fixture's own test).
    assert_eq!(memory[0] & 0x0000_0070, 0x0000_0060);
    assert_eq!(memory[0] & 0x0000_ff8f, 0x0000_ff8f);
    assert_eq!(U32::<3>::from(radio::config::Level::Low).get(), 1);
}
