//! The CRC-32 of IEEE Std 802.3 over octets in order ([`Crc32`]), and of a
//! record that holds its own checksum ([`RecordCrc32`]).
//!
//! Both take an octet at a time by one table of 1 024 octets. [`by_word`] has the
//! same record's checksum by four octets at a time and four such tables, for who
//! sums megabytes: an image carries them where it names that module alone.

#![no_std]
#![forbid(unsafe_code)]

use oer_portable_values_address_space::Offset;
use oer_portable_values_bounded::Index;

pub mod by_word;

/// The polynomial, its bits reversed: an octet's least significant bit is
/// taken first.
///
/// SOURCE: IEEE Std 802.3-2022, 3.2.9 (the generating polynomial of the frame
/// check sequence).
const POLYNOMIAL: u32 = 0xedb8_8320;

/// The register behind eight steps: an octet of zero behind what it holds.
const fn eight_steps(mut register: u32) -> u32 {
    let mut step = 0;
    while step < u8::BITS {
        let taken = 0_u32.wrapping_sub(register & 1);
        register = (register >> 1) ^ (POLYNOMIAL & taken);
        step = step.wrapping_add(1);
    }
    register
}

/// What eight steps of the register make of each octet that stands alone in it.
const STEPS: [u32; 256] = {
    let mut steps = [0; 256];
    let mut octet = 0_u32;
    let mut rest: &mut [u32] = &mut steps;
    while let [place, behind @ ..] = rest {
        *place = eight_steps(octet);
        rest = behind;
        octet = octet.wrapping_add(1);
    }
    steps
};

/// The checksum of the octets given so far. It takes each by a table of 1 024 octets, which an
/// image that reads it carries.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Crc32 {
    register: u32,
}

impl Crc32 {
    /// The standard's checksum: its register starts with every bit set.
    pub const fn new() -> Self {
        Self::from_register(u32::MAX)
    }

    /// A checksum whose register starts at `register`.
    pub const fn from_register(register: u32) -> Self {
        Self { register }
    }

    /// Take the next octet.
    pub fn push(&mut self, octet: u8) {
        let [lowest, ..] = self.register.to_le_bytes();
        let steps = Index::<256>::from_byte(lowest ^ octet).read(&STEPS);
        self.register = (self.register >> 8) ^ steps;
    }

    /// The checksum: the register's complement.
    pub const fn finish(self) -> u32 {
        !self.register
    }
}

impl Default for Crc32 {
    fn default() -> Self {
        Self::new()
    }
}

/// The checksum of a record that holds it: the four octets of its field count
/// as zero, so the stored value does not change its own calculation.
#[derive(Clone, Copy, Debug)]
pub struct RecordCrc32 {
    crc: Crc32,
    /// The place of the next octet.
    place: usize,
    /// The place of the field's first octet.
    field: usize,
}

impl RecordCrc32 {
    /// The checksum of a record whose field begins at octet `field`.
    pub const fn with_field_at(field: Offset) -> Self {
        Self {
            crc: Crc32::new(),
            place: 0,
            field: field.get() as usize,
        }
    }

    /// Take the record's next octet.
    pub fn push(&mut self, octet: u8) {
        let field = self.field..self.field.saturating_add(size_of::<u32>());
        self.crc.push(if field.contains(&self.place) {
            0
        } else {
            octet
        });
        // No record has more octets than the address space.
        self.place = self.place.saturating_add(1);
    }

    /// The record's checksum.
    pub const fn finish(self) -> u32 {
        self.crc.finish()
    }

    /// The checksum of the whole record `octets`.
    pub fn of(octets: &[u8], field: Offset) -> u32 {
        let mut crc = Self::with_field_at(field);
        octets.iter().for_each(|octet| crc.push(*octet));
        crc.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crc(from: Crc32, octets: &[u8]) -> u32 {
        octets
            .iter()
            .fold(from, |mut crc, octet| {
                crc.push(*octet);
                crc
            })
            .finish()
    }

    #[test]
    fn it_is_the_standard_s_checksum() {
        // The check value of CRC-32/ISO-HDLC.
        assert_eq!(crc(Crc32::new(), b"123456789"), 0xcbf4_3926);
        assert_eq!(crc(Crc32::new(), b""), 0);
    }

    /// Bit by bit, as the polynomial is defined.
    #[test]
    fn an_octet_s_eight_steps_are_the_polynomial_s() {
        for octet in 0..=u8::MAX {
            for register in [0, 0x1234_5678, u32::MAX] {
                let mut bits = register ^ u32::from(octet);
                for _ in 0..8 {
                    bits = (bits >> 1) ^ if bits & 1 == 1 { POLYNOMIAL } else { 0 };
                }
                assert_eq!(crc(Crc32::from_register(register), &[octet]), !bits);
            }
        }
    }

    #[test]
    fn a_register_goes_on_where_another_ended() {
        let whole = crc(Crc32::new(), b"123456789");
        let first = crc(Crc32::new(), b"1234");
        assert_eq!(crc(Crc32::from_register(!first), b"56789"), whole);
    }

    #[test]
    fn the_stored_value_does_not_change_its_own_calculation() {
        let mut record = *b"record....after";
        let sum = RecordCrc32::of(&record, Offset::new(6));
        record[6..10].copy_from_slice(&sum.to_le_bytes());
        assert_eq!(RecordCrc32::of(&record, Offset::new(6)), sum);
        record[10] ^= 1;
        assert_ne!(RecordCrc32::of(&record, Offset::new(6)), sum);
    }

    #[test]
    fn a_field_behind_the_record_changes_nothing() {
        assert_eq!(
            RecordCrc32::of(b"123456789", Offset::new(u32::MAX)),
            0xcbf4_3926
        );
    }
}
