//! `FAST_WRITE` beside `FAST`, one encoding with two names.

#[expect(
    dead_code,
    unused_imports,
    clippy::upper_case_acronyms,
    reason = "a synthetic chip's rendering, of which a test uses a part"
)]
mod pac {
    include!(concat!(env!("OUT_DIR"), "/equal_encoding.rs"));
}
use pac::*;

/// The variant's rendering.
const RENDERED: &str = include_str!(concat!(env!("OUT_DIR"), "/equal_encoding.rs"));

fn geometry() {
    assert_eq!(radio::config::LEVEL_WIDTH, 3);
    assert_eq!(radio::config::LEVEL_MAX, 7);
    assert_eq!(
        radio::config::Mode::FastWrite.bits(),
        radio::config::Mode::Fast.bits()
    );
    assert_eq!(
        radio::config::Mode::from_bits(oer_portable_values_bounded::bits::U32::constant::<1>()),
        Some(radio::config::Mode::Fast)
    );
    assert_eq!(radio::config::Mode::FastWrite.register_bits(), 1 << 8);
    assert_eq!(radio::command::Opcode::Run.register_bits(), 1);
}

#[test]
fn field_geometry_and_equal_encoding_names_are_generated_without_ambiguous_reads() {
    let rust = RENDERED;
    assert!(
        !rust.contains("self.bits() << 0"),
        "zero-position enum values need no shift"
    );
    geometry();
}
