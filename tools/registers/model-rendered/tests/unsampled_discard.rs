//! An unsampled write-one-to-clear discard of the startup status.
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
    include!(concat!(env!("OUT_DIR"), "/unsampled_discard.rs"));
}
use oer_tools_registers_model_rendered::{printed, println};
use pac::*;

fn discard() {
    for fill in [0, u32::MAX] {
        let mut memory = [fill; 128];
        {
            let (mut task, _) = radio::radio0_host(&mut memory).expect("host block");
            task.discard_startup();
            let status = task.read_status();
            assert!(status.done() && status.error());
        }
        let changed: Vec<_> = memory.into_iter().filter(|value| *value != fill).collect();
        if fill == 0 {
            assert_eq!(changed, [3]);
        } else {
            assert!(changed.is_empty(), "undeclared bits must survive");
        }
    }
    println!("discarded");
}

#[test]
fn unsampled_w1c_discard_uses_its_owner_and_preserves_undeclared_bits() {
    discard();
    assert_eq!(printed().trim(), "discarded");
}
