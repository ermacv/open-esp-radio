use super::Stretch;

/// NAPOT `tdata2` watching exactly `guard`, none where it has no octets.
/// The stack policy supplies both guards' sizes; each must be an aligned
/// power-of-two region.
pub(super) const fn napot_guard(guard: Option<Stretch>) -> Result<u32, crate::BootError> {
    let refused = Err(crate::BootError::InvalidStackGuard { guard });
    let Some(whole) = guard else {
        return refused;
    };
    let (bottom, octets) = (whole.start().get(), whole.length().get());
    let within = octets.wrapping_sub(1);
    if octets < 4 || !octets.is_power_of_two() || bottom & within != 0 {
        return refused;
    }
    Ok(bottom | (within >> 1))
}

#[cfg(test)]
mod tests {
    use super::napot_guard;
    use crate::stacks::stretch::tests::stretch;

    #[test]
    fn covers_exactly_the_guard_at_the_stack_bottom() {
        for (bottom, octets) in [
            (0x2000_0000, 4096),
            (0x2000_8000, 1024),
            (0x4080_0000, 4096),
            (0x2000_0000, 4),
            (0x2000_0000, 8),
        ] {
            let encoded = napot_guard(Some(stretch(bottom, octets))).expect("aligned guard");
            // NAPOT ignores the trailing ones and the bit above them.
            let mask = (1_u32 << (encoded.trailing_ones() + 1)) - 1;
            let start = encoded & !mask;
            assert_eq!(start..start + mask + 1, bottom..bottom + octets);
            for address in [bottom - 1, bottom, bottom + octets - 1, bottom + octets] {
                assert_eq!(
                    address & !mask == start,
                    (bottom..bottom + octets).contains(&address)
                );
            }
        }
    }

    #[test]
    fn refuses_an_unaligned_bottom_or_invalid_size() {
        for (bottom, octets) in [(0x2000_0440, 4096), (0x2000_0000, 2), (0x2000_0000, 48)] {
            let guard = Some(stretch(bottom, octets));
            assert_eq!(
                napot_guard(guard),
                Err(crate::BootError::InvalidStackGuard { guard })
            );
        }
        assert_eq!(
            napot_guard(None),
            Err(crate::BootError::InvalidStackGuard { guard: None }),
            "a guard of no octets"
        );
    }
}
