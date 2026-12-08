extern crate std;

use crate::{Member, Set};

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
    assert!(SET.meets(Three::First.set()) && !SET.meets(Three::Second.set()));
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
