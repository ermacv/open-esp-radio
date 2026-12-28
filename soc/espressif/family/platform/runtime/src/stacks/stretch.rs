//! A stretch of the image's memory that the linker's symbols bound: a stack, the guard below one,
//! a span of code.

use oer_portable_values_address_space::{Address, Image, Offset};

/// From its first octet up to its end.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Stretch {
    start: Address<Image>,
    end: Address<Image>,
}

impl Stretch {
    /// From `start` up to `end`; none where that is empty.
    pub const fn new(start: Address<Image>, end: Address<Image>) -> Option<Self> {
        match end.checked_sub(start) {
            Some(length) if length.get() > 0 => Some(Self { start, end }),
            _ => None,
        }
    }

    /// Between two symbols, whose addresses `bounds` are; none where nothing lies there.
    #[cfg(any(test, target_arch = "riscv32"))]
    pub(crate) fn linked(bounds: &core::ops::Range<usize>) -> Option<Self> {
        Self::new(
            Address::of_usize(bounds.start)?,
            Address::of_usize(bounds.end)?,
        )
    }

    pub const fn start(self) -> Address<Image> {
        self.start
    }

    /// The first octet behind it: of a stack, where its `sp` begins.
    pub const fn end(self) -> Address<Image> {
        self.end
    }

    /// Its octets.
    pub const fn length(self) -> Offset {
        match self.end.checked_sub(self.start) {
            Some(length) => length,
            // `new` admits none that ends before it starts.
            None => Offset::new(0),
        }
    }

    pub fn contains(self, address: Address<Image>) -> bool {
        (self.start..self.end).contains(&address)
    }

    /// Whether `sp` may be the stack pointer of code on this stack: of an empty one it is the
    /// end.
    #[cfg(any(test, target_arch = "riscv32"))]
    pub(crate) fn holds_sp(self, sp: Address<Image>) -> bool {
        (self.start..=self.end).contains(&sp)
    }

    /// Its upper part from the word at `address` on; none where that is no word of it.
    #[cfg(any(test, target_arch = "riscv32"))]
    pub(crate) fn part_above(self, address: Address<Image>) -> Option<Self> {
        (self.contains(address) && address.get().is_multiple_of(4)).then_some(Self {
            start: address,
            end: self.end,
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn stretch(start: u32, octets: u32) -> Stretch {
        Stretch::new(Address::new(start), Address::new(start + octets)).unwrap()
    }

    #[test]
    fn a_stretch_holds_its_octets_and_a_stack_s_pointer_its_end_too() {
        let stack = stretch(0x2f00_0100, 0x40);
        assert_eq!(stack.length(), Offset::new(0x40));
        for (address, inside, sp) in [
            (0x2f00_00ff, false, false),
            (0x2f00_0100, true, true),
            (0x2f00_013f, true, true),
            (0x2f00_0140, false, true),
            (0x2f00_0141, false, false),
        ] {
            let address = Address::new(address);
            assert_eq!(stack.contains(address), inside, "{address:?}");
            assert_eq!(stack.holds_sp(address), sp, "{address:?}");
        }
        for end in [0x40, 0x3c] {
            assert_eq!(Stretch::new(Address::new(0x40), Address::new(end)), None);
        }
    }

    #[test]
    fn an_upper_part_begins_at_a_word_of_the_stack() {
        let stack = stretch(0x2f00_0100, 0x40);
        let from = |address| stack.part_above(Address::new(address));
        assert_eq!(from(0x2f00_0104), Some(stretch(0x2f00_0104, 0x3c)));
        for outside in [0x2f00_0102, 0x2f00_00fc, 0x2f00_0140] {
            assert_eq!(from(outside), None, "{outside:#x}");
        }
    }
}
