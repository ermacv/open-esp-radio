use super::*;

/// The first and the last entry of `boundary`, as numbers.
fn entries(boundary: PbusMemoryGroupBoundary) -> (u8, u8) {
    let (first, last) = boundary.entries();
    (first.to_u8(), last.to_u8())
}

#[test]
fn the_sixty_entries_lie_in_the_rom_s_twelve_groups() {
    let expected_counts = [8_u8, 5, 8, 5, 3, 1, 8, 5, 8, 5, 3, 1];
    let expected_first = [0_u8, 8, 13, 21, 26, 29, 30, 38, 43, 51, 56, 59];
    let expected_last = [7_u8, 12, 20, 25, 28, 29, 37, 42, 50, 55, 58, 59];
    // Each group's first entry publishes its boundary, its others none.
    for (entry, slot) in SLOTS.iter().enumerate() {
        let group = expected_first
            .iter()
            .position(|first| usize::from(*first) == entry);
        match (slot.boundary, group) {
            (Some(boundary), Some(group)) => assert_eq!(
                entries(boundary),
                (expected_first[group], expected_last[group])
            ),
            (None, None) => {}
            (boundary, group) => panic!("entry {entry}: {boundary:?} at {group:?}"),
        }
    }
    assert_eq!(SLOTS.len(), 60);
    for (group, count) in expected_counts.iter().enumerate() {
        assert_eq!(expected_last[group] - expected_first[group] + 1, *count);
    }
    for (group, boundary) in BOUNDARIES.iter().enumerate() {
        assert_eq!(
            entries(*boundary),
            (expected_first[group], expected_last[group])
        );
    }
}

#[test]
fn the_parameter_words_carry_the_two_phy_param_bytes() {
    // The entries' words are the groups' words in order.
    assert_eq!(SLOTS[0].word, GROUPS[0][0]);
    assert_eq!(SLOTS[30].word, GROUPS[6][0]);
    assert_eq!(SLOTS[45].word, GROUPS[8][2]);
    // `phy_param[2]` = 0xbf shifted to bit 9, `phy_param[20]` = 1 to bit 12.
    assert_eq!(GROUPS[0][0], PbusMemoryWord::constant::<0x0009_7fff>());
    assert_eq!(GROUPS[6][0], PbusMemoryWord::constant::<0x0009_7fff>());
    assert_eq!(GROUPS[8][2], PbusMemoryWord::constant::<0x0048_11ff>());
}
