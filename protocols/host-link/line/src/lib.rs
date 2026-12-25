//! A line of a program's log (`README.md` is its contract). On the device it is the number of
//! its text and its values as octets, which a lane copies whole; nothing of a text is there. On
//! the host the text's description says what the octets are.

#![no_std]
#![forbid(unsafe_code)]

mod description;
mod path;
mod value;

pub use description::{Description, Entry, NoTexts, Shown, Texts, Unreadable, texts_of};
pub use path::{DiagPath, DiagnosticPath, MAX_PATH_NAMES, MAX_PATH_WORDS};
pub use value::{Hex, Ipv4, LineValue, LineValues, ValueKind};

use oer_protocols_host_link_wire::Text;

/// The most octets that the values of one line take.
pub const VALUES: usize = 43;

/// One line: its text's number and its values. It is what a lane's entry holds of it, 48 octets
/// on the chip.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Line {
    text: Text,
    length: u8,
    octets: [u8; VALUES],
}

const _: () = {
    if VALUES > u8::MAX as usize || size_of::<Line>() != 48 {
        panic!("a line lies in 48 octets, and its length in one");
    }
};

impl Line {
    /// The line of `text` with `values`, `(&first, (&second, ()))`. That they fit is known from
    /// their types when the line compiles; an error's path, which may stand last alone, leaves
    /// out what finds no room and says so.
    ///
    /// ```
    /// # use oer_protocols_host_link_line::Line;
    /// # use oer_protocols_host_link_wire::Text;
    /// let text = Text::new(7).unwrap();
    /// assert_eq!(Line::new(text, (&6_u8, (&true, ()))).values(), [6, 1]);
    /// ```
    ///
    /// Values that do not fit:
    ///
    /// ```compile_fail,E0080
    /// # use oer_protocols_host_link_line::Line;
    /// # use oer_protocols_host_link_wire::Text;
    /// let text = Text::new(7).unwrap();
    /// let _ = Line::new(text, (&1_u64, (&2_u64, (&3_u64, (&4_u64, (&5_u64, (&6_u64, ())))))));
    /// ```
    ///
    /// A value after an error's path:
    ///
    /// ```compile_fail,E0080
    /// # use oer_protocols_host_link_line::{DiagPath, DiagnosticPath, Line};
    /// # use oer_protocols_host_link_wire::Text;
    /// #[derive(Clone, Copy)]
    /// struct Failed;
    /// impl DiagnosticPath for Failed {
    ///     fn push_path(&self, _: &mut DiagPath) {}
    /// }
    /// let text = Text::new(7).unwrap();
    /// let _ = Line::new(text, (&Failed, (&1_u8, ())));
    /// ```
    pub fn new<V: LineValues>(text: Text, values: V) -> Self {
        const {
            if V::OCTETS > VALUES {
                panic!("a line's values fit its room");
            }
            if V::PATH_INSIDE {
                panic!("an error's path is the last value of its line");
            }
        }
        let mut line = Self {
            text,
            length: 0,
            octets: [0; VALUES],
        };
        values.put(&mut line);
        line
    }

    pub const fn text(&self) -> Text {
        self.text
    }

    /// The values' octets, as a frame carries them.
    pub fn values(&self) -> &[u8] {
        self.octets
            .get(..usize::from(self.length))
            .unwrap_or(&self.octets)
    }

    /// The octets that a value may still take.
    fn room(&self) -> usize {
        VALUES.saturating_sub(usize::from(self.length))
    }

    /// The next value's octets. They fit: [`Line::new`] has counted them, and a path asks for
    /// the [`room`](Self::room).
    fn push(&mut self, octets: &[u8]) {
        let at = usize::from(self.length);
        for (slot, octet) in self.octets.iter_mut().skip(at).zip(octets) {
            *slot = *octet;
            self.length = self.length.saturating_add(1);
        }
    }
}

#[cfg(test)]
extern crate std;
#[cfg(test)]
mod tests;
