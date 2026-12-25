//! The named codes of a layout's fields.

#[expect(
    dead_code,
    unused_imports,
    clippy::upper_case_acronyms,
    reason = "a synthetic chip's rendering, of which a test uses a part"
)]
mod pac {
    include!(concat!(env!("OUT_DIR"), "/layout_codes.rs"));
}
use oer_portable_machine_mmio::LayoutWord;
use oer_portable_values_bounded::bits::U8;
use pac::layouts::{
    RxDescriptorControl,
    rx_descriptor::control::{Kind, Last, Mode, Owner},
};

/// A word whose every other bit is one, so that a code placed wrong shows.
fn full() -> RxDescriptorControl {
    RxDescriptorControl::ZERO
        .with_top()
        .with_last()
        .with_kind(0xff)
        .with_owner(U8::constant::<7>())
        .with_mode(Mode::Coded)
}

#[test]
fn a_field_that_its_codes_cover_is_read_and_written_as_its_code() {
    let mut words = std::vec::Vec::new();
    for mode in [Mode::Idle, Mode::Le1m, Mode::Le2m, Mode::Coded] {
        let word = full().with_mode(mode);
        assert_eq!(word.mode(), mode);
        words.push(word.word());
    }
    assert_eq!(words, [0xf001_00ff, 0xf001_01ff, 0xf001_02ff, 0xf001_03ff]);
}

#[test]
fn an_open_field_is_read_as_its_number_and_as_its_code_if_it_is_one() {
    let word = full()
        .with_owner(Owner::Dma.into())
        .with_kind(Kind::Frame.into());
    assert_eq!(word.word(), 0xe001_03a5);
    assert_eq!((word.owner(), word.owner_variant()), (6, Some(Owner::Dma)));
    assert_eq!(
        (word.kind(), word.kind_variant()),
        (0xa5, Some(Kind::Frame))
    );
    // A number that no name stands for is told as such, and is not lost.
    assert_eq!((full().owner(), full().owner_variant()), (7, None));
    assert_eq!((full().kind(), full().kind_variant()), (0xff, None));
}

#[test]
fn a_bit_with_one_named_code_is_open_too() {
    let set = full().with_last_assigned(Last::End.into());
    assert_eq!((set.last(), set.last_variant()), (true, Some(Last::End)));
    let cleared = set.without_last();
    assert_eq!((cleared.last(), cleared.last_variant()), (false, None));
}
