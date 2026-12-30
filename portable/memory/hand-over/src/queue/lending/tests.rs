//! A value that is out has its cell, whatever came home before it and in what order.

use std::vec::Vec;

use super::*;

fn left<const N: usize>(lender: &mut Lender<'_, u8, N>) -> Vec<u8> {
    let mut out: Vec<_> = core::iter::from_fn(|| lender.lend()).collect();
    let mut values: Vec<_> = out.iter().map(|lent| **lent).collect();
    out.drain(..).for_each(Lent::give_back);
    values.sort_unstable();
    values
}

#[test]
fn each_value_is_lent_once_until_it_is_home() {
    let mut place = Lending::<u8, 2>::new();
    let (mut lender, _) = place.of([1, 2]);
    let (first, second) = (lender.lend().unwrap(), lender.lend().unwrap());
    assert_eq!((*first, *second), (1, 2));
    assert!(lender.lend().is_none(), "both are out");
    assert_eq!(lender.at_home(), 0);
    second.give_back();
    assert_eq!(lender.at_home(), 1);
    let again = lender.lend().unwrap();
    assert_eq!(*again, 2);
    first.give_back();
    again.give_back();
    assert_eq!(left(&mut lender), [1, 2]);
}

/// Every order of the ways home over many turns: none is refused, lost or doubled.
#[test]
fn any_order_brings_every_value_home() {
    let mut place = Lending::<u8, 3>::new();
    let (mut lender, _) = place.of([1, 2, 3]);
    for turn in 0..60 {
        let mut out: Vec<_> = core::iter::from_fn(|| lender.lend()).collect();
        assert_eq!(out.len(), 3);
        out.swap_remove(turn % 3).give_back();
        out.swap_remove(turn % 2).give_back();
        out.pop().unwrap().give_back();
        assert_eq!(left(&mut lender), [1, 2, 3]);
    }
}

#[test]
fn what_a_value_was_written_as_comes_home() {
    let mut place = Lending::<u8, 1>::new();
    let (mut lender, _) = place.of([1]);
    let mut lent = lender.lend().unwrap();
    *lent = 7;
    lent.give_back();
    assert_eq!(left(&mut lender), [7]);
}

/// A value that was lost out there is replaced as the cells are filled again, and one at home too.
#[test]
fn a_new_filling_replaces_what_is_home_and_what_is_lost() {
    let mut place = Lending::<u8, 2>::new();
    let (mut lender, _) = place.of([1, 2]);
    let _lost = lender.lend();
    let (mut lender, _) = place.of([3, 4]);
    assert_eq!(left(&mut lender), [3, 4]);
}

/// Another context gives back while the lender's takes.
#[test]
fn a_value_comes_home_from_another_thread() {
    let mut place = Lending::<u8, 2>::new();
    let (mut lender, _) = place.of([1, 2]);
    std::thread::scope(|scope| {
        for _ in 0..50 {
            let (first, second) = (lender.lend().unwrap(), lender.lend().unwrap());
            scope.spawn(move || first.give_back()).join().unwrap();
            scope.spawn(move || second.give_back()).join().unwrap();
            assert_eq!(lender.at_home(), 2);
        }
    });
}

/// A value handed in is not at home: whoever takes it there has it out, and gives it back.
#[test]
fn a_value_handed_in_is_out_until_its_taker_gives_it_back() {
    let mut place = Lending::<u8, 2>::new();
    let (mut lender, mut handed_in) = place.of([1, 2]);
    for _ in 0..3 {
        let (first, second) = (lender.lend().unwrap(), lender.lend().unwrap());
        assert!(handed_in.is_empty() && handed_in.take().is_none());
        first.hand_in();
        second.hand_in();
        assert!(!handed_in.is_empty());
        assert_eq!(lender.at_home(), 0, "neither is its lender's yet");
        let mut values = [0; 2];
        for value in &mut values {
            let lent = handed_in.take().unwrap();
            *value = *lent;
            lent.give_back();
        }
        values.sort_unstable();
        assert_eq!(values, [1, 2]);
        assert!(handed_in.is_empty());
        assert_eq!(left(&mut lender), [1, 2]);
    }
}
