//! A record's checksum by a word at a time ([`RecordCrc32ByWord`]).
//!
//! The register after four octets is the exclusive or of four lookups, one for
//! each octet of the word that the register and the octets make together: the
//! `n`th table has what an octet comes to with `n` octets of zero behind it.

use oer_portable_values_address_space::Offset;
use oer_portable_values_bounded::Index;

use crate::{STEPS, eight_steps};

/// What each octet makes of the register, with none, one, two and three octets of zero behind it.
/// The first is the table of an octet at a time.
static TABLES: [[u32; 256]; 4] = {
    let once = zero_behind(&STEPS);
    let twice = zero_behind(&once);
    [STEPS, once, twice, zero_behind(&twice)]
};

/// The table of an octet with one more octet of zero behind it than `table` has.
const fn zero_behind(table: &[u32; 256]) -> [u32; 256] {
    let mut next = *table;
    let mut rest: &mut [u32] = &mut next;
    while let [place, behind @ ..] = rest {
        *place = eight_steps(*place);
        rest = behind;
    }
    next
}

/// [`RecordCrc32`](crate::RecordCrc32) by four octets at a time where they are given so. It
/// takes them by four tables of 1 024 octets each, which an image that names it carries.
#[derive(Clone, Copy, Debug)]
pub struct RecordCrc32ByWord {
    register: u32,
    /// The place of the next octet.
    place: usize,
    /// The place of the field's first octet.
    field: usize,
}

impl RecordCrc32ByWord {
    /// The checksum of a record whose field begins at octet `field`.
    pub const fn with_field_at(field: Offset) -> Self {
        let field = field.get() as usize;
        // No record is longer, so a field from here on is behind it; and how far a place lies
        // before such a one never looks like a place within it.
        const LONGEST: usize = isize::MAX as usize;
        Self {
            register: u32::MAX,
            place: 0,
            field: if field < LONGEST { field } else { LONGEST },
        }
    }

    /// Take the record's next octet.
    pub fn push(&mut self, octet: u8) {
        let octet = if self.place.wrapping_sub(self.field) < size_of::<u32>() {
            0
        } else {
            octet
        };
        let [steps, ..] = &TABLES;
        let [lowest, ..] = self.register.to_le_bytes();
        self.register = (self.register >> 8) ^ Index::from_byte(lowest ^ octet).read(steps);
        // No record has more octets than the address space.
        self.place = self.place.wrapping_add(1);
    }

    /// Take the record's next four octets, in the order in which they lie.
    #[inline]
    pub fn push_word(&mut self, octets: [u8; 4]) {
        // From three octets before the field's first to three behind it: the word has some of it.
        const BEFORE: usize = size_of::<u32>() - 1;
        const PLACES: usize = BEFORE + size_of::<u32>();
        let first = self.field.wrapping_sub(BEFORE);
        if self.place.wrapping_sub(first) < PLACES {
            octets.into_iter().for_each(|octet| self.push(octet));
            return;
        }
        let [none, one, two, three] = &TABLES;
        let [a, b, c, d] = (self.register ^ u32::from_le_bytes(octets)).to_le_bytes();
        self.register = Index::from_byte(a).read(three)
            ^ Index::from_byte(b).read(two)
            ^ Index::from_byte(c).read(one)
            ^ Index::from_byte(d).read(none);
        self.place = self.place.wrapping_add(size_of::<u32>());
    }

    /// The record's checksum.
    pub const fn finish(self) -> u32 {
        !self.register
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{POLYNOMIAL, RecordCrc32};

    /// A field that no record of the tests reaches.
    const NOWHERE: Offset = Offset::new(u32::MAX);

    /// The record's checksum bit by bit, as the polynomial is defined, its field as zero.
    fn reference(octets: &[u8], field: Offset) -> u32 {
        let field = usize::try_from(field.get()).unwrap();
        let mut register = u32::MAX;
        for (place, octet) in octets.iter().enumerate() {
            let in_field = place >= field && place < field.saturating_add(4);
            register ^= if in_field { 0 } else { u32::from(*octet) };
            for _ in 0..8 {
                register = (register >> 1) ^ if register & 1 == 1 { POLYNOMIAL } else { 0 };
            }
        }
        !register
    }

    /// `before` octets one by one, then words, then what is left one by one.
    fn by_word(octets: &[u8], before: usize, field: Offset) -> u32 {
        let mut crc = RecordCrc32ByWord::with_field_at(field);
        let (first, rest) = octets.split_at(before);
        first.iter().for_each(|octet| crc.push(*octet));
        let (words, last) = rest.as_chunks::<4>();
        words.iter().for_each(|word| crc.push_word(*word));
        last.iter().for_each(|octet| crc.push(*octet));
        crc.finish()
    }

    /// Octets with no pattern of a word's length.
    fn octets() -> [u8; 61] {
        let mut register = 0x1d_u8;
        [(); 61].map(|()| {
            register = register.wrapping_mul(0x4d).wrapping_add(0x35);
            register ^ (register >> 3)
        })
    }

    #[test]
    fn it_is_the_reference_s_at_every_beginning_and_every_end() {
        let octets = octets();
        for length in 0..=octets.len() {
            let record = &octets[..length];
            let expected = reference(record, NOWHERE);
            for before in 0..=length.min(7) {
                assert_eq!(
                    by_word(record, before, NOWHERE),
                    expected,
                    "{length} {before}"
                );
            }
            assert_eq!(RecordCrc32::of(record, NOWHERE), expected);
        }
    }

    /// The field lies on a word of the sum, or across two, at the record's beginning, across its
    /// end, or behind it.
    #[test]
    fn the_field_counts_as_zero_wherever_it_lies_in_the_words() {
        let octets = octets();
        for field in (0..67).map(Offset::new) {
            let expected = reference(&octets, field);
            for before in 0..4 {
                assert_eq!(
                    by_word(&octets, before, field),
                    expected,
                    "{field:?} {before}"
                );
            }
            assert_eq!(RecordCrc32::of(&octets, field), expected);
        }
        assert_ne!(
            reference(&octets, Offset::new(8)),
            reference(&octets, Offset::new(9))
        );
    }
}
