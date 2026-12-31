//! Stage-two image header and payload checksum.
//!
//! The runtime linker script emits the header at the start of the image
//! (from the symbols the links define, `oer-build-chip-render`'s `link`), the host packer stores the payload
//! CRC and the bootstrap validates both before transferring control. The CRC
//! covers the whole payload with the checksum field read as zero
//! (`oer_portable_values_checksum::RecordCrc32`, its field at [`CRC_OFFSET`]).
#![no_std]
#![forbid(unsafe_code)]

use core::mem::{offset_of, size_of};

use oer_portable_values_address_space::Offset;

/// `"STG2"` in little-endian byte order.
pub const MAGIC: u32 = 0x3247_5453;

/// Bootstrap/runtime handoff ABI version.
pub const ABI_VERSION: u32 = 2;

/// Little-endian image header at the stage-two load address.
#[repr(C)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Header {
    pub magic: u32,
    pub abi_version: u32,
    /// Required load address of the image.
    pub load_address: u32,
    /// Inherited-stack entry point.
    pub entry: u32,
    /// End of the initialized payload.
    pub payload_end: u32,
    /// PSRAM BSS that the bootstrap may clear; empty when data stays in SRAM.
    pub bss_start: u32,
    pub bss_end: u32,
    pub header_size: u32,
    /// Executable range.
    pub text_start: u32,
    pub text_end: u32,
    /// The harts the image uses, one bit per hart (bit `n` for hart `n`):
    /// the bootstrap opens a used secondary hart's instruction bus.
    pub harts: u32,
    pub payload_crc32: u32,
}

/// Size of [`Header`] in the image.
pub const HEADER_BYTES: usize = size_of::<Header>();

/// Byte offset of [`Header::payload_crc32`] in the image.
pub const CRC_OFFSET: Offset = match Offset::of_usize(offset_of!(Header, payload_crc32)) {
    Some(offset) => offset,
    None => panic!("the header fits the address width"),
};

/// The header's word at octet `start` of an image, readable in a constant. `None` for an image
/// too short to hold it.
const fn word_of(image: &[u8], start: usize) -> Option<u32> {
    let Some((_, rest)) = image.split_at_checked(start) else {
        return None;
    };
    match rest.first_chunk::<4>() {
        Some(word) => Some(u32::from_le_bytes(*word)),
        None => None,
    }
}

/// The entry word of an image's header, readable in a constant: the address
/// the bootstrap enters. `None` for an image too short to hold it.
pub const fn entry_of(image: &[u8]) -> Option<u32> {
    word_of(image, offset_of!(Header, entry))
}

/// The harts an image uses, as its header's word names them: a bit a hart.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UsedHarts(u32);

impl UsedHarts {
    /// No hart: what an image too short to hold a header uses.
    pub const NONE: Self = Self(0);

    /// The harts of the header's word `harts`.
    pub const fn of_word(harts: u32) -> Self {
        Self(harts)
    }

    /// Whether the image uses the hart of number `hart`.
    pub const fn uses(self, hart: u32) -> bool {
        match self.0.checked_shr(hart) {
            Some(from) => from & 1 == 1,
            None => false,
        }
    }

    /// Whether every hart used has a number below `harts`.
    pub const fn lie_below(self, harts: u32) -> bool {
        match self.0.checked_shr(harts) {
            Some(beyond) => beyond == 0,
            None => true,
        }
    }
}

/// The harts an image uses by its header, readable in a constant. `None`
/// for an image too short to hold it.
pub const fn harts_of(image: &[u8]) -> Option<UsedHarts> {
    match word_of(image, offset_of!(Header, harts)) {
        Some(harts) => Some(UsedHarts::of_word(harts)),
        None => None,
    }
}

/// The octets that the bootstrap zeroes behind an image's payload, by its header, readable in a
/// constant. `None` for an image too short to hold it.
pub const fn zeroed_of(image: &[u8]) -> Option<u32> {
    match (
        word_of(image, offset_of!(Header, bss_start)),
        word_of(image, offset_of!(Header, bss_end)),
    ) {
        (Some(start), Some(end)) => Some(end.saturating_sub(start)),
        _ => None,
    }
}

impl Header {
    /// Reads a header from the start of an image.
    pub fn from_le_bytes(image: &[u8]) -> Option<Self> {
        Some(Self {
            magic: word_of(image, offset_of!(Header, magic))?,
            abi_version: word_of(image, offset_of!(Header, abi_version))?,
            load_address: word_of(image, offset_of!(Header, load_address))?,
            entry: word_of(image, offset_of!(Header, entry))?,
            payload_end: word_of(image, offset_of!(Header, payload_end))?,
            bss_start: word_of(image, offset_of!(Header, bss_start))?,
            bss_end: word_of(image, offset_of!(Header, bss_end))?,
            header_size: word_of(image, offset_of!(Header, header_size))?,
            text_start: word_of(image, offset_of!(Header, text_start))?,
            text_end: word_of(image, offset_of!(Header, text_end))?,
            harts: word_of(image, offset_of!(Header, harts))?,
            payload_crc32: word_of(image, offset_of!(Header, payload_crc32))?,
        })
    }

    /// Serializes the header as it appears in the image.
    pub fn to_le_bytes(&self) -> [u8; HEADER_BYTES] {
        let words = [
            self.magic,
            self.abi_version,
            self.load_address,
            self.entry,
            self.payload_end,
            self.bss_start,
            self.bss_end,
            self.header_size,
            self.text_start,
            self.text_end,
            self.harts,
            self.payload_crc32,
        ];
        let mut bytes = [0; HEADER_BYTES];
        // Twelve words fill the twelve-word header exactly.
        for (byte, value) in bytes
            .iter_mut()
            .zip(words.into_iter().flat_map(u32::to_le_bytes))
        {
            *byte = value;
        }
        bytes
    }

