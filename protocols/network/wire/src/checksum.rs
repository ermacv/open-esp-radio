//! The Internet checksum.
//!
//! SOURCE: RFC 1071, 1 (Introduction) and 4.1 (C); RFC 768 for UDP's pseudo
//! header and its zero; RFC 791, 3.1 for IPv4's header.

use crate::address::Ipv4Address;
use crate::ip::IpProtocol;

/// The one's complement sum of a sequence of octets, in any number of parts.
///
/// A part may end on an odd octet: the next part continues the sequence.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Checksum {
    /// Sums 16-bit words, so carries need 2^48 words to wrap; the wrap is
    /// named all the same.
    sum: u64,
    at: At,
}

/// Where in a word the sequence stands.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum At {
    /// Between two words.
    #[default]
    Word,
    /// After the first octet of a word, which is here.
    Octet(u8),
}

oer_portable_values_wire::bitfield! {
    /// A checksum field.
    /// SOURCE: RFC 1071, 1 (Introduction); RFC 791, 3.1 (Header Checksum);
    /// RFC 768 (Checksum).
    pub(crate) struct ChecksumField[2] (big) {
        pub(crate) value, with_value: {u16} = 0..16;
    }
}

/// `sum` as a 16-bit word, its carries come back in.
#[optimize(speed)] fn fold(mut sum: u64) -> u16 {
    loop {
        match u16::try_from(sum) {
            Ok(word) => return word,
            Err(_) => sum = (sum & 0xFFFF).wrapping_add(sum >> 16),
        }
    }
}

/// One's complement addition of 32-bit words: a carry comes back in.
#[optimize(speed)] const fn add_carrying(sum: u32, word: u32) -> u32 {
    let (added, carried) = sum.overflowing_add(word);
    added.wrapping_add(carried as u32)
}

