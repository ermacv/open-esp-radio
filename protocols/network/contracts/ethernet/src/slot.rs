//! The room one frame is written into.

/// The octets of a frame, or of a payload, that was written in a [`Slot`]: never more than the slot
/// has.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Filled(usize);

impl Filled {
    /// How many.
    #[must_use]
    pub const fn octets(self) -> usize {
        self.0
    }
}

/// One frame's room in a port's buffer. What an earlier frame left there is nobody's: the writer
/// writes every octet of its own.
#[derive(Debug)]
pub struct Slot<'s> {
    bytes: &'s mut [u8],
}

impl<'s> Slot<'s> {
    /// The room `bytes`.
    pub const fn new(bytes: &'s mut [u8]) -> Self {
        Self { bytes }
    }

    /// The room's octets.
    pub const fn octets(&mut self) -> &mut [u8] {
        self.bytes
    }

    /// The room's first `octets` as a frame that was written there; `None` if the room is
    /// shorter.
    #[must_use]
    #[optimize(speed)] pub const fn filled(&self, octets: usize) -> Option<Filled> {
        if octets <= self.bytes.len() {
            Some(Filled(octets))
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests;
