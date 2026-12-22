//! A frame's immutable parts are its sizing and writing authority.

use crate::data::{AMSDU_SUBFRAME_HEADER_LEN, MsduParts};
mod fixed;
pub(crate) use fixed::write_array;

/// The parts retain every byte through capacity admission and publication.
/// There is no independent length or final-offset field to disagree with the
/// frame. Empty optional elements contribute neither bytes nor capacity.
pub(crate) struct FrameParts<'a, const N: usize>(pub(crate) [&'a [u8]; N]);

impl<'a, const N: usize> FrameParts<'a, N> {
    /// Reject a short destination before writing any byte. The error carries
    /// the required capacity; an unrepresentable total requires `usize::MAX`.
    pub(crate) fn write(self, output: &mut [u8]) -> Result<usize, usize> {
        FragmentPlan(self.0.into_iter().map(Fragment::Borrowed)).write(output)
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

    pub(crate) fn write_amsdu(
        self,
        body: AmsduBody<'a>,
        output: &mut [u8],
    ) -> Result<usize, usize> {
        FragmentPlan(
            self.0
                .into_iter()
                .map(Fragment::Borrowed)
                .chain(body.fragments()),
        )
        .write(output)
    }
}

#[derive(Clone)]
enum Fragment<'a> {
    Borrowed(&'a [u8]),
    /// A big-endian 16-bit field: a subframe's MSDU length or EtherType.
    Word([u8; 2]),
}

impl Fragment<'_> {
    fn bytes(&self) -> &[u8] {
        match self {
            Self::Borrowed(bytes) => bytes,
            Self::Word(bytes) => bytes,
        }
    }
}

/// `N` as the octet an element's Length carries, proven to fit at build.
pub(crate) const fn octet<const N: usize>() -> u8 {
    oer_portable_values_bounded::Length::<N>::constant::<N>().to_u8()
}

struct FragmentPlan<I>(I);

impl<'a, I: Clone + Iterator<Item = Fragment<'a>>> FragmentPlan<I> {
    fn length(&self) -> Result<usize, usize> {
        self.0.clone().try_fold(0_usize, |size, part| {
            size.checked_add(part.bytes().len()).ok_or(usize::MAX)
        })
    }

    fn write(self, output: &mut [u8]) -> Result<usize, usize> {
        let required = self.length()?;
        let frame = output.get_mut(..required).ok_or(required)?;
        let mut writer = oer_portable_values_wire::Writer::new(frame);
        for part in self.0 {
            writer.write(part.bytes()).map_err(|_| required)?;
        }
        Ok(frame.len())
    }
}

/// An immutable aggregate whose MSDU lengths and wire limit were checked
/// before borrowing output. Its fragments define both size and bytes.
///
/// SOURCE: IEEE Std 802.11-2020, 9.3.2.2 (A-MSDU format): each subframe is
/// DA, SA, the big-endian MSDU length, the RFC 1042 LLC/SNAP MSDU and, but
/// for the last, padding to four octets.
pub(crate) struct AmsduBody<'a> {
    frames: &'a [MsduParts<'a>],
}

pub(crate) enum AmsduError {
    Empty,
    TooLong(usize),
}

impl<'a> AmsduBody<'a> {
    pub(crate) fn checked(frames: &'a [MsduParts<'a>], maximum: usize) -> Result<Self, AmsduError> {
        use crate::data::LLC_SNAP_HEADER_LEN;
        if frames.is_empty() {
            return Err(AmsduError::Empty);
        }
        for frame in frames {
            let length = frame
                .payload
                .len()
                .checked_add(LLC_SNAP_HEADER_LEN)
                .ok_or(AmsduError::TooLong(usize::MAX))?;
            if length > usize::from(u16::MAX) {
                return Err(AmsduError::TooLong(length));
            }
        }
        let body = Self { frames };
        let length = body.length().map_err(AmsduError::TooLong)?;
        if length > maximum {
            return Err(AmsduError::TooLong(length));
        }
        Ok(body)
    }

    pub(crate) fn length(&self) -> Result<usize, usize> {
        FragmentPlan(self.fragments()).length()
    }

    fn fragments(&self) -> impl Clone + Iterator<Item = Fragment<'a>> + use<'a> {
        use crate::data::{LLC_SNAP_HEADER_LEN, RFC1042_LLC_SNAP_PREFIX};
        let count = self.frames.len();
        self.frames
            .iter()
            .enumerate()
            .flat_map(move |(index, frame)| {
                // Admission proves payload + LLC <= u16::MAX. Neither this
                // sum nor the subframe sum below can saturate.
                const {
                    if !(usize::MAX - AMSDU_SUBFRAME_HEADER_LEN >= u16::MAX as usize) {
                        panic!("invalid fixed wire geometry");
                    };
                }
                let msdu_length = frame.payload.len().saturating_add(LLC_SNAP_HEADER_LEN);
                let padding: &[u8] = if Some(index) == count.checked_sub(1) {
                    &[]
                } else {
                    match AMSDU_SUBFRAME_HEADER_LEN.saturating_add(msdu_length) % 4 {
                        0 => &[],
                        1 => &[0; 3],
                        2 => &[0; 2],
                        _ => &[0; 1],
                    }
                };
                [
                    Fragment::Borrowed(frame.destination.as_octets()),
                    Fragment::Borrowed(frame.source.as_octets()),
                    Fragment::Word(
                        crate::data::AmsduLength::of(
                            // Nor does this: admission proves the sum.
                            u16::try_from(msdu_length).unwrap_or(u16::MAX),
                        )
                        .to_bytes(),
                    ),
                    Fragment::Borrowed(&RFC1042_LLC_SNAP_PREFIX),
                    Fragment::Word(frame.ether_type.octets()),
                    Fragment::Borrowed(frame.payload),
                    Fragment::Borrowed(padding),
                ]
            })
    }
}