impl Checksum {
    #[optimize(speed)] pub const fn new() -> Self {
        Self {
            sum: 0,
            at: At::Word,
        }
    }

    /// Add the next octets of the sequence. This runs on every octet of every
    /// datagram, so what lies aligned goes as whole words, RFC 1071, 2 (B).
    #[must_use]
    #[optimize(speed)] pub fn with(mut self, bytes: &[u8]) -> Self {
        let (head, words, tail) = oer_portable_values_wire::aligned_words(bytes);
        self.octets(head);
        self.words(words);
        self.octets(tail);
        self
    }

    /// Add numbers of 16 bits, the next of the sequence, each in the network's order there: an addition each, where
    /// [`Self::with`] would read their octets.
    #[must_use]
    pub fn numbers<const N: usize>(mut self, numbers: [u16; N]) -> Self {
        const {
            if N > 1 << 16 {
                panic!("the numbers' sum is one of 32 bits");
            }
        }
        // In the machine's word, and once into the sequence's sum.
        let sum = numbers
            .into_iter()
            .fold(0_u32, |sum, number| sum.wrapping_add(u32::from(number)));
        self.sum = self.sum.wrapping_add(u64::from(match self.at {
            // Each number's octets change their places: a rotation of the sum does it to all of them, as an octet's
            // place is a factor of 2^8 and 2^16 is one in this sum.
            At::Octet(_) => sum.rotate_left(8),
            At::Word => sum,
        }));
        self
    }

    /// Copy `source` to the start of `destination` and add it to the
    /// sequence: the aligned words of `source`, all but at most three octets
    /// at each edge, are read once, for their copy and their sum together;
    /// the edge octets are copied and summed apart. The sum is that of [`Self::with`] over
    /// `source`, a pending odd octet included, and `destination` holds
    /// `source`'s octets; the rest of `destination` is untouched.
    ///
    /// # Errors
    /// [`CopyShort`]: `destination` is shorter than `source`, and nothing
    /// was written.
    #[optimize(speed)] pub fn copied(mut self, source: &[u8], destination: &mut [u8]) -> Result<Self, CopyShort> {
        let destination = destination.get_mut(..source.len()).ok_or(CopyShort)?;
        let (head, words, tail) = oer_portable_values_wire::aligned_words(source);
        let (head_out, rest) = destination
            .split_at_mut_checked(head.len())
            .ok_or(CopyShort)?;
        copy(head, head_out);
        self.octets(head);
        let (words_out, tail_out) = rest
            .split_at_mut_checked(rest.len().saturating_sub(tail.len()))
            .ok_or(CopyShort)?;
        match oer_portable_values_wire::aligned_words_mut(words_out) {
            // Both sides at one offset in their words: whole words go.
            ([], aligned, []) if aligned.len() == words.len() => self.store_words(words, aligned),
            _ => self.copy_words(words, words_out)?,
        }
        copy(tail, tail_out);
        self.octets(tail);
        Ok(self)
    }

    #[optimize(speed)] fn octets(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.at = match self.at {
                At::Octet(high) => {
                    self.add_word(high, *byte);
                    At::Word
                }
                At::Word => At::Octet(*byte),
            };
        }
    }

    /// Sum words in the machine's order, four running sums so a load and a
    /// carry stay apart. An octet waiting for its pair leaves the words one
    /// octet off the sequence's own: the sum is that of swapped words, and it
    /// meets the waiting octet at the end, as the sum commutes.
    #[optimize(speed)] fn words(&mut self, words: &[u32]) {
        let (mut first, mut second, mut third, mut fourth) = (0, 0, 0, 0);
        let mut rest = words;
        while let Some(([a, b, c, d], next)) = rest.split_first_chunk::<4>() {
            first = add_carrying(first, *a);
            second = add_carrying(second, *b);
            third = add_carrying(third, *c);
            fourth = add_carrying(fourth, *d);
            rest = next;
        }
        let mut sum = add_carrying(add_carrying(first, second), add_carrying(third, fourth));
        for word in rest {
            sum = add_carrying(sum, *word);
        }
        self.add_words(sum);
    }

    /// [`Self::words`], each word also stored to the word of `destination`
    /// at its place: eight a step, by one length for both sides, and one sum.
    #[optimize(speed)] fn store_words(&mut self, words: &[u32], destination: &mut [u32]) {
        let (steps, rest) = oer_portable_values_wire::word_steps::<8>(words);
        let (into, into_rest) = oer_portable_values_wire::word_steps_mut::<8>(destination);
        let mut sum = 0;
        for (step, into) in steps.iter().zip(into) {
            let [a, b, c, d, e, f, g, h] = *step;
            *into = [a, b, c, d, e, f, g, h];
            sum = add_carrying(sum, a);
            sum = add_carrying(sum, b);
            sum = add_carrying(sum, c);
            sum = add_carrying(sum, d);
            sum = add_carrying(sum, e);
            sum = add_carrying(sum, f);
            sum = add_carrying(sum, g);
            sum = add_carrying(sum, h);
        }
        for (word, into) in rest.iter().zip(into_rest) {
            *into = *word;
            sum = add_carrying(sum, *word);
        }
        self.add_words(sum);
    }

    /// [`Self::words`], each word also stored to `destination` in the
    /// machine's order, which is the octets it was loaded from:
    /// `destination` holds four octets a word, at any alignment.
    fn copy_words(&mut self, words: &[u32], destination: &mut [u8]) -> Result<(), CopyShort> {
        let (mut first, mut second, mut third, mut fourth) = (0, 0, 0, 0);
        let mut rest = words;
        let mut out = destination;
        while let Some(([a, b, c, d], next)) = rest.split_first_chunk::<4>() {
            let (into, after) = out.split_first_chunk_mut::<16>().ok_or(CopyShort)?;
            let [a0, a1, a2, a3] = oer_portable_values_wire::octets_of_word(*a);
            let [b0, b1, b2, b3] = oer_portable_values_wire::octets_of_word(*b);
            let [c0, c1, c2, c3] = oer_portable_values_wire::octets_of_word(*c);
            let [d0, d1, d2, d3] = oer_portable_values_wire::octets_of_word(*d);
            *into = [
                a0, a1, a2, a3, b0, b1, b2, b3, c0, c1, c2, c3, d0, d1, d2, d3,
            ];
            first = add_carrying(first, *a);
            second = add_carrying(second, *b);
            third = add_carrying(third, *c);
            fourth = add_carrying(fourth, *d);
            rest = next;
            out = after;
        }
        let mut sum = add_carrying(add_carrying(first, second), add_carrying(third, fourth));
        for word in rest {
            let (into, after) = out.split_first_chunk_mut::<4>().ok_or(CopyShort)?;
            *into = oer_portable_values_wire::octets_of_word(*word);
            sum = add_carrying(sum, *word);
            out = after;
        }
        self.add_words(sum);
        Ok(())
    }

    /// Add `sum`, the one's complement sum of words loaded in the machine's
    /// order.
    #[optimize(speed)] fn add_words(&mut self, sum: u32) {
        let ordered = u16::from_be(fold(u64::from(sum)));
        let word = match self.at {
            At::Octet(_) => ordered.swap_bytes(),
            At::Word => ordered,
        };
        self.sum = self.sum.wrapping_add(u64::from(word));
    }

    #[optimize(speed)] fn add_word(&mut self, high: u8, low: u8) {
        self.sum = self
            .sum
            .wrapping_add(u64::from(u16::from_be_bytes([high, low])));
    }

    /// The checksum field: the complement of the folded sum. A sequence ending
    /// on an odd octet counts it as the high octet of a last word.
    #[optimize(speed)] pub fn finish(mut self) -> u16 {
        if let At::Octet(high) = self.at {
            self.add_word(high, 0);
        }
        !fold(self.sum)
    }

    /// Whether a sequence that holds its own checksum field sums to all ones.
    #[optimize(speed)] pub fn verifies(self) -> bool {
        self.finish() == 0
    }
}

