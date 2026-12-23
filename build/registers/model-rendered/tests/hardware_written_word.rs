//! `RAD_PORT`'s one field `hardware-written`, the word no data port.

#[expect(
    dead_code,
    unused_imports,
    clippy::upper_case_acronyms,
    reason = "a synthetic chip's rendering, of which a test uses a part"
)]
mod pac {
    include!(concat!(env!("OUT_DIR"), "/hardware_written_word.rs"));
}

/// The variant's rendering.
const RENDERED: &str = include_str!(concat!(env!("OUT_DIR"), "/hardware_written_word.rs"));

#[test]
fn a_hardware_written_word_outside_a_data_port_has_no_writer() {
    let rust = RENDERED;
    assert!(rust.contains("pub fn read_port("), "{rust}");
    assert!(!rust.contains("pub fn write_port("), "{rust}");
}
