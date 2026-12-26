//! The two macros by which a program names a text.

use oer_protocols_host_link_wire::{Table, Text};

/// Place `octets` in the section of texts and give their number.
///
/// The number is the static's address, as an integer: the section lies at the address zero of
/// the ELF, and at that address the chip has no memory of the program's. So nobody may read the
/// static, and nobody can: its name ends with this block, and what leaves it has no way back to
/// a pointer.
#[doc(hidden)]
#[macro_export]
macro_rules! __described {
    ($length:expr, $octets:expr) => {{
        const LENGTH: usize = match $length {
            Some(length) => length,
            None => panic!("a text has 65535 octets at the most"),
        };
        const OCTETS: [u8; LENGTH] = $octets;
        // The section is sound: no script loads it and no code reads the static, whose address
        // alone is used, as a number. A caller names nothing of the section.
        #[cfg_attr(target_os = "none", unsafe(link_section = ".oer.text"))]
        static PLACE: [u8; LENGTH] = OCTETS;
        $crate::__place(
            &raw const PLACE,
            const { $crate::__said::Table::of(&OCTETS) },
        )
    }};
}

/// The number of the text whose description lies at `place`.
#[cfg(target_os = "none")]
#[doc(hidden)]
#[inline(always)]
#[expect(
    clippy::cast_possible_truncation,
    reason = "an address of a chip has 32 bits"
)]
pub fn __place<const N: usize>(place: *const [u8; N], _: Table) -> Text {
    Text::placed(place.addr() as u32)
}

/// On a computer there is no such section: the number is made of the text, so that a test's
/// line is the same in each run. No table has it.
#[cfg(not(target_os = "none"))]
#[doc(hidden)]
pub fn __place<const N: usize>(_: *const [u8; N], octets: Table) -> Text {
    use oer_portable_values_bounded::bits::U32;
    Text::new(U32::<21>::field::<0>(octets.0).get()).unwrap_or(Text::placed(1))
}

/// The number of a word: a name of an error's variant or of a lane, a value of a closed set. The
/// word itself stays in the ELF.
///
/// ```
/// # use oer_protocols_host_link_line::text;
/// assert_ne!(text!("kept"), text!("set-up"));
/// ```
#[macro_export]
macro_rules! text {
    ($word:literal) => {
        $crate::__described!({ $crate::__word_octets($word) }, $crate::__word($word))
    };
}

/// One line of level `Error`, `Warn`, `Info` or `Debug`: `line!(Info, "ipv4 {}/{}",
/// Ipv4(address), prefix)`. Each `{}` takes the next value, a
/// [`LineValue`](crate::LineValue). The format, the source's file and line and the level stay in
/// the ELF.
///
/// ```
/// # use oer_protocols_host_link_line::{Bare, Ipv4, line};
/// let line = line!(Info, "ipv4 {}/{}", Ipv4([10, 0, 0, 2]), 24_u8);
/// assert_eq!(Bare::new(line.values()).unwrap().to_string(), "10.0.0.2 24");
/// ```
///
/// A brace that is not `{}`:
///
/// ```compile_fail,E0080
/// # use oer_protocols_host_link_line::line;
/// let _ = line!(Info, "channel {:?}", 1_u8);
/// ```
///
/// A value for no hole:
///
/// ```compile_fail,E0080
/// # use oer_protocols_host_link_line::line;
/// let _ = line!(Info, "channel", 1_u8);
/// ```
///
/// A hole without a value:
///
/// ```compile_fail,E0080
/// # use oer_protocols_host_link_line::line;
/// let _ = line!(Info, "channel {} {}", 1_u8);
/// ```
///
/// A length of the machine's own width:
///
/// ```compile_fail,E0277
/// # use oer_protocols_host_link_line::line;
/// let _ = line!(Info, "taken {}", 1_usize);
/// ```
#[macro_export]
macro_rules! line {
    ($level:ident, $($line:tt)*) => {
        $crate::__said_line!(__of, $level, $($line)*)
    };
}

/// One line of the early writer, as [`line!`](crate::line): it takes the text of a start before
/// too ([`Octets`](crate::Octets)).
///
/// ```
/// # use oer_protocols_host_link_line::{Bare, Octets, early_line};
/// let line = early_line!(Error, "refused: {}", Octets::<8>::of(b"entropy"));
/// assert_eq!(Bare::new(line.values()).unwrap().to_string(), "entropy");
/// ```
///
/// A line of a lane takes no such text:
///
/// ```compile_fail,E0277
/// # use oer_protocols_host_link_line::{Octets, line};
/// let _ = line!(Error, "refused: {}", Octets::<8>::of(b"entropy"));
/// ```
#[macro_export]
macro_rules! early_line {
    ($level:ident, $($line:tt)*) => {
        $crate::__said_line!(__early, $level, $($line)*)
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __said_line {
    ($of:ident, $level:ident, $format:literal $(, $value:expr)* $(,)?) => {
        $crate::Line::$of::<
            _,
            {
                match $crate::__holes($format) {
                    Some(holes) => holes,
                    None => {
                        panic!("a line's format holds braces only as a bare pair, without options")
                    }
                }
            },
        >(
            $crate::__described!(
                { $crate::__line_octets(::core::file!(), $format) },
                $crate::__line(
                    $crate::__said::Level::$level,
                    ::core::file!(),
                    ::core::line!(),
                    $format,
                )
            ),
            $crate::__values!($($value),*),
        )
    };
}

/// The values of a line as the list [`LineValues`](crate::LineValues) walks.
#[doc(hidden)]
#[macro_export]
macro_rules! __values {
    () => {
        ()
    };
    ($first:expr $(, $rest:expr)*) => {
        (&$first, $crate::__values!($($rest),*))
    };
}

/// How many `{}` are in `format`; none where it has another brace.
#[doc(hidden)]
pub const fn __holes(format: &str) -> Option<usize> {
    let mut rest = format.as_bytes();
    let mut holes = 0_usize;
    loop {
        rest = match rest {
            [] => return Some(holes),
            [b'{', b'}', behind @ ..] => {
                holes = holes.saturating_add(1);
                behind
            }
            [b'{' | b'}', ..] => return None,
            [_, behind @ ..] => behind,
        };
    }
}
