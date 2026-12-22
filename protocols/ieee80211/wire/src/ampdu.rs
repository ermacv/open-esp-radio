//! Checked A-MPDU delimiter and padding geometry shared by admission and
//! encoding. A final MPDU has neither alignment padding nor empty delimiters;
//! those bytes become part of the aggregate only when another MPDU follows.

/// Empty four-octet delimiters needed after an aligned PSDU and its delimiter
/// to meet `minimum_subframe_bytes`. The PSDU includes its MIC and FCS.
pub const fn empty_delimiters(psdu_bytes: u32, minimum_subframe_bytes: u32) -> Option<u32> {
    if psdu_bytes == 0 {
        return None;
    }
    let Some(rounded) = psdu_bytes.checked_add(3) else {
        return None;
    };
    let Some(complete) = (rounded & !3).checked_add(4) else {
        return None;
    };
    let missing = minimum_subframe_bytes.saturating_sub(complete);
    (missing / 4).checked_add((missing % 4 != 0) as u32)
}

/// Length after appending a PSDU. `previous` is the previous final PSDU's
/// length and its number of empty delimiters. `length` includes that PSDU's
/// delimiter but excludes its trailing padding and empty delimiters.
/// Zero PSDUs and arithmetic overflow are refused without a partial length.
pub const fn length_after_append(
    length: u32,
    previous: Option<(u32, u32)>,
    psdu_bytes: u32,
) -> Option<u32> {
    if psdu_bytes == 0 {
        return None;
    }
    let mut next = length;
    if let Some((previous_bytes, delimiters)) = previous {
        if previous_bytes == 0 {
            return None;
        }
        let Some(empty_bytes) = delimiters.checked_mul(4) else {
            return None;
        };
        let Some(padding) = 4_u32.checked_sub(previous_bytes & 3) else {
            return None;
        };
        let Some(padded) = next.checked_add(padding & 3) else {
            return None;
        };
        let Some(spaced) = padded.checked_add(empty_bytes) else {
            return None;
        };
        next = spaced;
    }
    let Some(delimited) = next.checked_add(4) else {
        return None;
    };
    delimited.checked_add(psdu_bytes)
}

/// An A-MPDU's length as its MPDUs join it, in their order: what a sender
/// bounds an aggregate by and what its PPDU says, counted alike. No empty
/// delimiter and no padding follows the last MPDU.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AmpduLength {
    octets: u32,
    /// The last MPDU's PSDU.
    last: u32,
}

impl AmpduLength {
    /// The A-MPDU of the one PSDU `psdu_bytes`; `None` for an empty one or
    /// for a length past a `u32`.
    pub const fn of_head(psdu_bytes: u32) -> Option<Self> {
        match length_after_append(0, None, psdu_bytes) {
            Some(octets) => Some(Self {
                octets,
                last: psdu_bytes,
            }),
            None => None,
        }
    }

    /// The empty delimiters the last MPDU takes when another follows it.
    pub const fn empty_delimiters(self, minimum_subframe_bytes: u32) -> Option<u32> {
        empty_delimiters(self.last, minimum_subframe_bytes)
    }

    /// The A-MPDU with the PSDU `psdu_bytes` after its last MPDU; `None` for
    /// an empty one or for a length past a `u32`.
    pub const fn with(self, psdu_bytes: u32, minimum_subframe_bytes: u32) -> Option<Self> {
        let Some(empty) = self.empty_delimiters(minimum_subframe_bytes) else {
            return None;
        };
        match length_after_append(self.octets, Some((self.last, empty)), psdu_bytes) {
            Some(octets) => Some(Self {
                octets,
                last: psdu_bytes,
            }),
            None => None,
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

    /// Three MPDUs of 34, 101 and 38 octets at a minimum of 60: the first
    /// lies with its delimiter and two of padding in 40 and takes five empty
    /// delimiters, the second ends at 108 and takes none, the last has
    /// neither padding nor empty delimiters.
    #[test]
    fn an_a_mpdu_s_length_counts_what_lies_between_its_mpdus_alone() {
        let one = AmpduLength::of_head(34).unwrap();
        assert_eq!((one.octets(), one.empty_delimiters(60)), (38, Some(5)));
        let two = one.with(101, 60).unwrap();
        assert_eq!((two.octets(), two.empty_delimiters(60)), (165, Some(0)));
        assert_eq!(two.with(38, 60).unwrap().octets(), 60 + 108 + 42);
        assert_eq!(AmpduLength::of_head(0), None);
        assert_eq!(one.with(0, 60), None);
        assert_eq!(one.with(u32::MAX - 8, 0), None);
    }

    #[test]
    fn encoded_positions_include_only_nonfinal_padding_and_delimiters() {
        for previous_psdu in 1..=20 {
            for minimum in 0..=64 {
                let delimiters = empty_delimiters(previous_psdu, minimum).unwrap();
                // An independent encoder: delimiter, PSDU, byte padding,
                // then whole empty delimiters until the required position.
                let mut encoded = 4 + previous_psdu;
                while encoded % 4 != 0 {
                    encoded += 1;
                }
                let aligned = encoded;
                while encoded < minimum {
                    encoded += 4;
                }
                assert_eq!(delimiters, (encoded - aligned) / 4);
                let one = length_after_append(0, None, previous_psdu).unwrap();
                assert_eq!(one, 4 + previous_psdu);
                for final_psdu in 1..=8 {
                    assert_eq!(
                        length_after_append(one, Some((previous_psdu, delimiters)), final_psdu),
                        Some(encoded + 4 + final_psdu)
                    );
                }
            }
        }
    }

    #[test]
    fn invalid_lengths_and_overflow_have_no_encoded_length() {
        assert_eq!(empty_delimiters(0, 100), None);
        assert_eq!(empty_delimiters(u32::MAX, 100), None);
        assert_eq!(length_after_append(0, None, 0), None);
        assert_eq!(length_after_append(0, None, u32::MAX), None);
        assert_eq!(length_after_append(u32::MAX, None, 1), None);
        assert_eq!(length_after_append(5, Some((0, 0)), 1), None);
        assert_eq!(length_after_append(5, Some((1, u32::MAX)), 1), None);
        assert_eq!(length_after_append(u32::MAX - 1, Some((1, 0)), 1), None);
    }
}
