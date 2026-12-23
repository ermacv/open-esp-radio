//! A sourced block geometry, `LINE_BYTES`.

mod pac {
    include!(concat!(env!("OUT_DIR"), "/block_geometry.rs"));
}
use pac::*;

#[test]
fn sourced_block_geometry_is_rendered() {
    assert_eq!(radio::LINE_BYTES, 64);
}
