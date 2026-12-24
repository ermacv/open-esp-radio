//! A span of time in a record: a number in the unit its field's name says
//! (`interval_ms`), a [`Duration`] one step inside. A field takes the module
//! of its unit: `#[serde(rename = "interval_ms", with = "spans::millis")]`.
//! A span finer than the unit loses the rest.

use std::time::Duration;

/// The module of one unit.
macro_rules! unit {
    ($(#[$doc:meta])* $unit:ident, $from:ident, $whole:expr) => {
        $(#[$doc])*
        pub mod $unit {
            use std::time::Duration;

            use serde::{Deserialize, Deserializer, Serializer};

            /// `span` as the record's number; the largest where it holds more.
            pub fn of(span: Duration) -> u64 {
                let whole: fn(Duration) -> u128 = $whole;
                u64::try_from(whole(span)).unwrap_or(u64::MAX)
            }

            /// # Errors
            /// The format's own.
            pub fn serialize<S: Serializer>(span: &Duration, out: S) -> Result<S::Ok, S::Error> {
                out.serialize_u64(of(*span))
            }

            /// # Errors
            /// It is no whole number, or the format's own.
            pub fn deserialize<'a, D: Deserializer<'a>>(from: D) -> Result<Duration, D::Error> {
                u64::deserialize(from).map(Duration::$from)
            }

            /// A span that may be absent: null.
            pub mod absent {
                use std::time::Duration;

                use serde::{Deserialize, Deserializer, Serialize, Serializer};

                /// # Errors
                /// The format's own.
                pub fn serialize<S: Serializer>(
                    span: &Option<Duration>,
                    out: S,
                ) -> Result<S::Ok, S::Error> {
                    span.map(super::of).serialize(out)
                }

                /// # Errors
                /// It is no whole number and not null, or the format's own.
                pub fn deserialize<'a, D: Deserializer<'a>>(
                    from: D,
                ) -> Result<Option<Duration>, D::Error> {
                    Ok(Option::<u64>::deserialize(from)?.map(Duration::$from))
                }
            }
        }
    };
}

unit!(
    /// Microseconds.
    micros,
    from_micros,
    |span| span.as_micros()
);
unit!(
    /// Milliseconds.
    millis,
    from_millis,
    |span| span.as_millis()
);
unit!(
    /// Seconds.
    seconds,
    from_secs,
    |span| u128::from(span.as_secs())
);

/// The units of a duration as a person writes one, the longest first.
const UNITS: [(char, u64); 4] = [('d', 86_400), ('h', 3600), ('m', 60), ('s', 1)];

/// The duration a person wrote, each number with its unit: `90s`, `15m`,
/// `1h30m`, `7d`. A number without one is refused: it would be minutes to
/// one reader and seconds to another.
///
/// # Errors
/// It is no such text, or no time, or more than 64 bits of seconds hold.
pub fn parse(text: &str) -> Result<Duration, String> {
    let refused = || format!("`{text}` is no duration; write e.g. 90s, 15m, 1h30m or 7d");
    let mut total = 0_u64;
    let mut rest = text.trim();
    while !rest.is_empty() {
        let digits = rest
            .find(|character: char| !character.is_ascii_digit())
            .ok_or_else(refused)?;
        let (number, tail) = rest.split_at_checked(digits).ok_or_else(refused)?;
        let mut tail = tail.chars();
        let unit = tail.next().ok_or_else(refused)?;
        let (_, seconds) = UNITS
            .into_iter()
            .find(|(known, _)| *known == unit)
            .ok_or_else(refused)?;
        total = number
            .parse::<u64>()
            .ok()
            .and_then(|number| number.checked_mul(seconds))
            .and_then(|span| total.checked_add(span))
            .ok_or_else(refused)?;
        rest = tail.as_str();
    }
    if total == 0 {
        return Err(refused());
    }
    Ok(Duration::from_secs(total))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde::{Deserialize, Serialize};

    #[test]
    fn a_duration_is_read_with_its_units_and_never_without() {
        for (text, seconds) in [
            ("90s", 90),
            ("15m", 900),
            ("1h30m", 5400),
            (" 7d ", 604_800),
        ] {
            assert_eq!(super::parse(text), Ok(Duration::from_secs(seconds)));
        }
        for text in [
            "",
            "20",
            "m",
            "10x",
            "0s",
            "5m3",
            "-5s",
            "18446744073709551615m",
            "99999999999999999999s",
            "18446744073709551615s1s",
            "5\u{447}",
        ] {
            assert!(super::parse(text).is_err(), "{text}");
        }
    }

    #[derive(Debug, Deserialize, PartialEq, Serialize)]
    struct Record {
        #[serde(rename = "low_us", with = "super::micros")]
        low: Duration,
        #[serde(rename = "pause_ms", with = "super::millis")]
        pause: Duration,
        #[serde(rename = "lease_s", with = "super::seconds")]
        lease: Duration,
        #[serde(rename = "spread_us", with = "super::micros::absent")]
        spread: Option<Duration>,
    }

    #[test]
    fn a_span_is_its_unit_s_number_in_a_record_and_a_duration_inside() {
        let record = Record {
            low: Duration::from_micros(5),
            pause: Duration::from_micros(7_999),
            lease: Duration::from_millis(9_500),
            spread: None,
        };
        let text = r#"{"low_us":5,"pause_ms":7,"lease_s":9,"spread_us":null}"#;
        assert_eq!(serde_json::to_string(&record).unwrap(), text);
        assert_eq!(
            serde_json::from_str::<Record>(text).unwrap(),
            Record {
                low: Duration::from_micros(5),
                pause: Duration::from_millis(7),
                lease: Duration::from_secs(9),
                spread: None,
            }
        );
        assert!(serde_json::from_str::<Record>(&text.replace(":5,", ":-5,")).is_err());
        assert_eq!(super::micros::of(Duration::MAX), u64::MAX);
    }
}
