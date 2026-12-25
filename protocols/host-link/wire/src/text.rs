//! The number that stands for a text, and the name of the table that has the text.

use oer_portable_values_wire::{Error, Reader};

use crate::frame::Octets;

/// The number of a text: where its description begins in its image's section of texts. Zero is
/// none. On the wire it takes one octet below 128, two below 16 384, three below 2 097 152.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Text(u32);

/// A text's number is below this.
const NUMBERS: u32 = 1 << 21;

oer_portable_values_wire::bitfield! {
    /// Seven bits of a text's number, and whether more follow: `README.md`, "A text's number".
    struct Group[1] (little) {
        bits, with_bits: (u8) = 0..7;
        more, with_more: bool = 7..8;
    }
}

oer_portable_values_wire::bitfield! {
    /// A text's number, cut into its groups: `README.md`, "A text's number".
    struct Number[4] (little) {
        value, with_value: {u32} = 0..32, view;
        first, with_first: (u8) = 0..7;
        second, with_second: (u8) = 7..14;
        third, with_third: (u8) = 14..21;
    }
}

impl Text {
    /// The text at `number`; `None` for zero and for what three octets do not hold.
    pub const fn new(number: u32) -> Option<Self> {
        if number == 0 || number >= NUMBERS {
            None
        } else {
            Some(Self(number))
        }
    }

    /// The text whose description lies at `address` of its image's section. The build of the image
    /// refuses a section in which an address is no number.
    #[inline(always)]
    pub const fn placed(address: u32) -> Self {
        Self(address)
    }

    pub const fn number(self) -> u32 {
        self.0
    }

    /// Its octets, and how many of them count.
    pub fn octets(self) -> ([u8; 3], usize) {
        let number = Number::from_bytes([0; 4]).with_value(self.0);
        let group = |bits, more| {
            let [octet] = Group::from_bytes([0])
                .with_bits(bits)
                .with_more(more)
                .to_bytes();
            octet
        };
        let (third, second) = (number.third().get() != 0, number.second().get() != 0);
        let octets = [
            group(number.first(), second || third),
            group(number.second(), third),
            group(number.third(), false),
        ];
        let length = if third {
            3
        } else if second {
            2
        } else {
            1
        };
        (octets, length)
    }

    pub(crate) fn put(self, to: &mut Octets<'_>) {
        let (octets, length) = self.octets();
        for octet in octets.iter().take(length) {
            to.push(core::slice::from_ref(octet));
        }
    }

    /// The number that `from` stands at. A zero is refused, and so is a number written longer
    /// than it is.
    ///
    /// # Errors
    ///
    /// As above, or `from` ends in it; `from` is where it was then.
    pub fn read(from: &mut Reader<'_>) -> Result<Self, Error> {
        let mut at = *from;
        let mut next = || at.u8().map(|octet| Group::from_bytes([octet]));
        let first = next()?;
        let number = Number::from_bytes([0; 4]).with_first(first.bits());
        let (number, last) = if first.more() {
            let second = next()?;
            let number = number.with_second(second.bits());
            if second.more() {
                let third = next()?;
                if third.more() {
                    return Err(Error::ValueOutOfRange);
                }
                (number.with_third(third.bits()), third)
            } else {
                (number, second)
            }
        } else {
            (number, first)
        };
        // A last group of zeros is a longer way to write a shorter number, or the zero.
        if last.bits().get() == 0 {
            return Err(Error::ValueOutOfRange);
        }
        *from = at;
        Self::new(number.value()).ok_or(Error::ValueOutOfRange)
    }
}

/// The name of a table of texts: the CRC-32C of the octets of its image's section. Two builds
/// with the same texts have one name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Table(pub u32);

impl Table {
    /// The name of the table whose section is `octets`.
    pub const fn of(octets: &[u8]) -> Self {
        Self(crate::frame::CRC32C.checksum(octets))
    }
}
