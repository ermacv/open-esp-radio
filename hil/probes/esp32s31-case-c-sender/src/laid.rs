//! What the hardware changed of the octets that were laid for it.

/// The octets that are compared at once, as many as a line of the data cache has (the cache
/// block's `LINE_BYTES`): a line that did not change is read and not written.
const LINE: usize = 64;

/// Find where `found` differs from `laid`, line by line, and remember each line that does as it
/// is found. `differs` is told each octet that changed, by its place behind `offset`, as it was
/// laid and as it is found. A change is told once: the next look finds what this one remembered.
pub(crate) fn look(
    found: &[u8],
    laid: &mut [u8],
    offset: usize,
    mut differs: impl FnMut(usize, u8, u8),
) {
    let (mut found, mut laid, mut first) = (found, laid, offset);
    while let (Some((line, found_rest)), Some((laid_line, laid_rest))) = (
        found.split_at_checked(found.len().min(LINE)),
        core::mem::take(&mut laid).split_at_mut_checked(found.len().min(LINE)),
    ) && !line.is_empty()
    {
        (found, laid) = (found_rest, laid_rest);
        if line != laid_line {
            for (behind, (&found, laid)) in line.iter().zip(laid_line).enumerate() {
                if found != *laid {
                    differs(first.saturating_add(behind), *laid, found);
                    *laid = found;
                }
            }
        }
        first = first.saturating_add(LINE);
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;

    fn looked(found: &[u8], laid: &mut [u8]) -> Vec<(usize, u8, u8)> {
        let mut differ = Vec::new();
        look(found, laid, 8, |at, laid, found| {
            differ.push((at, laid, found));
        });
        differ
    }

    /// Changes at the ends of lines and in the last, shorter one are each told by their place, and
    /// once.
    #[test]
    fn each_changed_octet_is_told_once_by_its_place() {
        let mut laid = [7; 2 * LINE + 5];
        let mut found = laid;
        assert_eq!(looked(&found, &mut laid), []);
        for at in [0, LINE - 1, LINE, 2 * LINE + 4] {
            found[at] = 9;
        }
        let expected = [0, LINE - 1, LINE, 2 * LINE + 4].map(|at| (at + 8, 7, 9));
        assert_eq!(looked(&found, &mut laid), expected);
        assert_eq!(laid, found);
        assert_eq!(looked(&found, &mut laid), []);
    }
}
