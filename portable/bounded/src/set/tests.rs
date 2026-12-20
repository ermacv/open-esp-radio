extern crate std;

use crate::{Index, Member, Set};
use std::vec::Vec;

crate::members! {
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Three {
        First,
        Second,
        Third,
    }
}

#[test]
fn each_member_has_its_own_bit_by_its_place() {
    let mut seen = Set::<Three>::EMPTY;
    for (place, member) in Three::ALL.iter().copied().enumerate() {
        assert_eq!(member.place().get(), place);
        assert!(!seen.contains(member));
        assert_eq!(member.set(), Set::of(member));
        seen = seen.union(member.set());
    }
    assert_eq!(seen, Set::all());
}

#[test]
fn a_set_holds_what_was_put_in_and_lists_it_in_order() {
    const SET: Set<Three> = Three::Third.set().union(Three::First.set());
    assert!(SET.contains(Three::First) && SET.contains(Three::Third));
    assert!(!SET.contains(Three::Second));
    assert!(SET.includes(Three::Third.set()));
    assert!(!SET.includes(Set::all()));
    assert!(SET.without(Three::First.set()).includes(Three::Third.set()));
    assert!(!SET.without(Three::First.set()).contains(Three::First));
    assert_eq!(SET.intersection(Three::First.set()), Three::First.set());
    assert!(Set::<Three>::EMPTY.is_empty() && !SET.is_empty());
    assert!(SET.members().eq([Three::First, Three::Third]));
    assert_eq!(Set::of_each([Three::Third, Three::First]), SET);
    assert_eq!(SET | Three::Second.set(), Set::all());
    assert_eq!(
        Set::of_present([
            (true, Three::First),
            (false, Three::Second),
            (true, Three::Third)
        ]),
        SET
    );
}

/// The latch's word keeps the members' bits alone.
#[test]
fn a_latch_word_keeps_only_the_members_bits() {
    let set = Three::Second.set();
    assert_eq!(Set::<Three>::of_latch_word(set.latch_word()), set);
    assert_eq!(Set::<Three>::of_latch_word(u32::MAX), Set::all());
}

#[test]
fn an_index_is_a_member_at_its_number_and_a_set_walks_its_members_alone() {
    let set = Set::of(Index::<5>::constant::<4>()) | Set::of(Index::<5>::constant::<1>());
    let members: Vec<usize> = set.members().map(Index::get).collect();
    assert_eq!(members, [1, 4]);
    assert!(set.contains(Index::<5>::constant::<4>()));
    assert!(!set.contains(Index::<5>::constant::<0>()));
    assert_eq!(Set::<Index<5>>::EMPTY.members().count(), 0);
    assert_eq!(Set::<Index<32>>::all().members().count(), 32);
    assert_eq!(
        Set::of(Index::<32>::constant::<31>())
            .members()
            .map(Index::get)
            .collect::<Vec<_>>(),
        [31]
    );
}
