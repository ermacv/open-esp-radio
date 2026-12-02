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
fn modeled_pbus_parameter_words_match_the_old_unmasked_or() {
    for parameter in 0..=u8::MAX {
        let parameters = PhyPbusMemoryParameters {
            parameter_002: parameter,
            parameter_014: parameter,
        };
        assert_eq!(
            data_word(parameters, 0, 0),
            (u32::from(parameter) << 9) | 0x0008_01ff
        );
        assert_eq!(
            data_word(parameters, 8, 2),
            (u32::from(parameter) << 12) | 0x0480_01ff
        );
    }
}
