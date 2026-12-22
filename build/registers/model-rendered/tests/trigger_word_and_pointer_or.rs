//! The shapes with a word of two write triggers (`RAD_KICK`) and the descriptor pointer published by a field-or-modify.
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
    include!(concat!(env!("OUT_DIR"), "/trigger_word_and_pointer_or.rs"));
}
use oer_build_registers_model_rendered::{printed, println};
use pac::*;

/// The variant's rendering.
const RENDERED: &str = include_str!(concat!(env!("OUT_DIR"), "/trigger_word_and_pointer_or.rs"));

fn hex(word: u32) -> String {
    format!("{word:08x}")
}

/// The vendor's OR takes a typed reference alone; never called, as only the
/// hardware's placement makes one.
fn or(
    task: &mut radio::Task<oer_portable_machine_mmio::Host<'_>>,
    next: oer_portable_memory_dma::DmaRef<layouts::RxDescriptor>,
) {
    task.or_descriptor(next);
}

fn pointer_and_triggers() {
    let mut memory = [0_u32; 0x40];
    memory[0x68 / 4] = 0xabcd_1234;
    {
        let (mut task, _irq) = radio::radio0_host(&mut memory).expect("memory holds the block");
        // The zero image of a pointer, every other bit kept.
        task.modify_low(|w| {
            w.clear_address();
        });
        // Two triggers in one write.
        task.trigger_kick(|t| {
            t.go()
                .level(oer_portable_values_bounded::bits::U32::new(5).expect("3 bits"));
        });
    }
    println!("low {}", hex(memory[0x68 / 4]));
    println!("kick {}", hex(memory[0x90 / 4]));
    memory[0x90 / 4] = 0;
    {
        let (mut task, _irq) = radio::radio0_host(&mut memory).expect("memory holds the block");
        // A field's own trigger stays.
        task.trigger_kick_go();
    }
    println!("go {}", hex(memory[0x90 / 4]));
}

#[test]
fn a_pointer_takes_its_zero_image_and_triggers_share_one_write() {
    pointer_and_triggers();
    assert_eq!(
        printed().lines().collect::<Vec<_>>(),
        ["low abcd0000", "kick 00000051", "go 00000001"]
    );
}

#[test]
fn a_pointer_or_renders_on_its_part_and_reads_the_word_fresh() {
    let rust = RENDERED;
    for item in [
        "pub fn or_descriptor(&mut self, value: oer_portable_memory_dma::DmaRef<super::layouts::RxDescriptor>)",
        "self.0.write::<0x5c>(self.0.read::<0x5c>() | value.address().get());",
    ] {
        assert!(rust.contains(item), "{item}\n{rust}");
    }
    // A pointer setter never takes an integer, its zero image aside.
}
