//! The values of a line.

use oer_portable_values_bounded::bits::U8;
use oer_protocols_host_link_wire::Text;

use crate::Line;
use crate::path::{DiagPath, DiagnosticPath};

/// What a value is, as its line says it before the values.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ValueKind {
    U8,
    U16,
    U32,
    U64,
    I8,
    I16,
    I32,
    /// One octet: 0 or 1.
    Flag,
    /// A `u32`, shown as `0x` and its hexadecimal digits.
    Hex,
    /// An address, its first octet first.
    Ipv4,
    /// The number of a text: a word of a closed set.
    Text,
    /// An error's path. It is the last.
    Path,
    /// Octets of text behind the octet that counts them: what a record of the last start said.
    /// No lane takes it, since a lane's entry lies in 48 octets.
    Octets,
}

impl ValueKind {
    /// Its code; zero is none.
    pub(crate) const fn code(self) -> U8<4> {
        match self {
            Self::U8 => U8::constant::<1>(),
            Self::U16 => U8::constant::<2>(),
            Self::U32 => U8::constant::<3>(),
            Self::U64 => U8::constant::<4>(),
            Self::I8 => U8::constant::<5>(),
            Self::I16 => U8::constant::<6>(),
            Self::I32 => U8::constant::<7>(),
            Self::Flag => U8::constant::<8>(),
            Self::Hex => U8::constant::<9>(),
            Self::Ipv4 => U8::constant::<10>(),
            Self::Text => U8::constant::<11>(),
            Self::Path => U8::constant::<12>(),
            Self::Octets => U8::constant::<13>(),
        }
    }

    pub(crate) const fn of(code: U8<4>) -> Option<Self> {
        Some(match code.get() {
            1 => Self::U8,
            2 => Self::U16,
            3 => Self::U32,
            4 => Self::U64,
            5 => Self::I8,
            6 => Self::I16,
            7 => Self::I32,
            8 => Self::Flag,
            9 => Self::Hex,
            10 => Self::Ipv4,
            11 => Self::Text,
            12 => Self::Path,
            13 => Self::Octets,
            _ => return None,
        })
    }
}

oer_portable_values_wire::bitfield! {
    /// Two kinds of a line's values: `README.md`, "The kinds".
    pub(crate) struct KindsField[1] (little) {
        pub(crate) first, with_first: (u8) = 0..4;
        pub(crate) second, with_second: (u8) = 4..8;
    }
}

/// The octets that the kinds of `values` values take, their end among them.
pub(crate) const fn kinds_octets(values: usize) -> usize {
    if values == 0 {
        0
    } else {
        (values / 2).saturating_add(1)
    }
}

mod sealed {
    /// Only this package says what a value is.
    pub trait Sealed {}
}

/// A value that a line takes: the numbers, `bool`, [`Hex`], [`Ipv4`], a [`Text`], and an error
/// that says its path, which ends its line.
///
/// It is `Copy`, so no type is one that erases itself at its end: a secret is not. A `usize` is
/// none: its octets are the machine's, and a length has a type.
pub trait LineValue: Copy + sealed::Sealed {
    const KIND: ValueKind;
    /// The octets it takes; of a path the fewest.
    const OCTETS: usize;
    #[doc(hidden)]
    fn put(&self, line: &mut Line);
}

oer_portable_values_wire::bitfield! {
    /// A number of two octets: `README.md`, "On the device".
    pub(crate) struct HalfField[2] (little) {
        pub(crate) value, with_value: {u16} = 0..16;
    }
}

oer_portable_values_wire::bitfield! {
    /// A number of four octets: `README.md`, "On the device".
    pub(crate) struct WordField[4] (little) {
        pub(crate) value, with_value: {u32} = 0..32;
    }
}

oer_portable_values_wire::bitfield! {
    /// A number of eight octets: `README.md`, "On the device".
    pub(crate) struct WideField[8] (little) {
        pub(crate) value, with_value: {u64} = 0..64;
    }
}

