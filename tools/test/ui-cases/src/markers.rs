//! The errors that a case's markers expect, and their match with those that rustc reports.

pub(crate) const MARKER: &str = "// ui-error";

/// An error a marker expects, at the place its primary location names.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Expected {
    pub(crate) place: Place,
    pub(crate) error: ExpectedError,
}

/// Where an expected error's primary location lies.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Place {
    /// This line of the case.
    Line(usize),
    /// Outside the case (`@outside`).
    Outside,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ExpectedError {
    /// `error[E0499]: …`
    Code(String),
    /// `error[E0080]: <message>`, the whole header.
    CodeAndMessage(String, String),
    /// `error: <message>`, for an error rustc reports without a code.
    Message(String),
}

impl ExpectedError {
    fn matches(&self, header: &str) -> bool {
        match self {
            Self::Code(code) => header.starts_with(&format!("error[{code}]")),
            Self::CodeAndMessage(..) | Self::Message(_) => header == self.to_string(),
        }
    }
}

impl core::fmt::Display for ExpectedError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Code(code) => write!(f, "error[{code}]"),
            Self::CodeAndMessage(code, message) => write!(f, "error[{code}]: {message}"),
            Self::Message(message) => write!(f, "error: {message}"),
        }
    }
}

/// An error as rustc reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Reported {
    /// `error[E0499]: …`, or `error: …` for an error without a code.
    pub(crate) header: String,
    /// The line of the case that its primary location names; none outside the case.
    pub(crate) line: Option<usize>,
    /// The whole of it, as rustc renders it.
    pub(crate) text: String,
}

impl Expected {
    /// Whether `reported` is this error at this place.
    fn is(&self, reported: &Reported) -> bool {
        self.error.matches(&reported.header)
            && match (&self.place, reported.line) {
                (Place::Line(expected), Some(line)) => line == *expected,
                (Place::Outside, None) => true,
                (Place::Line(_), None) | (Place::Outside, Some(_)) => false,
            }
    }

    /// What is wrong where no error of `reported` is this one.
    fn missed(&self, reported: &[Reported]) -> String {
        let elsewhere: Vec<String> = reported
            .iter()
            .filter(|reported| self.error.matches(&reported.header))
            .map(|reported| place(reported.line))
            .collect();
        let expected = match self.place {
            Place::Line(line) => place(Some(line)),
            Place::Outside => place(None),
        };
        if elsewhere.is_empty() {
            format!("no {}, which the marker for {expected} expects", self.error)
        } else {
            format!(
                "{} is reported at {}, but the marker expects {expected}",
                self.error,
                elsewhere.join(", ")
            )
        }
    }
}

fn place(line: Option<usize>) -> String {
    line.map_or_else(
        || "outside the case".to_owned(),
        |line| format!("line {line}"),
    )
}

/// What of `reported` is not as `expected`: each marker names one error, and each error has
/// its marker.
pub(crate) fn unlike(expected: &[Expected], reported: &[Reported]) -> Vec<String> {
    let mut unnamed: Vec<&Reported> = reported.iter().collect();
    let mut failures = Vec::new();
    for expected in expected {
        match unnamed.iter().position(|reported| expected.is(reported)) {
            Some(at) => {
                unnamed.remove(at);
            }
            None => failures.push(expected.missed(reported)),
        }
    }
    failures.extend(
        unnamed
            .into_iter()
            .map(|reported| format!("no marker names this error:\n{}", reported.text)),
    );
    failures
}

/// The error of every `// ui-error[@±N | @outside]: <CODE | message>` marker,
/// in source order.
pub(crate) fn markers(source: &str) -> Result<Vec<Expected>, String> {
    let mut expected = Vec::new();
    // A marker's line is counted from one, as rustc reports it.
    for (number, line) in (1_usize..).zip(source.lines()) {
        let Some((_, rest)) = line.split_once(MARKER) else {
            continue;
        };
        let Some((offset, error)) = rest.split_once(':') else {
            return Err(format!("line {number}: `{MARKER}` needs `:` and an error"));
        };
        let place = match offset {
            "" => Some(Place::Line(number)),
            "@outside" => Some(Place::Outside),
            offset => offset
                .strip_prefix('@')
                .and_then(|offset| offset.parse::<isize>().ok())
                .and_then(|offset| number.checked_add_signed(offset))
                .filter(|&target| target != number)
                .map(Place::Line),
        }
        .ok_or_else(|| {
            format!(
                "line {number}: `{MARKER}{offset}` is no offset like `@-1`, `@+2` or `@outside`"
            )
        })?;
        let error =
            expected_error(error.trim()).map_err(|reason| format!("line {number}: {reason}"))?;
        if place == Place::Outside && matches!(error, ExpectedError::Code(_)) {
            return Err(format!(
                "line {number}: `@outside` names no line, so it needs the code and its whole \
                 message, `E0080: <message>`"
            ));
        }
        expected.push(Expected { place, error });
    }
    if expected.is_empty() {
        return Err(format!("no `{MARKER}: <CODE | message>` marker"));
    }
    Ok(expected)
}

