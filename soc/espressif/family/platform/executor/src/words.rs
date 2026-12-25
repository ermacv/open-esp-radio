//! A count of 64 bits as the two words a record or a pair of atomics holds.

/// `value`'s low word, then its high one.
pub(crate) const fn halves(value: u64) -> [u32; 2] {
    let [a, b, c, d, e, f, g, h] = value.to_le_bytes();
    [
        u32::from_le_bytes([a, b, c, d]),
        u32::from_le_bytes([e, f, g, h]),
    ]
}

/// A word of the hart's width as a record's word: its low 32 bits, which on the chip
/// are all of it.
#[cfg(any(feature = "chip", test))]
pub(crate) const fn low_word(value: usize) -> u32 {
    let [a, b, c, d, ..] = value.to_le_bytes();
    u32::from_le_bytes([a, b, c, d])
}

/// The number of a hart as an activity record's octet: its low eight bits, which are all of it.
#[cfg(all(oer_trace, feature = "chip"))]
pub(crate) const fn low_octet(value: usize) -> u8 {
    let [octet, ..] = value.to_le_bytes();
    octet
}
