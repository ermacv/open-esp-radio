//! The data port `RAD_PORT` with its one field `hardware-written`.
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
    include!(concat!(env!("OUT_DIR"), "/hardware_written_port.rs"));
}
use oer_tools_registers_model_rendered::{printed, println};
use pac::*;

/// The variant's rendering.
const RENDERED: &str = include_str!(concat!(env!("OUT_DIR"), "/hardware_written_port.rs"));

fn port() {
    let mut memory = [0_u32; 64];
    memory[0x20 / 4] = 0x1111_1111;
    {
        let (mut task, _irq) = radio::radio0_host(&mut memory).expect("memory holds the block");
        task.write_port(0xdead_beef);
        println!("read {:08x}", task.read_port().value());
    }
    println!("port {:08x}", memory[0x20 / 4]);
}

#[test]
fn a_data_port_stores_its_hardware_written_word_whole() {
    let rust = RENDERED;
    assert!(rust.contains("pub fn write_port("), "{rust}");
    port();
    assert_eq!(
        printed().lines().collect::<Vec<_>>(),
        ["read deadbeef", "port deadbeef"]
    );
}