#[cfg(test)]
mod tests {
    use super::FrameParts;
    use oer_protocols_ieee802_wire::{EtherType, Eui48};

    #[test]
    fn capacity_admission_precedes_writing_and_preserves_the_unused_tail() {
        let parts = [b"header".as_slice(), b"".as_slice(), b"body".as_slice()];
        let mut short = [0xa5; 9];
        assert_eq!(FrameParts(parts).write(&mut short), Err(10));
        assert_eq!(short, [0xa5; 9]);

        let mut output = [0xa5; 12];
        assert_eq!(FrameParts(parts).write(&mut output), Ok(10));
        assert_eq!(&output[..10], b"headerbody");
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

    fn msdu(destination: [u8; 6], source: [u8; 6], payload: &[u8]) -> super::MsduParts<'_> {
        super::MsduParts {
            destination: Eui48::new(destination),
            source: Eui48::new(source),
            ether_type: EtherType::new(0x0800),
            payload,
        }
    }

    #[test]
    fn oversized_and_empty_aggregates_are_refused_before_writing() {
        use super::{AmsduBody, AmsduError};
        let too_long = std::vec![0; 65528];
        assert!(matches!(
            AmsduBody::checked(&[msdu([0; 6], [0; 6], &too_long)], usize::MAX),
            Err(AmsduError::TooLong(65536))
        ));
        let fits = std::vec![0; 3839 - 14 - 8 + 1];
        assert!(matches!(
            AmsduBody::checked(&[msdu([0; 6], [0; 6], &fits)], 3839),
            Err(AmsduError::TooLong(3840))
        ));
        assert!(matches!(
            AmsduBody::checked(&[], 3839),
            Err(AmsduError::Empty)
        ));
    }

    #[test]
    fn admitted_msdus_preserve_every_length_and_padding_class() {
        use super::AmsduBody;
        // Exercise all alignments and the largest u16 MSDU admitted by the
        // body proof, independently of the station/AP's smaller wire limit.
        for length in [0, 1, 2, 3, 4, 15, 1_500, 3_800, 65_527] {
            let payload = std::vec![0x5a; length];
            let frames = [
                msdu([0, 1, 2, 3, 4, 5], [6, 7, 8, 9, 10, 11], &payload),
                super::MsduParts {
                    destination: Eui48::new([0xa5; 6]),
                    source: Eui48::new([0xa5; 6]),
                    ether_type: EtherType::new(0xa5a5),
                    payload: &[],
                },
            ];
            let Ok(body) = AmsduBody::checked(&frames, usize::MAX) else {
                panic!("valid MSDUs within the u16 MSDU limit");
            };
            // DA, SA, length, RFC 1042 LLC/SNAP and EtherType, payload, pad.
            let mut expected = std::vec![0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
            expected.extend_from_slice(&((length + 8) as u16).to_be_bytes());
            expected.extend_from_slice(&[0xaa, 0xaa, 0x03, 0, 0, 0, 0x08, 0x00]);
            expected.extend_from_slice(&payload);
            expected.resize(expected.len().next_multiple_of(4), 0);
            expected.extend_from_slice(&[0xa5; 12]);
            expected.extend_from_slice(&[0, 8]);
            expected.extend_from_slice(&[0xaa, 0xaa, 0x03, 0, 0, 0, 0xa5, 0xa5]);
            let mut output = std::vec![0xcc; expected.len()];
            assert_eq!(
                FrameParts([]).write_amsdu(body, &mut output),
                Ok(expected.len())
            );
            assert_eq!(output, expected);
        }
    }
}