/// A code `E` and four digits, optionally followed by `: <message>`, or else
/// an error message.
fn expected_error(error: &str) -> Result<ExpectedError, String> {
    if error.is_empty() {
        return Err(format!("`{MARKER}` names no error"));
    }
    let (head, message) = match error.split_once(':') {
        Some((head, message)) => (head, Some(message.trim())),
        None => (error, None),
    };
    let code = head.strip_prefix('E').is_some_and(|digits| {
        digits.len() == 4 && digits.bytes().all(|byte| byte.is_ascii_digit())
    });
    Ok(match (code, message) {
        (true, None) => ExpectedError::Code(head.to_owned()),
        (true, Some("")) => return Err(format!("`{head}:` names no message")),
        (true, Some(message)) => ExpectedError::CodeAndMessage(head.to_owned(), message.to_owned()),
        (false, _) => ExpectedError::Message(error.to_owned()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(line: usize, code: &str) -> Expected {
        Expected {
            place: Place::Line(line),
            error: ExpectedError::Code(code.into()),
        }
    }

    fn message(line: usize, message: &str) -> Expected {
        Expected {
            place: Place::Line(line),
            error: ExpectedError::Message(message.into()),
        }
    }

    fn outside(code: &str, message: &str) -> Expected {
        Expected {
            place: Place::Outside,
            error: ExpectedError::CodeAndMessage(code.into(), message.into()),
        }
    }

    #[test]
    fn markers_yield_their_errors_and_places_in_order() {
        let source = "let a = x; // ui-error: E0499\nlet b = y; // ui-error: E0382\n\
                      fn f() {} // ui-error: lifetime may not live long enough\n\
                      const A: u8 = f(); // ui-error@outside: E0080: evaluation panicked: no\n";
        assert_eq!(
            markers(source),
            Ok(vec![
                code(1, "E0499"),
                code(2, "E0382"),
                message(3, "lifetime may not live long enough"),
                outside("E0080", "evaluation panicked: no"),
            ])
        );
    }

    #[test]
    fn an_explicit_offset_moves_the_expected_line() {
        let source = "\n\nfn f( // ui-error@-1: E0185\n// ui-error@+2: E0382\n";
        assert_eq!(
            markers(source),
            Ok(vec![code(2, "E0185"), code(6, "E0382")])
        );
    }

    #[test]
    fn a_case_without_a_marker_is_an_error() {
        assert!(markers("#[cfg(ui_reject)]\nlet a = x;\n").is_err());
    }

    #[test]
    fn a_malformed_marker_is_an_error() {
        for source in [
            "let a = x; // ui-error:\n",
            "let a = x; // ui-error E0499\n",
            "let a = x; // ui-error@x: E0499\n",
            "let a = x; // ui-error@+0: E0499\n",
            "let a = x; // ui-error@-5: E0499\n",
            "let a = x; // ui-error: E0499:\n",
            // Outside the case no line names the error, so the code alone
            // does not.
            "const A: u8 = f(); // ui-error@outside: E0080\n",
        ] {
            assert!(markers(source).is_err(), "{source}");
        }
    }

    fn reported(header: &str, line: Option<usize>) -> Reported {
        Reported {
            header: header.to_owned(),
            line,
            text: format!("{header} in full"),
        }
    }

    const BORROW: &str = "error[E0499]: cannot borrow `x` as mutable more than once at a time";

    #[test]
    fn an_expected_error_must_sit_at_its_place() {
        let errors = [
            reported(BORROW, Some(7)),
            reported("error: lifetime may not live long enough", Some(12)),
            reported("error[E0308]: mismatched types", None),
        ];
        let expected = [
            code(7, "E0499"),
            message(12, "lifetime may not live long enough"),
            outside("E0308", "mismatched types"),
        ];
        assert_eq!(unlike(&expected, &errors), Vec::<String>::new());
        for (wrong, why) in [
            (code(8, "E0499"), "is reported at line 7"),
            (code(7, "E0382"), "no error[E0382]"),
            (code(3, "E0308"), "is reported at outside the case"),
            // A message names the whole header, not a prefix of it.
            (message(12, "lifetime"), "no error: lifetime"),
            (
                outside("E0308", "mismatched"),
                "no error[E0308]: mismatched",
            ),
        ] {
            let failures = unlike(&[wrong], &errors);
            assert!(failures[0].contains(why), "{failures:?}");
        }
    }

    #[test]
    fn each_error_has_a_marker_of_its_own() {
        let twice = [reported(BORROW, Some(7)), reported(BORROW, Some(7))];
        let one = [code(7, "E0499")];
        assert_eq!(
            unlike(&one, &twice),
            [format!("no marker names this error:\n{BORROW} in full")]
        );
        assert_eq!(
            unlike(&[code(7, "E0499"), code(7, "E0499")], &twice),
            Vec::<String>::new()
        );
        // Two markers and one error.
        assert_eq!(
            unlike(&[code(7, "E0499"), code(7, "E0499")], &twice[..1]).len(),
            1
        );
    }
}
