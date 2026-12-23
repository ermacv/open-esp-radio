//! The data port `RAD_PORT` with its one field `hardware-written`.

#[expect(
    dead_code,
    unused_imports,
    clippy::upper_case_acronyms,
    reason = "a synthetic chip's rendering, of which a test uses a part"
)]
mod pac {
    include!(concat!(env!("OUT_DIR"), "/hardware_written_port.rs"));
}
use oer_build_registers_model_rendered::{printed, println};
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