/// The destination of a [`Checksum::copied`] does not hold its source.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CopyShort;

/// `source` into `destination`, of the same length, octet by octet.
#[optimize(speed)] fn copy(source: &[u8], destination: &mut [u8]) {
    for (to, from) in destination.iter_mut().zip(source) {
        *to = *from;
    }
}

/// UDP's field for `computed`: an all-zero result is sent as all ones, as
/// zero says that no checksum was computed.
#[optimize(speed)] pub const fn udp_field(computed: u16) -> u16 {
    if computed == 0 { 0xFFFF } else { computed }
}

/// The sum of a transport's IPv4 pseudo header, the transport `length` octets long, which it begins with. Its fields are
/// whole words of the sequence: both addresses, a zero and the protocol in one, the length.
///
/// SOURCE: RFC 768 (the pseudo header); RFC 9293, 3.1 (Checksum), Figure 2.
#[optimize(speed)] pub fn ipv4_pseudo_header(
    source: Ipv4Address,
    destination: Ipv4Address,
    protocol: IpProtocol,
    length: u16,
) -> Checksum {
    Checksum {
        // An address is two words, and its number is their sum but for the carries, which `fold` brings back in.
        sum: u64::from(source.bits()).wrapping_add(u64::from(destination.bits())),
        at: At::Word,
    }
    // The zero is the protocol's high octet.
    .numbers([u16::from(protocol.value()), length])
}

#[cfg(test)]
mod tests {
    extern crate std;

    use std::{vec, vec::Vec};

    use super::*;

    /// RFC 1071, 3 (Numerical Examples): the sum 0xDDF2.
    const EXAMPLE: [u8; 8] = [0x00, 0x01, 0xF2, 0x03, 0xF4, 0xF5, 0xF6, 0xF7];

    #[test]
    fn the_rfc_example_gives_the_complement_of_its_sum() {
        assert_eq!(Checksum::new().with(&EXAMPLE).finish(), !0xDDF2);
    }

    /// RFC 1071's sum, one word at a time.
    fn reference(bytes: &[u8]) -> u16 {
        let mut sum: u64 = bytes
            .chunks(2)
            .map(|pair| match *pair {
                [high, low] => u64::from(u16::from_be_bytes([high, low])),
                [high] => u64::from(high) << 8,
                _ => 0,
            })
            .sum();
        while sum > 0xFFFF {
            sum = (sum & 0xFFFF) + (sum >> 16);
        }
        !u16::try_from(sum).unwrap()
    }

    fn octets(length: usize) -> Vec<u8> {
        (0..length)
            .map(|at| u8::try_from((at * 31 + (at >> 8)) & 0xFF).unwrap())
            .collect()
    }

    #[test]
    fn any_length_sums_as_the_rfc_does() {
        for length in (0..80).chain([1471, 1472, 1473, 1500]) {
            let bytes = octets(length);
            assert_eq!(Checksum::new().with(&bytes).finish(), reference(&bytes));
        }
    }

    #[test]
    fn a_sequence_at_any_alignment_sums_as_the_rfc_does() {
        let bytes = octets(64);
        for start in 0..8 {
            for end in start..bytes.len() {
                let part = &bytes[start..end];
                assert_eq!(Checksum::new().with(part).finish(), reference(part));
            }
        }
    }

