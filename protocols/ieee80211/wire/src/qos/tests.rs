use super::{Priorities, Tid, WmmAccessCategory, WmmUserPriority};

#[test]
fn typed_user_priorities_map_to_the_four_standard_access_categories() {
    let expected = [
        WmmAccessCategory::BestEffort,
        WmmAccessCategory::Background,
        WmmAccessCategory::Background,
        WmmAccessCategory::BestEffort,
        WmmAccessCategory::Video,
        WmmAccessCategory::Video,
        WmmAccessCategory::Voice,
        WmmAccessCategory::Voice,
    ];
    for (value, category) in expected.into_iter().enumerate() {
        let priority = WmmUserPriority::new(value as u8).unwrap();
        assert_eq!(priority.value(), value as u8);
        assert_eq!(priority.access_category(), category);
    }
    assert_eq!(WmmUserPriority::new(8), None);
}

/// Each priority is its three-bit value; an eighth is refused.
#[test]
fn a_user_priority_is_its_three_bit_value() {
    for (value, priority) in WmmUserPriority::ALL.into_iter().enumerate() {
        assert_eq!(usize::from(priority.wire().get()), value);
        assert_eq!(usize::from(priority.value()), value);
        assert_eq!(WmmUserPriority::new(priority.value()), Some(priority));
    }
    assert_eq!(WmmUserPriority::new(8), None);
}

#[test]
fn a_tid_is_four_bits_and_selects_its_own_cell() {
    assert_eq!(Tid::new(16), None);
    assert_eq!(Tid::constant::<15>().get(), 15);
    for value in 0..16_u8 {
        let tid = Tid::new(value).unwrap();
        assert_eq!(tid.get(), value);
        let mut cells = [0_u8; 16];
        *tid.select_mut(&mut cells) = 1;
        assert_eq!(cells[usize::from(value)], 1);
        assert_eq!(cells.iter().map(|cell| u32::from(*cell)).sum::<u32>(), 1);
        assert_eq!(*tid.select(&cells), 1);
        assert_eq!(tid.user_priority(), WmmUserPriority::new(value));
    }
    for priority in WmmUserPriority::ALL {
        assert_eq!(priority.tid().get(), priority.value());
        assert_eq!(priority.tid().user_priority(), Some(priority));
    }
}

#[test]
fn a_set_of_priorities_has_what_it_was_made_with() {
    let set = Priorities::EMPTY
        .with(WmmUserPriority::UP3)
        .with(WmmUserPriority::UP0);
    assert!(set.each().eq([WmmUserPriority::UP0, WmmUserPriority::UP3]));
    assert!(!set.has(WmmUserPriority::UP7));
    assert_eq!(Priorities::EMPTY.each().count(), 0);
    let other = set.without(WmmUserPriority::UP0).with(WmmUserPriority::UP7);
    assert!(
        other
            .each()
            .eq([WmmUserPriority::UP3, WmmUserPriority::UP7])
    );
    assert!(set.both(other).each().eq([WmmUserPriority::UP3]));
}

/// A set is walked in TID order and gives what was put in, each once; a category's are those whose
/// priorities name it.
#[test]
fn a_set_of_priorities_gives_its_members_in_tid_order() {
    for bits in 0..=u8::MAX {
        let named = |at: &WmmUserPriority| bits & (1 << at.value()) != 0;
        let members = || WmmUserPriority::ALL.into_iter().filter(named);
        let set = members().fold(Priorities::EMPTY, Priorities::with);
        assert!(set.each().eq(members()));
        assert_eq!(set.is_empty(), bits == 0);
        assert_eq!(Priorities::ALL.less(set).either(set), Priorities::ALL);
        assert!(Priorities::ALL.less(set).both(set).is_empty());
    }
    for category in WmmAccessCategory::ALL {
        let its = WmmUserPriority::ALL
            .into_iter()
            .filter(|priority| priority.access_category() == category);
        assert!(Priorities::of(category).each().eq(its));
    }
}
