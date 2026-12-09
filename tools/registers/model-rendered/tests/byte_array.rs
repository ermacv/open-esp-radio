//! A two-byte layout `PAIR` and an array `PAIRS` of four of it.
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
    include!(concat!(env!("OUT_DIR"), "/byte_array.rs"));
}
use layouts::{PairLow, Pairs, PairsMut};
use oer_tools_registers_model_rendered::{printed, println};
use pac::*;

fn entries() {
    let mut bytes = [0x10_u8, 0x11, 0x20, 0x21, 0x30, 0x31, 0x40, 0x41];
    let pairs = Pairs::new(&bytes);
    for index in [0, 1, 3] {
        let pair = pairs.entry(index).expect("an element");
        println!(
            "{:x} {:x}",
            pair.low().low_value(),
            pair.high().high_value()
        );
    }
    println!("{}", pairs.entry(4).is_none());
    {
        let mut pairs = PairsMut::new(&mut bytes);
        for index in [0, 2, 3] {
            pairs
                .entry(index)
                .expect("an element")
                .set_low(PairLow::ZERO.with_low_value(0xa0 + index as u8));
        }
        println!("{}", pairs.entry(4).is_none());
    }
    println!("{:x?}", bytes);
}

#[test]
fn a_byte_array_s_entry_is_its_index_s_element_and_none_past_the_end() {
    entries();
    assert_eq!(
        printed().trim(),
        "10 11\n20 21\n40 41\ntrue\ntrue\n[a0, 11, 20, 21, a2, 31, a3, 41]"
    );
}