    #[test]
    fn parts_at_any_alignment_meet_on_an_odd_octet() {
        let bytes = octets(96);
        for first in 0..17 {
            for second in first..40 {
                let (head, rest) = bytes.split_at(first);
                let (middle, tail) = rest.split_at(second - first);
                let sum = Checksum::new().with(head).with(middle).with(tail);
                assert_eq!(sum.finish(), reference(&bytes), "at {first} and {second}");
            }
        }
    }

    #[test]
    fn empty_parts_change_nothing() {
        let bytes = octets(9);
        let (head, tail) = bytes.split_at(3);
        let sum = Checksum::new()
            .with(&[])
            .with(head)
            .with(&[])
            .with(tail)
            .with(&[]);
        assert_eq!(sum.finish(), reference(&bytes));
    }

    #[test]
    fn words_of_all_ones_carry_at_every_alignment() {
        let bytes = vec![0xFF; 4096];
        for start in 0..8 {
            let part = &bytes[start..];
            assert_eq!(Checksum::new().with(part).finish(), reference(part));
        }
    }

    #[test]
    fn a_sequence_longer_than_one_sum_loses_no_carry() {
        for length in [65_535, 65_536, 65_537, 200_001] {
            let bytes = vec![0xFF; length];
            assert_eq!(Checksum::new().with(&bytes).finish(), reference(&bytes));
        }
    }

    #[test]
    fn parts_of_any_length_meet_on_an_odd_octet() {
        let bytes = octets(301);
        for first in 0..bytes.len() {
            for second in [0, 1, 2, 3, 33] {
                let (head, rest) = bytes.split_at(first);
                let (middle, tail) = rest.split_at(second.min(rest.len()));
                let sum = Checksum::new().with(head).with(middle).with(tail);
                assert_eq!(sum.finish(), reference(&bytes), "at {first} and {second}");
            }
        }
    }

    #[test]
    fn a_split_at_any_octet_changes_nothing() {
        let whole = Checksum::new().with(&EXAMPLE).finish();
        for split in 0..=EXAMPLE.len() {
            let (first, second) = EXAMPLE.split_at(split);
            assert_eq!(Checksum::new().with(first).with(second).finish(), whole);
        }
        let single = EXAMPLE.iter().fold(Checksum::new(), |sum, byte| {
            sum.with(core::slice::from_ref(byte))
        });
        assert_eq!(single.finish(), whole);
    }

    #[test]
    fn an_odd_sequence_pads_its_last_octet_low() {
        assert_eq!(
            Checksum::new().with(&[0x12, 0x34, 0x56]).finish(),
            Checksum::new().with(&[0x12, 0x34, 0x56, 0x00]).finish()
        );
    }

    #[test]
    fn an_ipv4_header_verifies_with_its_own_field() {
        // 192.168.0.1 to 192.168.0.199, UDP; its field computed by hand.
        let header = [
            0x45, 0x00, 0x00, 0x73, 0x00, 0x00, 0x40, 0x00, 0x40, 0x11, 0x00, 0x00, 0xC0, 0xA8,
            0x00, 0x01, 0xC0, 0xA8, 0x00, 0xC7,
        ];
        assert_eq!(Checksum::new().with(&header).finish(), 0xB861);
        let mut filled = header;
        filled[10..12].copy_from_slice(&0xB861_u16.to_be_bytes());
        assert!(Checksum::new().with(&filled).verifies());
    }

    #[test]
    fn a_long_sequence_of_ones_folds_all_its_carries() {
        let ones = [0xFF; 4096];
        assert_eq!(Checksum::new().with(&ones).finish(), 0);
    }

    #[test]
    fn a_carry_that_a_first_fold_makes_is_folded_too() {
        // 0x1FFFF folds to 0x10000, then to 1.
        assert_eq!(
            Checksum::new()
                .with(&[0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0x01])
                .finish(),
            !1
        );
    }

    /// A number adds what its octets add, wherever in a word it begins.
    #[test]
    fn numbers_sum_as_their_octets_do() {
        for before in [&[][..], &[0x9A], &[0x9A, 0xBC], &[0xFF, 0xFF, 0xFF]] {
            for numbers in [[0, 0], [0x1234, 0xFF01], [0xFFFF, 0xFFFF], [0x00FF, 0x8000]] {
                let sequence = Checksum::new().with(before);
                let octets = numbers.map(u16::to_be_bytes);
                assert_eq!(
                    sequence.numbers(numbers).with(&[7]).finish(),
                    sequence.with(octets.as_flattened()).with(&[7]).finish(),
                    "{before:x?}, {numbers:x?}"
                );
            }
        }
    }

