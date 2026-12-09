//! The counter's `LATCH`, a shared word of one field, one bit at 3: its whole-word stores.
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
    include!(concat!(env!("OUT_DIR"), "/one_bit_store.rs"));
}
use pac::*;

#[test]
fn a_one_bit_store_writes_the_field_s_bit_alone_or_zero() {
    let mut memory = [0xffff_ffff_u32; 4];
    {
        let counter = counter::Counter::host(&mut memory).expect("memory holds the block");
        counter.store_clear_latch();
    }
    assert_eq!(memory[3], 0, "a clear stores zero in every bit");
    {
        let counter = counter::Counter::host(&mut memory).expect("memory holds the block");
        counter.store_set_latch();
    }
    assert_eq!(memory[3], 1 << 3, "a set stores the field's bit alone");
    for (value, word) in [(false, 0), (true, 1 << 3), (false, 0)] {
        memory[3] = 0xffff_ffff;
        {
            let counter = counter::Counter::host(&mut memory).expect("memory holds the block");
            counter.store_assign_latch(value);
        }
        assert_eq!(memory[3], word, "{value}");
    }
}
