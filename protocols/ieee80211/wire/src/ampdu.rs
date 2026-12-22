//! The length of an A-MPDU: what a sender bounds an aggregate by and what
//! its PPDU says, counted by one owner ([`AmpduLength`]).

/// The octets of a subframe's delimiter, an empty one among them (IEEE Std
/// 802.11-2020, 9.7.1).
const DELIMITER: u32 = 4;

/// An A-MPDU's length as its MPDUs join it, in their order. A subframe is
/// its delimiter, its PSDU (the MPDU with its MIC and FCS) and, when another
/// follows, padding to four octets and the empty delimiters that take it to
/// the least octets between two subframes' starts; after the last MPDU there
/// is neither.
///
/// Every sum saturates, which no A-MPDU reaches: a `u32` holds 65 535
/// subframes of the longest PSDU a `u16` names.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AmpduLength {
    octets: u32,
    /// The last MPDU's PSDU.
    last: u16,
}

impl AmpduLength {
    /// The A-MPDU of the one PSDU of `psdu` octets.
    pub const fn of_head(psdu: u16) -> Self {
        Self {
            octets: DELIMITER.saturating_add(psdu as u32),
            last: psdu,
        }
    }

    /// The empty delimiters the last MPDU takes when another follows it no
    /// sooner than `minimum` octets after its start: rounded up, so that the
    /// next never starts early.
    pub const fn empty_delimiters(self, minimum: u32) -> u32 {
        let padded = (self.last as u32).saturating_add(3) & !3;
        minimum
            .saturating_sub(DELIMITER.saturating_add(padded))
            .saturating_add(DELIMITER - 1)
            / DELIMITER
    }

    /// The A-MPDU with the PSDU of `psdu` octets after its last MPDU, which
    /// takes `empty` empty delimiters ([`Self::empty_delimiters`]).
    pub const fn with(self, empty: u32, psdu: u16) -> Self {
        // The octets before the last PSDU are whole subframes and its
        // delimiter: the padding is the PSDU's own.
        let padded = self.octets.saturating_add(3) & !3;
        Self {
            octets: padded
                .saturating_add(empty.saturating_mul(DELIMITER))
                .saturating_add(DELIMITER)
                .saturating_add(psdu as u32),
            last: psdu,
        }
    }

    /// The octets.
    pub const fn octets(self) -> u32 {
        self.octets
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Against an encoder that lays octet after octet: a delimiter, the
    /// PSDU, padding to four, then whole empty delimiters up to the minimum,
    /// and nothing after the last PSDU.
    #[test]
    fn encoded_positions_include_only_nonfinal_padding_and_delimiters() {
        for first in 1..=20_u16 {
            for minimum in 0..=64 {
                let mut encoded = 4 + u32::from(first);
                let one = AmpduLength::of_head(first);
                assert_eq!(one.octets(), encoded);
                while encoded % 4 != 0 {
                    encoded += 1;
                }
                let aligned = encoded;
                while encoded < minimum {
                    encoded += 4;
                }
                let empty = one.empty_delimiters(minimum);
                assert_eq!(empty, (encoded - aligned) / 4);
                for second in 1..=8 {
                    let two = one.with(empty, second);
                    assert_eq!(two.octets(), encoded + 4 + u32::from(second));
                    assert_eq!(
                        two.with(0, 3).octets(),
                        (encoded + 4 + u32::from(second)).next_multiple_of(4) + 7
                    );
                }
            }
        }
    }

    /// Three MPDUs of 34, 101 and 38 octets at a minimum of 60: the first
    /// lies with its delimiter and two of padding in 40 and takes five empty
    /// delimiters, the second ends at 108 and takes none, the last has
    /// neither padding nor empty delimiters.
    #[test]
    fn an_a_mpdu_s_length_counts_what_lies_between_its_mpdus_alone() {
        let one = AmpduLength::of_head(34);
        assert_eq!((one.octets(), one.empty_delimiters(60)), (38, 5));
        let two = one.with(5, 101);
        assert_eq!((two.octets(), two.empty_delimiters(60)), (165, 0));
        assert_eq!(two.with(0, 38).octets(), 60 + 108 + 42);
    }
}
