use super::*;

#[test]
fn the_sixty_entries_lie_in_the_rom_s_twelve_groups() {
    let expected_counts = [8_u8, 5, 8, 5, 3, 1, 8, 5, 8, 5, 3, 1];
    let expected_first = [0_u8, 8, 13, 21, 26, 29, 30, 38, 43, 51, 56, 59];
    let expected_last = [7_u8, 12, 20, 25, 28, 29, 37, 42, 50, 55, 58, 59];
    let mut seen_counts = [0_u8; 12];
    for slot in &SLOTS {
        let group = usize::from(slot.group);
        assert_eq!(slot.index, seen_counts[group]);
        match slot.boundary {
            Some(boundary) => {
                assert_eq!(slot.index, 0);
                assert_eq!(
                    boundary.entries(),
                    (expected_first[group], expected_last[group])
                );
            }
            None => assert_ne!(slot.index, 0),
        }
        seen_counts[group] += 1;
    }
    assert_eq!(SLOTS.len(), 60);
    assert_eq!(seen_counts, expected_counts);
    for (group, boundary) in BOUNDARIES.iter().enumerate() {
        assert_eq!(
            boundary.entries(),
            (expected_first[group], expected_last[group])
        );
    }
}

#[test]
fn the_parameter_words_carry_the_two_phy_param_bytes() {
    // `phy_param[2]` = 0xbf shifted to bit 9, `phy_param[20]` = 1 to bit 12.
    assert_eq!(data_word(0, 0), 0x0009_7fff);
    assert_eq!(data_word(6, 0), 0x0009_7fff);
    assert_eq!(data_word(8, 2), 0x0480_11ff);
}
