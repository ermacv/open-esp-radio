//! The descriptor's `OWNER` three bits wide.

#[expect(
    dead_code,
    unused_imports,
    clippy::upper_case_acronyms,
    reason = "a synthetic chip's rendering, of which a test uses a part"
)]
mod pac {
    include!(concat!(env!("OUT_DIR"), "/layout_constant.rs"));
}
use pac::*;

#[test]
fn layout_constant_values_are_checked_even_in_runtime_builders() {
    use oer_portable_machine_mmio::LayoutWord;
    // The fields on both sides of OWNER set by their own setters, each from
    // a number of its width; the
    // constant setter replaces OWNER's three bits and keeps the others.
    let image = layouts::RxDescriptorControl::ZERO
        .with_top()
        .with_length(oer_portable_values_bounded::bits::U32::<28>::constant::<
            0x0abc_def0,
        >())
        .with_owner(oer_portable_values_bounded::bits::U8::<3>::constant::<3>())
        .with_owner_constant::<7>();
    assert_eq!(image.owner(), 7);
    assert!(image.top());
    assert_eq!(image.length(), 0x0abc_def0);
    assert_eq!(image.word(), 0xfabc_def0);
    // A one-bit field's pair and value form, its neighbours kept.
    let cleared = image.without_top();
    assert!(!cleared.top());
    assert_eq!((cleared.owner(), cleared.length()), (7, 0x0abc_def0));
    assert!(cleared.with_top().top());
    assert!(cleared.with_top_assigned(true).top());
    assert!(!image.with_top_assigned(false).top());
}
