//! The path of a nested error: the numbers of its variants' names from the outermost to the
//! innermost, and the numbers that the innermost carries. A type describes itself with an
//! exhaustive `match` over its own variants, so a new variant breaks the build.

use oer_portable_values_bounded::bits::U8;
use oer_protocols_host_link_wire::Text;

use crate::Line;
use crate::value::WordField;

/// The most names that one path keeps.
pub const MAX_PATH_NAMES: usize = 6;
/// The most numbers that one path keeps.
pub const MAX_PATH_WORDS: usize = 4;

/// An error that says its path to a line.
pub trait DiagnosticPath: Copy {
    /// Give the name of this value's variant, then whatever its payload adds.
    fn push_path(&self, path: &mut DiagPath);
}

/// A path that is put together. What does not fit is told by a mark.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DiagPath {
    names: [Option<Text>; MAX_PATH_NAMES],
    words: [Option<u32>; MAX_PATH_WORDS],
    cut: bool,
}

oer_portable_values_wire::bitfield! {
    /// What a path holds: `README.md`, "An error's path".
    pub(crate) struct PathField[1] (little) {
        pub(crate) names, with_names: (u8) = 0..3;
        pub(crate) words, with_words: (u8) = 3..6;
        pub(crate) cut, with_cut: bool = 6..7;
    }
}

const _: () = {
    if MAX_PATH_NAMES > 7 || MAX_PATH_WORDS > 7 {
        panic!("a path's counts fit their fields");
    }
};

impl DiagPath {
    /// The path of `error`.
    pub fn of(error: &impl DiagnosticPath) -> Self {
        let mut path = Self {
            names: [None; MAX_PATH_NAMES],
            words: [None; MAX_PATH_WORDS],
            cut: false,
        };
        error.push_path(&mut path);
        path
    }

    /// The name of a variant.
    pub fn name(&mut self, name: Text) {
        self.cut |= !take(&mut self.names, name);
    }

    /// A number that the variant carries.
    pub fn word(&mut self, word: u32) {
        self.cut |= !take(&mut self.words, word);
    }

    /// Into the room that `line` has left, its first octet at the least.
    pub(crate) fn put<const ROOM: usize>(&self, line: &mut Line<ROOM>) {
        let mut room = line.room().saturating_sub(1);
        let mut fits = |octets: usize| match room.checked_sub(octets) {
            Some(left) => {
                room = left;
                true
            }
            None => false,
        };
        let names = || self.names.iter().flatten().map(|name| name.octets());
        let words = || {
            self.words
                .iter()
                .flatten()
                .map(|word| WordField::from_bytes([0; 4]).with_value(*word).to_bytes())
        };
        let named = names().take_while(|(_, length)| fits(*length)).count();
        let worded = words().take_while(|word| fits(word.len())).count();
        let cut = self.cut || named < names().count() || worded < words().count();
        let field = PathField::from_bytes([0])
            .with_names(count(named))
            .with_words(count(worded))
            .with_cut(cut);
        line.push(&field.to_bytes());
        for (octets, length) in names().take(named) {
            line.push(octets.get(..length).unwrap_or(&octets));
        }
        for word in words().take(worded) {
            line.push(&word);
        }
    }
}

/// Put `value` into the first free of `slots`; whether there was one.
fn take<T>(slots: &mut [Option<T>], value: T) -> bool {
    let Some(slot) = slots.iter_mut().find(|slot| slot.is_none()) else {
        return false;
    };
    *slot = Some(value);
    true
}

/// `count`, which the check above keeps below eight.
fn count(count: usize) -> U8<3> {
    u8::try_from(count)
        .ok()
        .and_then(|count| U8::new(count).ok())
        .unwrap_or(U8::constant::<0>())
}
