//! Lines on the console without formatting on the target: by the early writer,
//! which waits for room within its budget per record and counts what it
//! drops. [`println!`](crate::println) writes one application line
//! ([`oer_portable_records_diagnostics::Line`]): its static text pieces and its values in
//! order, which the host prints as text. The target builds no text and calls
//! no formatter.

/// A number the line prints as `0x`-prefixed hexadecimal.
pub use oer_portable_records_diagnostics::Hex;
/// An address the line prints dotted.
pub use oer_portable_records_diagnostics::Ipv4;
/// What a line prints: the numbers, `bool`, [`Hex`], [`Ipv4`], and every
/// error that describes itself as a diagnostic path, which ends the line.
pub use oer_portable_records_diagnostics::LineValue;
/// How an error describes itself to a line: its variants' names and numbers.
pub use oer_portable_records_diagnostics::{DiagPath, DiagnosticPath};
/// A line, as a console is given it, and what became of one.
pub use oer_portable_records_diagnostics::{Line, Written};

#[doc(hidden)]
pub use oer_portable_records_diagnostics as __diagnostics;

/// Write one line to the console: `println!(console,
/// "OER-WIFI ipv4 {}/{}", Ipv4(address), prefix)`. Each `{}` takes the next value, a
/// [`LineValue`]: [`Hex`] and [`Ipv4`] choose a value's text, and an error
/// (a [`DiagnosticPath`]) is the last value, with no text after it. A hole
/// takes no options. The target sends the format's pieces and the values;
/// the host prints the line. It evaluates to what the console says of
/// the line, [`Written`] of the early writer.
///
/// The console is `chip.console`, the early writer, which a start has until it makes the
/// console's device of it: after that no line is written so, and none compiles.
///
/// The format, the count of values, the words they take and the text are
/// checked when the line compiles
/// ([`oer_portable_records_diagnostics::typed_line!`]). Only an error's path has a length
/// its type does not give: what of it does not fit is left out, and the
/// host prints `line-truncated`.
///
/// ```compile_fail,E0080
/// # struct Early;
/// # impl Early { fn line(&mut self, _: oer::print::Line) -> bool { true } }
/// # let mut console = Early;
/// let error = 7_u8;
/// // A hole with options.
/// let _ = oer::println!(console, "OER-WIFI connect-failed {error:?}");
/// ```
///
/// ```
/// # struct Early;
/// # impl Early { fn line(&mut self, _: oer::print::Line) -> bool { true } }
/// # let mut console = Early;
/// let channel = 6_u8;
/// let _ = oer::println!(console, "OER-WIFI connected channel={}", channel);
/// ```
#[macro_export]
macro_rules! println {
    ($console:expr, $($arg:tt)*) => {
        $console.line($crate::print::__diagnostics::typed_line!($($arg)*))
    };
}

#[cfg(test)]
mod tests {
    use crate::print::{Hex, Ipv4};

    #[test]
    fn a_line_carries_its_pieces_and_values_in_order() {
        let prefix = 24_u8;
        let note = crate::print::__diagnostics::typed_line!(
            "OER-WIFI ipv4 {}/{} {}",
            Ipv4([10, 0, 0, 2]),
            prefix,
            Hex(0x2a)
        )
        .note();
        assert_eq!(note.names(), ["OER-WIFI ipv4 ", "/", " "]);
        assert_eq!(note.words()[1..], [0x0a00_0002, 24, 0x2a]);
        assert!(!note.overflowed());
    }

    /// The macro hands the console the line it was given, and answers what the console does.
    #[test]
    fn a_line_goes_to_the_console_that_is_named() {
        struct Heard(Vec<String>);
        impl Heard {
            fn line(&mut self, line: crate::print::Line) -> usize {
                self.0.push(line.note().names().concat());
                self.0.len()
            }
        }
        let mut console = Heard(Vec::new());
        assert_eq!(crate::println!(console, "OER-RESULT: {}", 7_u8), 1);
        assert_eq!(crate::println!(&mut console, "done"), 2);
        assert_eq!(console.0, ["OER-RESULT: ", "done"]);
    }
}
