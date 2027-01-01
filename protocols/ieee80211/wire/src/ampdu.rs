//! The length of an A-MPDU: what a sender bounds an aggregate by and what
//! its PPDU says, counted by one owner ([`AmpduLength`]).

/// The octets of a PSDU, what one PPDU carries: one MPDU with its MIC and FCS, or an A-MPDU
/// with its delimiters and padding.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct PsduOctets(u32);

impl PsduOctets {
    /// None.
    pub const ZERO: Self = Self(0);

    /// `octets` octets.
    pub const fn new(octets: u32) -> Self {
        Self(octets)
    }

    /// Their number.
    pub const fn get(self) -> u32 {
        self.0
    }
}

/// The least octets from one subframe's start to the next's in an A-MPDU: what a rate sends in
/// the recipient's Minimum MPDU Start Spacing (IEEE Std 802.11-2024, 10.12.3).
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct SubframeDistance(u32);

impl SubframeDistance {
    /// None is asked.
    pub const ZERO: Self = Self(0);

    /// `octets` octets.
    pub const fn new(octets: u32) -> Self {
        Self(octets)
    }

    /// Their number.
    pub const fn get(self) -> u32 {
        self.0
    }

    /// The longer of two.
    #[must_use]
    pub const fn longer(self, other: Self) -> Self {
        if self.0 > other.0 { self } else { other }
    }
}

/// How many empty delimiters follow a subframe.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct EmptyDelimiters(u32);

impl EmptyDelimiters {
    /// None.
    pub const NONE: Self = Self(0);

    /// Their number.
    pub const fn count(self) -> u32 {
        self.0
    }
}

/// The octets of a subframe's delimiter, an empty one among them (IEEE Std
/// 802.11-2024, 9.7.1).
const DELIMITER: u32 = 4;

/// An A-MPDU's length as its MPDUs join it, in their order. A subframe is
/// its delimiter, its PSDU (the MPDU with its MIC and FCS) and, when another
/// follows, padding to four octets and the empty delimiters that take it to
/// the least octets between two subframes' starts; after the last MPDU there
/// is neither.
///
/// Every sum saturates, which no A-MPDU reaches: a `u32` holds 65 535
/// subframes of 65 535 octets.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AmpduLength {
    octets: u32,
    /// The last MPDU's PSDU.
    last: PsduOctets,
}

impl AmpduLength {
    /// The A-MPDU of the one PSDU `psdu`.
    #[optimize(speed)] pub const fn of_head(psdu: PsduOctets) -> Self {
        Self {
            octets: DELIMITER.saturating_add(psdu.0),
            last: psdu,
        }
    }

    /// The empty delimiters the last MPDU takes when another follows it no
    /// sooner than `minimum` after its start: rounded up, so that the
    /// next never starts early.
    #[optimize(speed)] pub const fn empty_delimiters(self, minimum: SubframeDistance) -> EmptyDelimiters {
        let padded = self.last.0.saturating_add(3) & !3;
        EmptyDelimiters(
            minimum
                .0
                .saturating_sub(DELIMITER.saturating_add(padded))
                .saturating_add(DELIMITER - 1)
                / DELIMITER,
        )
    }

    /// The A-MPDU with the PSDU `psdu` after its last MPDU, which
    /// takes `empty` ([`Self::empty_delimiters`]).
    #[optimize(speed)] pub const fn with(self, empty: EmptyDelimiters, psdu: PsduOctets) -> Self {
        // The octets before the last PSDU are whole subframes and its
        // delimiter: the padding is the PSDU's own.
        let padded = self.octets.saturating_add(3) & !3;
        Self {
            octets: padded
                .saturating_add(empty.0.saturating_mul(DELIMITER))
                .saturating_add(DELIMITER)
                .saturating_add(psdu.0),
            last: psdu,
        }
    }

    /// The octets: the PSDU of its PPDU.
    pub const fn octets(self) -> PsduOctets {
        PsduOctets(self.octets)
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
                let one = AmpduLength::of_head(PsduOctets(first.into()));
                assert_eq!(one.octets().get(), encoded);
                while encoded % 4 != 0 {
                    encoded += 1;
                }
                let aligned = encoded;
                while encoded < minimum {
                    encoded += 4;
                }
                let empty = one.empty_delimiters(SubframeDistance(minimum));
                assert_eq!(empty.count(), (encoded - aligned) / 4);
                for second in 1..=8 {
                    let two = one.with(empty, PsduOctets(second));
                    assert_eq!(two.octets().get(), encoded + 4 + second);
                    assert_eq!(
                        two.with(EmptyDelimiters::NONE, PsduOctets(3))
                            .octets()
                            .get(),
                        (encoded + 4 + second).next_multiple_of(4) + 7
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
        let sixty = SubframeDistance(60);
        let one = AmpduLength::of_head(PsduOctets(34));
        let empty = one.empty_delimiters(sixty);
        assert_eq!((one.octets().get(), empty.count()), (38, 5));
        let two = one.with(empty, PsduOctets(101));
        let empty = two.empty_delimiters(sixty);
        assert_eq!((two.octets().get(), empty.count()), (165, 0));
        assert_eq!(
            two.with(empty, PsduOctets(38)).octets().get(),
            60 + 108 + 42
        );
    }
}
