//! A span of time in a record: a number in the unit its field's name says
//! (`interval_ms`), a [`Duration`](std::time::Duration) one step inside. A field takes the module
//! of its unit: `#[serde(rename = "interval_ms", with = "spans::millis")]`.
//! A span finer than the unit loses the rest.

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

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde::{Deserialize, Serialize};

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