    /// Whether the magic, ABI version and header size match this format.
    pub const fn is_compatible(&self) -> bool {
        self.magic == MAGIC
            && self.abi_version == ABI_VERSION
            && self.header_size as usize == HEADER_BYTES
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_portable_values_checksum::RecordCrc32;

    fn header(payload_crc32: u32) -> Header {
        Header {
            magic: MAGIC,
            abi_version: ABI_VERSION,
            load_address: 0x1000,
            entry: 0x1040,
            payload_end: 0x2000,
            bss_start: 0x2000,
            bss_end: 0x2100,
            header_size: u32::try_from(HEADER_BYTES).unwrap(),
            text_start: 0x1030,
            text_end: 0x1800,
            harts: 0b11,
            payload_crc32,
        }
    }

    fn image(payload_crc32: u32) -> [u8; HEADER_BYTES + 3] {
        let mut image = [0xa5; HEADER_BYTES + 3];
        image[..HEADER_BYTES].copy_from_slice(&header(payload_crc32).to_le_bytes());
        image
    }

    #[test]
    fn the_used_harts_word_is_readable_in_a_constant() {
        const IMAGE: [u8; HEADER_BYTES] = {
            let mut bytes = [0; HEADER_BYTES];
            bytes[offset_of!(Header, harts)] = 0b11;
            bytes
        };
        const HARTS: Option<UsedHarts> = harts_of(&IMAGE);
        assert_eq!(HARTS, Some(UsedHarts::of_word(0b11)));
        assert_eq!(harts_of(&image(0)), Some(UsedHarts::of_word(0b11)));
        assert_eq!(harts_of(&IMAGE[..offset_of!(Header, harts) + 3]), None);
    }

    #[test]
    fn a_hart_is_used_by_its_own_bit_and_none_lies_beyond_the_word() {
        for (word, zero, one, last) in [
            (0, false, false, false),
            (0b01, true, false, false),
            (0b10, false, true, false),
            (1 << 31, false, false, true),
        ] {
            let harts = UsedHarts::of_word(word);
            assert_eq!(
                (harts.uses(0), harts.uses(1), harts.uses(31), harts.uses(32)),
                (zero, one, last, false)
            );
        }
        let second = UsedHarts::of_word(0b10);
        assert!(!second.lie_below(0) && !second.lie_below(1) && second.lie_below(2));
        assert!(UsedHarts::NONE.lie_below(0));
        assert!(UsedHarts::of_word(u32::MAX).lie_below(32));
    }

    #[test]
    fn the_zeroed_octets_are_those_between_the_header_s_bounds() {
        assert_eq!(zeroed_of(&image(0)), Some(0x100));
        assert_eq!(
            zeroed_of(&image(0)[..offset_of!(Header, bss_end) + 3]),
            None
        );
        let reversed = Header {
            bss_end: 0x1fff,
            ..header(0)
        };
        assert_eq!(zeroed_of(&reversed.to_le_bytes()), Some(0));
    }

    #[test]
    fn header_round_trips_and_short_images_are_rejected() {
        let bytes = image(0x0102_0304);
        let parsed = Header::from_le_bytes(&bytes).unwrap();
        assert_eq!(parsed, header(0x0102_0304));
        assert!(parsed.is_compatible());
        assert_eq!(Header::from_le_bytes(&bytes[..HEADER_BYTES - 1]), None);
    }

    #[test]
    fn incompatible_headers_are_detected() {
        for change in [
            |h: &mut Header| h.magic ^= 1,
            |h: &mut Header| h.abi_version += 1,
            |h: &mut Header| h.header_size += 4,
        ] {
            let mut header = header(0);
            change(&mut header);
            assert!(!header.is_compatible());
        }
    }

    /// The value of the fixture line `key`.
    fn fixture(key: &str) -> &'static str {
        include_str!("../fixtures/stage-two.txt")
            .lines()
            .find_map(|line| line.strip_prefix(key)?.strip_prefix(' '))
            .unwrap()
    }

    #[test]
    fn the_shared_packing_fixture_is_this_format() {
        let hex = fixture("unpacked").as_bytes();
        let mut unpacked = [0_u8; 64];
        assert_eq!(hex.len(), unpacked.len() * 2);
        for (byte, pair) in unpacked.iter_mut().zip(hex.as_chunks::<2>().0) {
            let digit = |c: u8| u8::try_from((c as char).to_digit(16).unwrap()).unwrap();
            *byte = digit(pair[0]) << 4 | digit(pair[1]);
        }
        let crc = u32::from_str_radix(fixture("crc32"), 16).unwrap();
        let header = Header::from_le_bytes(&unpacked).unwrap();
        assert!(header.is_compatible());
        assert_eq!(header.payload_crc32, 0);
        assert_eq!(RecordCrc32::of(&unpacked, CRC_OFFSET), crc);
        // The stored CRC does not change its own calculation.
        let mut packed = unpacked;
        let at = usize::try_from(CRC_OFFSET.get()).unwrap();
        packed[at..at + size_of::<u32>()].copy_from_slice(&crc.to_le_bytes());
        assert_eq!(RecordCrc32::of(&packed, CRC_OFFSET), crc);
    }
}