macro_rules! numbers {
    ($($type:ty: $kind:ident, |$value:ident| $octets:expr;)*) => {$(
        impl sealed::Sealed for $type {}
        impl LineValue for $type {
            const KIND: ValueKind = ValueKind::$kind;
            const OCTETS: usize = size_of::<$type>();
            fn put(&self, line: &mut Line) {
                let $value = *self;
                line.push_whole($octets);
            }
        }
    )*};
}
numbers! {
    u8: U8, |value| [value];
    u16: U16, |value| HalfField::from_bytes([0; 2]).with_value(value).to_bytes();
    u32: U32, |value| WordField::from_bytes([0; 4]).with_value(value).to_bytes();
    u64: U64, |value| WideField::from_bytes([0; 8]).with_value(value).to_bytes();
    i8: I8, |value| [value.cast_unsigned()];
    i16: I16, |value| HalfField::from_bytes([0; 2]).with_value(value.cast_unsigned()).to_bytes();
    i32: I32, |value| WordField::from_bytes([0; 4]).with_value(value.cast_unsigned()).to_bytes();
}

impl sealed::Sealed for bool {}
impl LineValue for bool {
    const KIND: ValueKind = ValueKind::Flag;
    const OCTETS: usize = 1;
    fn put(&self, line: &mut Line) {
        line.push_whole([u8::from(*self)]);
    }
}

/// A number shown as `0x` and its hexadecimal digits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Hex(pub u32);

impl sealed::Sealed for Hex {}
impl LineValue for Hex {
    const KIND: ValueKind = ValueKind::Hex;
    const OCTETS: usize = size_of::<u32>();
    fn put(&self, line: &mut Line) {
        self.0.put(line);
    }
}

/// An IPv4 address, shown with its dots.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Ipv4(pub [u8; 4]);

impl sealed::Sealed for Ipv4 {}
impl LineValue for Ipv4 {
    const KIND: ValueKind = ValueKind::Ipv4;
    const OCTETS: usize = 4;
    fn put(&self, line: &mut Line) {
        line.push_whole(self.0);
    }
}

impl sealed::Sealed for Text {}
impl LineValue for Text {
    const KIND: ValueKind = ValueKind::Text;
    const OCTETS: usize = 3;
    fn put(&self, line: &mut Line) {
        let (octets, length) = self.octets();
        line.push(octets.get(..length).unwrap_or(&octets));
    }
}

impl<T: DiagnosticPath> sealed::Sealed for T {}
impl<T: DiagnosticPath> LineValue for T {
    const KIND: ValueKind = ValueKind::Path;
    const OCTETS: usize = 1;
    fn put(&self, line: &mut Line) {
        DiagPath::of(self).put(line);
    }
}

/// The values of one line as a list, `(&first, (&second, ()))`.
pub trait LineValues {
    /// The octets they take, of a path the fewest.
    const OCTETS: usize;
    const COUNT: usize;
    /// Whether an error's path stands before another value.
    const PATH_INSIDE: bool;
    /// The kind of the value at place `at`; none behind the last.
    #[doc(hidden)]
    fn kind(at: usize) -> Option<ValueKind>;
    #[doc(hidden)]
    fn put(&self, line: &mut Line);
}

impl LineValues for () {
    const OCTETS: usize = 0;
    const COUNT: usize = 0;
    const PATH_INSIDE: bool = false;
    fn kind(_: usize) -> Option<ValueKind> {
        None
    }
    fn put(&self, _: &mut Line) {}
}

impl<V: LineValue, R: LineValues> LineValues for (&V, R) {
    const OCTETS: usize = V::OCTETS.saturating_add(R::OCTETS);
    const COUNT: usize = R::COUNT.saturating_add(1);
    const PATH_INSIDE: bool =
        R::PATH_INSIDE || (matches!(V::KIND, ValueKind::Path) && R::COUNT > 0);
    fn kind(at: usize) -> Option<ValueKind> {
        at.checked_sub(1).map_or(Some(V::KIND), R::kind)
    }
    fn put(&self, line: &mut Line) {
        self.0.put(line);
        self.1.put(line);
    }
}