    /// RFC 768's pseudo header by its octets: both addresses, a zero, the protocol, the length.
    #[test]
    fn a_pseudo_header_sums_as_its_octets_do() {
        for (source, destination) in [([192, 0, 2, 1], [198, 51, 100, 7]), ([255; 4], [255; 4])] {
            for length in [0_u16, 8, 0x1234, 0xFFFF] {
                let [high, low] = length.to_be_bytes();
                let octets = [source, destination, [0, 17, high, low]];
                assert_eq!(
                    ipv4_pseudo_header(
                        Ipv4Address::new(source),
                        Ipv4Address::new(destination),
                        IpProtocol::UDP,
                        length,
                    )
                    .finish(),
                    reference(octets.as_flattened())
                );
            }
        }
    }

    #[test]
    fn a_udp_datagram_covers_its_pseudo_header() {
        let mut datagram = [0x12, 0x34, 0x56, 0x78, 0, 10, 0, 0, 0xAB, 0xCD];
        let pseudo = ipv4_pseudo_header(
            Ipv4Address::new([192, 0, 2, 1]),
            Ipv4Address::new([192, 0, 2, 2]),
            IpProtocol::UDP,
            10,
        );
        let field = pseudo.with(&datagram).finish();
        datagram[6..8].copy_from_slice(&udp_field(field).to_be_bytes());
        assert!(pseudo.with(&datagram).verifies());
    }

    /// A copy summed as it goes holds its source and sums as a sum of that
    /// source alone: any length, odd ones too, at any alignment of either
    /// side (both at one offset in their words, whole words go; else word
    /// loads and octet stores), after a part that left an odd octet pending
    /// or not, and leaves the rest of its destination as it was.
    #[test]
    fn a_copy_summed_as_it_goes_is_the_copy_and_the_sum() {
        let bytes = octets(160);
        let (mut together, mut apart) = (0, 0);
        for before in [0, 1, 2, 3, 7] {
            let prefix = &bytes[..before];
            for start in 0..5 {
                for length in (0..70).chain([127, 128, 129]) {
                    let source = &bytes[start..start + length];
                    for offset in 0..5 {
                        let mut destination = vec![0xA5; offset + length + 3];
                        if length >= 8 {
                            let lined_up = source.as_ptr().align_offset(4)
                                == destination[offset..].as_ptr().align_offset(4);
                            if lined_up {
                                together += 1;
                            } else {
                                apart += 1;
                            }
                        }
                        let sum = Checksum::new()
                            .with(prefix)
                            .copied(source, &mut destination[offset..])
                            .unwrap();
                        let expected = Checksum::new().with(prefix).with(source);
                        assert_eq!(sum, expected, "{before} {start} {length} {offset}");
                        assert_eq!(sum.finish(), expected.finish());
                        assert_eq!(&destination[offset..offset + length], source);
                        assert!(destination[..offset].iter().all(|byte| *byte == 0xA5));
                        assert!(
                            destination[offset + length..]
                                .iter()
                                .all(|byte| *byte == 0xA5)
                        );
                        let mut reference_sum = prefix.to_vec();
                        reference_sum.extend_from_slice(source);
                        assert_eq!(sum.finish(), reference(&reference_sum));
                    }
                }
            }
        }
        assert!(together > 0 && apart > 0, "both ways of storing words");
    }

    /// A destination too short for its source is refused untouched.
    #[test]
    fn a_copy_into_too_little_room_writes_nothing() {
        let source = octets(9);
        let mut destination = [0x5A; 8];
        assert_eq!(
            Checksum::new().copied(&source, &mut destination),
            Err(CopyShort)
        );
        assert_eq!(destination, [0x5A; 8]);
    }

    /// A summed copy may be followed by more parts, as any part may.
    #[test]
    fn a_summed_copy_is_one_part_among_others() {
        let bytes = octets(41);
        let (head, rest) = bytes.split_at(5);
        let (middle, tail) = rest.split_at(17);
        let mut room = [0; 17];
        let sum = Checksum::new()
            .with(head)
            .copied(middle, &mut room)
            .unwrap()
            .with(tail);
        assert_eq!(sum.finish(), reference(&bytes));
        assert_eq!(room, middle);
    }

    #[test]
    fn a_computed_zero_goes_as_all_ones() {
        assert_eq!(udp_field(0), 0xFFFF);
        assert_eq!(udp_field(1), 1);
    }
}
