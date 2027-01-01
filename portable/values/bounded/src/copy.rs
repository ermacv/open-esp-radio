//! The block copy: the one home of `slice::copy_from_slice`.

/// Copy `from` to the start of `to`, as many octets as the shorter of the
/// two holds: how many. What lies past them in `to` stays as it was.
///
/// The two may differ in length, so it cannot refuse and cannot panic; a
/// caller whose lengths must agree proves it before, or reads the count.
///
/// It is one block copy whatever it is inlined into. A loop over the two
/// slices is one only as far as the optimizer sees them apart: inlined, it
/// may stay a loop of octets, so a copy of a frame's length is written with
/// this function.
#[optimize(speed)] pub fn copy(to: &mut [u8], from: &[u8]) -> usize {
    let count = to.len().min(from.len());
    match (to.get_mut(..count), from.get(..count)) {
        (Some(to), Some(from)) => {
            #[expect(
                clippy::disallowed_methods,
                reason = "the block copy's one home: both slices are cut to one length, so they are equal"
            )]
            to.copy_from_slice(from);
            count
        }
        // Not a case: neither is shorter than the shorter of them.
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slices_of_one_length_are_copied_whole() {
        let mut to = [0; 4];
        assert_eq!(copy(&mut to, &[1, 2, 3, 4]), 4);
        assert_eq!(to, [1, 2, 3, 4]);
    }

    #[test]
    fn a_shorter_source_leaves_the_rest_of_the_destination() {
        let mut to = [0xee; 5];
        assert_eq!(copy(&mut to, &[1, 2, 3]), 3);
        assert_eq!(to, [1, 2, 3, 0xee, 0xee]);
    }

    #[test]
    fn a_shorter_destination_takes_the_source_s_first_octets() {
        let mut to = [0; 2];
        assert_eq!(copy(&mut to, &[1, 2, 3]), 2);
        assert_eq!(to, [1, 2]);
    }

    #[test]
    fn an_empty_side_copies_nothing() {
        let mut to = [0xee; 2];
        assert_eq!(copy(&mut to, &[]), 0);
        assert_eq!(to, [0xee; 2]);
        assert_eq!(copy(&mut [], &[1]), 0);
        assert_eq!(copy(&mut [], &[]), 0);
    }
}
