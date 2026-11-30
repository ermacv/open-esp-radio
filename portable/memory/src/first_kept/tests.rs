extern crate std;

use super::*;
use std::boxed::Box;

fn slot() -> (KeepFirst, TakeKept) {
    Box::leak(Box::new(FirstKept::new())).split()
}

#[test]
fn the_first_offer_is_kept_and_a_later_one_is_told_earlier() {
    let (mut keep, mut take) = slot();
    assert_eq!(take.take(), None, "nothing kept");
    assert_eq!(keep.offer(0x0020_0000), Kept::Now);
    assert_eq!(keep.offer(0x0020_0001), Kept::Earlier);
    assert_eq!(
        take.take(),
        Some(0x0020_0000),
        "the first word, not the later"
    );
    assert_eq!(take.take(), None, "the take emptied the slot");
}

#[test]
fn after_a_take_the_next_offer_is_kept() {
    let (mut keep, mut take) = slot();
    assert_eq!(keep.offer(7), Kept::Now);
    assert_eq!(take.take(), Some(7));
    assert_eq!(keep.offer(0), Kept::Now, "a zero word is a word");
    assert_eq!(take.take(), Some(0));
}

#[test]
fn a_keeper_on_another_thread_gives_every_taken_word_whole() {
    let (mut keep, mut take) = slot();
    let keeper = std::thread::spawn(move || {
        let mut kept = 0_u32;
        for word in 1..=20_000_u32 {
            if keep.offer(word) == Kept::Now {
                kept += 1;
            }
        }
        kept
    });
    let mut taken = std::vec::Vec::new();
    while !keeper.is_finished() {
        taken.extend(take.take());
    }
    let kept = keeper.join().expect("the keeper ends");
    taken.extend(take.take());
    assert_eq!(taken.len(), kept as usize, "every kept word taken once");
    assert!(
        taken.windows(2).all(|pair| pair[0] < pair[1]),
        "in the order offered"
    );
}
