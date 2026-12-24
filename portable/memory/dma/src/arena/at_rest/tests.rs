//! The set on one thread; `model.rs` has its schedules.

extern crate std;

use std::vec::Vec;

use super::*;
use crate::arena::{Span, tests::Rx};

/// Every buffer of the brand rests once and is taken once, the ones of every word.
#[test]
fn each_buffer_rests_and_is_taken_once() {
    let set = HandleSet::<Rx>::new();
    for index in 0..Rx::COUNT as u16 {
        set.put(Handle::full(index));
    }
    assert_eq!(set.resting(), Rx::COUNT);
    let mut taken: Vec<u16> = core::iter::from_fn(|| set.pick())
        .map(|handle| handle.index)
        .collect();
    taken.sort_unstable();
    assert_eq!(taken, (0..Rx::COUNT as u16).collect::<Vec<_>>());
    assert_eq!(set.resting(), 0);
    assert!(set.pick().is_none());
}

/// A unit's span is not kept: whoever takes the buffer has the whole of it.
#[test]
fn a_taken_handle_has_the_whole_buffer() {
    let set = HandleSet::<Rx>::new();
    let mut handle = Handle::full(7);
    handle.span = Span::new(Rx::FLOOR, 4).unwrap();
    set.put(handle);
    assert_eq!(set.pick().unwrap().span, Span::FULL);
}

/// One that waits for its next owner is not in the way of the others: a taken one can be put again.
#[test]
fn a_handle_goes_round() {
    let set = HandleSet::<Rx>::new();
    set.put(Handle::full(39));
    for _ in 0..3 {
        let handle = set.pick().unwrap();
        assert_eq!(handle.index, 39);
        assert!(set.pick().is_none());
        set.put(handle);
    }
    assert_eq!(set.resting(), 1);
}
