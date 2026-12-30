use oer_portable_values_address_space::{Address, Image, Offset};

/// `tdata2` of the trigger that watches the guard of `octets` that ends at `end`, below a stack: its last ones, against
/// the stack's bottom, `most` that a trigger of the chip watches, or the whole of a smaller guard. The first
/// store below the stack is seen; a frame larger than what is watched may pass it unseen.
///
/// The link refuses a watched guard that is no power of two, of less than four octets, or not aligned to its size
/// (`Symbol::GuardWatched` of `oer_build_chip_facts::stacks`). `most` is a power of two by the chip facts' own check.
pub(super) const fn napot_guard(end: Address<Image>, octets: Offset, most: Offset) -> u32 {
    let watched = if octets.get() < most.get() {
        octets.get()
    } else {
        most.get()
    };
    // Both are powers of two, so the end less the smaller is aligned to it.
    end.get().wrapping_sub(watched) | (watched.wrapping_sub(1) >> 1)
}

#[cfg(test)]
mod tests {
    use super::napot_guard;
    use oer_portable_values_address_space::{Address, Offset};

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
            let bottom = start + octets;
            let tdata2 = napot_guard(Address::new(bottom), Offset::new(octets), Offset::new(MOST));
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
}
