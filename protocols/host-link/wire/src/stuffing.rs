//! Consistent overhead byte stuffing, read octet by octet, so that a piece that is no frame can
//! be given back as it came.
//!
//! SOURCE: S. Cheshire, M. Baker, "Consistent Overhead Byte Stuffing", IEEE/ACM Transactions on
//! Networking 7(2), 1999, section III.

use core::cell::Cell;

/// What a block stands for behind its octets.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Behind {
    /// The block is the longest there is, or none was read yet.
    Nothing,
    Zero,
}

/// The octets that a piece without a zero stands for. The piece may be written over behind the
/// octet that was read last: what it stands for is never longer than it.
#[derive(Clone)]
pub(crate) struct Unstuffed<'a> {
    rest: &'a [Cell<u8>],
    /// The octets left of the block that is read.
    left: u8,
    /// What the block that is read stands for behind its octets, unless the piece ends with it.
    behind: Behind,
    torn: bool,
}

impl<'a> Unstuffed<'a> {
    pub(crate) const fn new(piece: &'a [Cell<u8>]) -> Self {
        Self {
            rest: piece,
            left: 0,
            behind: Behind::Nothing,
            torn: piece.is_empty(),
        }
    }

    /// Whether what was read ended inside a block.
    pub(crate) const fn torn(&self) -> bool {
        self.torn
    }
}

impl Iterator for Unstuffed<'_> {
    type Item = u8;

    fn next(&mut self) -> Option<u8> {
        loop {
            let Some((octet, rest)) = self.rest.split_first() else {
                self.torn |= self.left != 0;
                return None;
            };
            self.rest = rest;
            if let Some(left) = self.left.checked_sub(1) {
                self.left = left;
                return Some(octet.get());
            }
            // The octet is a block's code. A zero is none; no piece holds one.
            let code = octet.get();
            let Some(left) = code.checked_sub(1) else {
                self.torn = true;
                self.rest = &[];
                return None;
            };
            self.left = left;
            let next = if code == u8::MAX {
                Behind::Nothing
            } else {
                Behind::Zero
            };
            match core::mem::replace(&mut self.behind, next) {
                Behind::Zero => return Some(0),
                Behind::Nothing => {}
            }
        }
    }
}
