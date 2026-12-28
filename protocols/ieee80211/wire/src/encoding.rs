//! A frame's immutable parts are its sizing and writing authority.

mod fixed;
pub(crate) use fixed::write_array;

/// The parts retain every byte through capacity admission and publication.
/// There is no independent length or final-offset field to disagree with the
/// frame. Empty optional elements contribute neither bytes nor capacity.
pub(crate) struct FrameParts<'a, const N: usize>(pub(crate) [&'a [u8]; N]);

impl<'a, const N: usize> FrameParts<'a, N> {
    /// Write the frame into the front of `output`: the frame there.
    /// Reject a short destination before writing any byte. The error carries
    /// the required capacity; an unrepresentable total requires `usize::MAX`.
    pub(crate) fn write(self, output: &mut [u8]) -> Result<&mut [u8], usize> {
        let required = self
            .0
            .iter()
            .try_fold(0_usize, |size, part| size.checked_add(part.len()))
            .ok_or(usize::MAX)?;
        let frame = output.get_mut(..required).ok_or(required)?;
        let mut writer = oer_portable_values_wire::Writer::new(&mut *frame);
        for part in self.0 {
            writer.write(part).map_err(|_| required)?;
        }
        Ok(frame)
    }

    /// Write parts whose types bound them to at most `M` octets together,
    /// which the caller's writer checks at build: how many were written.
    /// Nothing is refused, and nothing is cut.
    pub(crate) fn fit<const M: usize>(
        self,
        output: &mut [u8; M],
    ) -> oer_portable_values_bounded::Length<M> {
        let mut length = oer_portable_values_bounded::Length::ZERO;
        for part in self.0 {
            let end = length.get().saturating_add(part.len());
            // Always both: the parts end within `M`.
            if let (Some(to), Ok(end)) = (
                output.get_mut(length.get()..end),
                oer_portable_values_bounded::Length::new(end),
            ) {
                oer_portable_values_bounded::copy(to, part);
                length = end;
            }
        }
        length
    }
}

/// `N` as the octet an element's Length carries, proven to fit at build.
pub(crate) const fn octet<const N: usize>() -> u8 {
    oer_portable_values_bounded::Length::<N>::constant::<N>().to_u8()
}

#[cfg(test)]
mod tests {
    use super::FrameParts;

    #[test]
    fn capacity_admission_precedes_writing_and_preserves_the_unused_tail() {
        let parts = [b"header".as_slice(), b"".as_slice(), b"body".as_slice()];
        let mut short = [0xa5; 9];
        assert_eq!(FrameParts(parts).write(&mut short), Err(10));
        assert_eq!(short, [0xa5; 9]);

        let mut output = [0xa5; 12];
        assert_eq!(
            FrameParts(parts).write(&mut output).as_deref(),
            Ok(&b"headerbody"[..])
        );
        assert_eq!(&output[10..], &[0xa5; 2]);
    }

    #[test]
    fn parts_that_fit_by_their_types_are_written_whole_before_an_untouched_tail() {
        for (parts, expected) in [
            ([&b"head"[..], b"", b"body"], &b"headbody"[..]),
            ([b"", b"", b""], b""),
            ([b"a", b"bcdefghi", b"j"], b"abcdefghij"),
        ] {
            let mut output = [0xa5; 10];
            let length = FrameParts(parts).fit(&mut output);
            assert_eq!(length.prefix(&output), expected);
            assert!(output[length.get()..].iter().all(|octet| *octet == 0xa5));
        }
    }
}
