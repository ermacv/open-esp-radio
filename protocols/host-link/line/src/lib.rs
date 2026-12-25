//! A line of a program's log (`README.md` is its contract). On the device it is the number of
//! its text and its values as octets, which a lane copies whole; nothing of a text is there. On
//! the host the text's description says what the octets are.

#![no_std]
#![forbid(unsafe_code)]

mod description;
mod path;
mod place;
mod section;
mod value;

pub use description::{Bare, Description, Entry, NoTexts, Shown, Texts, Unreadable, texts_of};
pub use path::{DiagPath, DiagnosticPath, MAX_PATH_NAMES, MAX_PATH_WORDS};
#[doc(hidden)]
pub use place::{__holes, __place};
#[doc(hidden)]
pub use section::{__line, __line_octets, __word, __word_octets};
pub use section::{Broken, Descriptions, SECTION};
pub use value::{Hex, Ipv4, LineValue, LineValues, ValueKind};

use oer_portable_values_bounded::bits::U8;
use oer_protocols_host_link_wire::Text;
use value::{KindsField, kinds_octets};

/// What the macros name.
#[doc(hidden)]
pub mod __said {
    pub use oer_protocols_host_link_wire::{Level, Table};
}

/// The most octets that the values of one line take, their kinds among them.
pub const VALUES: usize = 43;

/// One line: its text's number, the kinds of its values and the values. It is what a lane's
/// entry holds of it, 48 octets on the chip.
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
    /// assert_eq!(Line::new(text, (&6_u8, (&true, ()))).values(), [0x81, 0, 6, 1]);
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
            if kinds_octets(V::COUNT).saturating_add(V::OCTETS) > VALUES {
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
        for pair in 0..kinds_octets(V::COUNT) {
            let kind = |at: usize| V::kind(at).map_or(U8::constant::<0>(), ValueKind::code);
            let first = pair.saturating_mul(2);
            line.push_whole(
                KindsField::from_bytes([0])
                    .with_first(kind(first))
                    .with_second(kind(first.saturating_add(1)))
                    .to_bytes(),
            );
        }
        values.put(&mut line);
        line
    }

    /// As [`Line::new`], for a format of `HOLES` holes.
    #[doc(hidden)]
    pub fn __of<V: LineValues, const HOLES: usize>(text: Text, values: V) -> Self {
        const {
            if V::COUNT != HOLES {
                panic!("a line has one value for each hole of its format");
            }
        }
        Self::new(text, values)
    }

    pub const fn text(&self) -> Text {
        self.text
    }

    /// The octets of the kinds and the values, as a frame carries them.
    pub fn values(&self) -> &[u8] {
        self.octets
            .get(..usize::from(self.length))
            .unwrap_or(&self.octets)
    }

    /// The octets that a value may still take.
    fn room(&self) -> usize {
        VALUES.saturating_sub(usize::from(self.length))
    }

    /// The octets of a value whose length its type says, laid at once. They fit: [`Line::new`]
    /// has counted them.
    fn push_whole<const N: usize>(&mut self, octets: [u8; N]) {
        let rest = self.octets.get_mut(usize::from(self.length)..);
        if let Some(place) = rest.and_then(<[u8]>::first_chunk_mut) {
            *place = octets;
            // A line's room is below 256, so no value's octets are left out here.
            self.length = self
                .length
                .saturating_add(u8::try_from(N).unwrap_or(u8::MAX));
        }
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
