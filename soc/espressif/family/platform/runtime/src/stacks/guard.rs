use super::Stretch;
use oer_portable_values_address_space::Offset;

/// `tdata2` of the trigger that watches `guard`, the octets below a stack: its last ones, against
/// the stack's bottom, `most` that a trigger of the chip watches, or the whole of a smaller guard. The first
/// store below the stack is seen; a frame larger than what is watched may pass it unseen.
///
/// The stack policy supplies both guards' sizes; each must be an aligned
/// power-of-two region. `most` is a power of two by the chip facts' own check.
pub(super) const fn napot_guard(
    guard: Option<Stretch>,
    most: Offset,
) -> Result<u32, crate::BootError> {
    let refused = Err(crate::BootError::InvalidStackGuard { guard });
    let Some(whole) = guard else {
        return refused;
    };
    let (start, octets) = (whole.start().get(), whole.length().get());
    if octets < 4 || !octets.is_power_of_two() || start & octets.wrapping_sub(1) != 0 {
        return refused;
    }
    let watched = if octets < most.get() {
        octets
    } else {
        most.get()
    };
    // Both are powers of two, so the end less the smaller is aligned to it.
    Ok(whole.end().get().wrapping_sub(watched) | (watched.wrapping_sub(1) >> 1))
}

#[cfg(test)]
mod tests {
    use super::napot_guard;
    use crate::stacks::stretch::tests::stretch;
    use oer_portable_values_address_space::Offset;

    /// The most that a trigger of the tests' chip watches.
    const MOST: u32 = 256;

    /// What a trigger of `tdata2` sees: the ones at the end and the bit above them are left out, and no
    /// more bits than a trigger of the chip leaves out.
    fn sees(tdata2: u32, address: u32) -> bool {
        let left_out = (1_u32 << (tdata2.trailing_ones() + 1)).min(MOST) - 1;
        address & !left_out == tdata2 & !left_out
    }

    #[test]
    fn the_first_store_below_a_stack_is_seen_and_none_of_the_stack_or_behind_the_guard() {
        for (start, octets) in [
            (0x2000_0000, 4096),
            (0x2000_8000, 1024),
            (0x4080_0000, MOST),
            (0x2000_0100, 16),
            (0x2000_0000, 4),
        ] {
            let tdata2 = napot_guard(Some(stretch(start, octets)), Offset::new(MOST))
                .expect("an aligned guard");
            let bottom = start + octets;
            let watched = bottom - octets.min(MOST)..bottom;
            for address in start - 8..bottom + 8 {
                assert_eq!(
                    sees(tdata2, address),
                    watched.contains(&address),
                    "{octets} octets below {bottom:#x}, {address:#x}"
                );
            }
        }
    }

    #[test]
    fn refuses_an_unaligned_bottom_or_invalid_size() {
        for (bottom, octets) in [(0x2000_0440, 4096), (0x2000_0000, 2), (0x2000_0000, 48)] {
            let guard = Some(stretch(bottom, octets));
            assert_eq!(
                napot_guard(guard, Offset::new(MOST)),
                Err(crate::BootError::InvalidStackGuard { guard })
            );
        }
        assert_eq!(
            napot_guard(None, Offset::new(MOST)),
            Err(crate::BootError::InvalidStackGuard { guard: None }),
            "a guard of no octets"
        );
    }
}
