//! A sourced block geometry, `LINE_BYTES`.

#[expect(
    dead_code,
    unused_imports,
    clippy::upper_case_acronyms,
    reason = "a synthetic chip's rendering, of which a test uses a part"
)]
mod pac {
    include!(concat!(env!("OUT_DIR"), "/block_geometry.rs"));
}
use pac::*;

#[test]
fn sourced_block_geometry_is_rendered() {
    assert_eq!(radio::LINE_BYTES, 64);
}
