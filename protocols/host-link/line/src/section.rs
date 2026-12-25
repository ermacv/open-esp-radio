//! The section of texts: how a description lies in it, written when its line compiles and read by
//! the build of the image.

use oer_portable_values_wire::Reader;
use oer_protocols_host_link_wire::{Level, Text};

use crate::description::{Description, Entry};

/// The input section that [`line!`](crate::line) and [`text!`](crate::text) place their octets
/// in. A link keeps it in the ELF and loads nothing of it. Its first octet is none of theirs, so
/// no text has the number zero.
pub const SECTION: &str = ".oer.text";

const LINE: u8 = 1;
const WORD: u8 = 2;

oer_portable_values_wire::bitfield! {
    /// `README.md`, "In the section": what every description begins with.
    struct WhatField[1] (little) {
        what, with_what: {u8} = 0..8;
    }
}

oer_portable_values_wire::bitfield! {
    /// `README.md`, "In the section": what a line's description says before its texts.
    struct LineField[5] (little) {
        level, with_level: {u8} = 0..8;
        line, with_line: {u32} = 8..40;
    }
}

oer_portable_values_wire::bitfield! {
    /// `README.md`, "In the section": the octets of the text behind it.
    struct LengthField[2] (little) {
        octets, with_octets: {u16} = 0..16;
    }
}

/// Octets that are put together in a constant.
struct Made<const N: usize> {
    octets: [u8; N],
    at: usize,
}

impl<const N: usize> Made<N> {
    const fn new() -> Self {
        Self {
            octets: [0; N],
            at: 0,
        }
    }

    const fn push(mut self, from: &[u8]) -> Self {
        let mut from = from;
        while let [octet, rest @ ..] = from {
            let mut slots: &mut [u8] = &mut self.octets;
            let mut before = self.at;
            while let [slot, behind @ ..] = slots {
                if before == 0 {
                    *slot = *octet;
                    break;
                }
                before = before.saturating_sub(1);
                slots = behind;
            }
            self.at = self.at.saturating_add(1);
            from = rest;
        }
        self
    }

    /// `text` behind its length, which [`text_octets`] has checked.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "`text_octets` gives a longer text no octets"
    )]
    const fn text(self, text: &str) -> Self {
        let length = LengthField::from_bytes([0; 2])
            .with_octets(text.len() as u16)
            .to_bytes();
        self.push(&length).push(text.as_bytes())
    }
}

/// The octets of `text` with its length before it; none where the length does not say it.
const fn text_octets(text: &str) -> Option<usize> {
    if text.len() > u16::MAX as usize {
        None
    } else {
        Some(size_of::<LengthField>().saturating_add(text.len()))
    }
}

/// The octets of a line's description.
#[doc(hidden)]
pub const fn __line_octets(file: &str, format: &str) -> Option<usize> {
    match (text_octets(file), text_octets(format)) {
        (Some(file), Some(format)) => Some(
            size_of::<WhatField>()
                .saturating_add(size_of::<LineField>())
                .saturating_add(file)
                .saturating_add(format),
        ),
        _ => None,
    }
}

/// A line's description.
#[doc(hidden)]
pub const fn __line<const N: usize>(level: Level, file: &str, line: u32, format: &str) -> [u8; N] {
    let what = WhatField::from_bytes([0]).with_what(LINE).to_bytes();
    let head = LineField::from_bytes([0; 5])
        .with_level(level.code())
        .with_line(line)
        .to_bytes();
    Made::new()
        .push(&what)
        .push(&head)
        .text(file)
        .text(format)
        .octets
}

/// The octets of a word's description.
#[doc(hidden)]
pub const fn __word_octets(word: &str) -> Option<usize> {
    match text_octets(word) {
        Some(word) => Some(size_of::<WhatField>().saturating_add(word)),
        None => None,
    }
}

/// A word's description.
#[doc(hidden)]
pub const fn __word<const N: usize>(word: &str) -> [u8; N] {
    let what = WhatField::from_bytes([0]).with_what(WORD).to_bytes();
    Made::new().push(&what).text(word).octets
}

/// Why a section of texts is none. `at` is the octet where the description begins that does not
/// read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Broken {
    /// The section is empty, or its first octet is a description's.
    Begins,
    /// What begins here ends too soon, or is no description.
    Description { at: usize },
    /// A description has a place that no number names: the section is too long.
    TooFar { at: usize },
    /// The line's source is named by a path of the machine that built it.
    ForeignPath { at: usize },
}

/// The descriptions of a section in their order, each under its number. Behind one that does not
/// read there is nothing.
#[derive(Clone, Debug)]
pub struct Descriptions<'a> {
    from: Reader<'a>,
    at: usize,
}

impl<'a> Descriptions<'a> {
    /// The descriptions in `section`, the octets of a linked image's [`SECTION`].
    ///
    /// # Errors
    ///
    /// It does not begin as one.
    pub fn new(section: &'a [u8]) -> Result<Self, Broken> {
        match section.split_first() {
            Some((0, rest)) => Ok(Self {
                from: Reader::new(rest),
                at: 1,
            }),
            Some(_) | None => Err(Broken::Begins),
        }
    }

    fn read(&mut self) -> Option<Entry<'a>> {
        let from = &mut self.from;
        match WhatField::from_bytes(from.read().ok()?).what() {
            LINE => {
                let head = LineField::from_bytes(from.read().ok()?);
                Some(Entry::Line(Description {
                    level: Level::of(head.level())?,
                    line: head.line(),
                    file: text(from)?,
                    format: text(from)?,
                }))
            }
            WORD => text(from).map(Entry::Word),
            _ => None,
        }
    }
}

fn text<'a>(from: &mut Reader<'a>) -> Option<&'a str> {
    let length = LengthField::from_bytes(from.read().ok()?).octets();
    core::str::from_utf8(from.take(usize::from(length)).ok()?).ok()
}

impl<'a> Iterator for Descriptions<'a> {
    type Item = Result<(Text, Entry<'a>), Broken>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.from.is_empty() {
            return None;
        }
        let (at, left) = (self.at, self.from.remaining().len());
        let read = self.read();
        self.at = at.saturating_add(left.saturating_sub(self.from.remaining().len()));
        let said = match read {
            None => Err(Broken::Description { at }),
            Some(Entry::Line(line)) if foreign(line.file) => Err(Broken::ForeignPath { at }),
            Some(entry) => u32::try_from(at)
                .ok()
                .and_then(Text::new)
                .map(|text| (text, entry))
                .ok_or(Broken::TooFar { at }),
        };
        if said.is_err() {
            self.from = Reader::new(&[]);
        }
        Some(said)
    }
}

/// Whether `file` is no path within the repository: it begins at a root or at a drive, or
/// leaves the repository.
fn foreign(file: &str) -> bool {
    file.starts_with(['/', '\\'])
        || file.contains(':')
        || file.split(['/', '\\']).any(|part| part == "..")
}
