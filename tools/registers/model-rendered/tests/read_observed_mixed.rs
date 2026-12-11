//! `RAD_VAGUE` read-observed beside a plain field, published by an exact zero.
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
    include!(concat!(env!("OUT_DIR"), "/read_observed_mixed.rs"));
}
use oer_tools_registers_model_rendered::{printed, println};
use pac::*;

fn observe() {
    for fill in [0, 0x55555555, u32::MAX] {
        let mut memory = [fill; 128];
        {
            let (mut task, _) = radio::radio0_host(&mut memory).expect("host");
            assert_eq!(task.read_vague().vague().get(), fill & 15);
            task.publish_observed_zero();
            assert_eq!(task.read_vague().vague().get(), 0);
        }
        for (index, word) in memory.into_iter().enumerate() {
            assert_eq!(
                word,
                if index == radio::vague::OFFSET / 4 {
                    0
                } else {
                    fill
                }
            );
        }
    }
    println!("observed");
}

#[test]
fn observed_reads_and_exact_zero_publication_have_no_generic_writer() {
    observe();
    assert_eq!(printed().trim(), "observed");
}
