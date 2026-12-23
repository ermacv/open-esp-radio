//! One line of text, built in place.

use core::fmt;

/// A line's room, its end included.
const ROOM: usize = 96;

/// One line: what does not fit is refused whole, as `core::fmt` reports it.
pub(crate) struct Line {
    text: [u8; ROOM],
    length: usize,
}

impl Line {
    pub(crate) const fn new() -> Self {
        Self {
            text: [0; ROOM],
            length: 0,
        }
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        self.text.get(..self.length).unwrap_or_default()
    }
}

impl fmt::Write for Line {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let end = self.length.checked_add(text.len()).ok_or(fmt::Error)?;
        let room = self.text.get_mut(self.length..end).ok_or(fmt::Error)?;
        for (cell, octet) in room.iter_mut().zip(text.bytes()) {
            *cell = octet;
        }
        self.length = end;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use core::fmt::Write as _;

    use super::*;

    #[test]
    fn a_line_holds_what_fits_and_refuses_the_rest_whole() {
        let mut line = Line::new();
        write!(line, "{:?}", Some(7)).unwrap();
        assert_eq!(line.bytes(), b"Some(7)");
        let long = "x".repeat(ROOM);
        assert_eq!(line.write_str(&long), Err(fmt::Error));
        assert_eq!(line.bytes(), b"Some(7)");
    }
}
