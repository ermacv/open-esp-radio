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

pub use description::{
    Bare, Description, Entry, NoTexts, Shown, Texts, Unreadable, Value, texts_of,
};
pub use path::{DiagPath, DiagnosticPath, MAX_PATH_NAMES, MAX_PATH_WORDS};
#[doc(hidden)]
pub use place::{__holes, __place};
#[doc(hidden)]
pub use section::{__line, __line_octets, __word, __word_octets};
pub use section::{Broken, Descriptions, SECTION};
pub use value::{
    Code, EarlyValue, EarlyValues, Hex, Ipv4, LineValue, LineValues, Octets, ValueKind,
};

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

/// The most of a line of the early writer, which holds what a panic of the start before said:
/// its file and its message among the numbers.
pub const EARLY_VALUES: usize = 132;

/// One line: its text's number, the kinds of its values and the values. It is what a lane's
/// entry holds of it, 48 octets on the chip.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Line<const ROOM: usize = VALUES> {
    text: Text,
    length: u8,
    octets: [u8; ROOM],
}

/// A line of the early writer, which goes into its frame at once and through no lane.
pub type EarlyLine = Line<EARLY_VALUES>;

const _: () = {
    if EARLY_VALUES > u8::MAX as usize || size_of::<Line>() != 48 {
        panic!("a line of a lane lies in 48 octets, and the length of any in one");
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
        Self::made(text, values)
    }

    /// As [`Line::new`], for a format of `HOLES` holes.
    #[doc(hidden)]
    pub fn __of<V: LineValues, const HOLES: usize>(text: Text, values: V) -> Self {
        Self::counted::<V, HOLES>(text, values)
    }
}

impl Line {
    /// The same line for the early writer.
    pub fn early(&self) -> EarlyLine {
        let mut line = EarlyLine {
            text: self.text,
            length: 0,
            octets: [0; EARLY_VALUES],
        };
        line.push(self.values());
        line
    }
}

impl EarlyLine {
    /// The early writer's line of `text` for a format of `HOLES` holes: it takes [`Octets`] too.
    #[doc(hidden)]
    pub fn __early<V: EarlyValues, const HOLES: usize>(text: Text, values: V) -> Self {
        Self::counted::<V, HOLES>(text, values)
    }
}

impl<const ROOM: usize> Line<ROOM> {
    fn counted<V: EarlyValues, const HOLES: usize>(text: Text, values: V) -> Self {
        const {
            if V::COUNT != HOLES {
                panic!("a line has one value for each hole of its format");
            }
        }
        Self::made(text, values)
    }

    fn made<V: EarlyValues>(text: Text, values: V) -> Self {
        const {
            if kinds_octets(V::COUNT).saturating_add(V::OCTETS) > ROOM {
                panic!("a line's values fit its room");
            }
            if V::PATH_INSIDE {
                panic!("an error's path is the last value of its line");
            }
        }
        let mut line = Self {
            text,
            length: 0,
            octets: [0; ROOM],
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
        ROOM.saturating_sub(usize::from(self.length))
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
