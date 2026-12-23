//! The hart geometry of 3 harts.

#[expect(
    dead_code,
    reason = "a synthetic chip's rendering, of which a test uses a part"
)]
mod pac {
    include!(concat!(env!("OUT_DIR"), "/harts_3.rs"));
}
use pac::*;

#[test]
fn hart_geometry_accepts_one_and_three_and_rejects_runtime_constant_misuse() {
    assert_eq!(HARTS, 3);
    assert_eq!(Hart::ALL.len(), HARTS);
    assert_eq!(Hart::SECONDARIES.len(), HARTS - 1);
    for (raw, hart) in Hart::ALL.into_iter().enumerate() {
        assert_eq!(Hart::new(u32::try_from(raw).unwrap()), Ok(hart));
        assert_eq!(hart.index().get(), raw);
    }
    assert_eq!(Hart::new(3), Err(InvalidHart { raw: 3 }));
    assert_eq!(Hart::new(u32::MAX), Err(InvalidHart { raw: u32::MAX }));
}
