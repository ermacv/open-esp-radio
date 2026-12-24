//! A moment of the wall clock in a record: a number since the Unix epoch in
//! the unit its field's name says (`granted_unix`, `settled_unix_ms`), a
//! [`SystemTime`] one step inside. A field takes the module of its unit:
//! `#[serde(rename = "granted_unix", with = "moments::seconds")]`. The part
//! finer than the unit is lost.
//!
//! No record names a moment before the epoch: the service ends where its
//! clock does (`oer_lab_service::run`).

/// The module of one unit.
macro_rules! unit {
    ($(#[$doc:meta])* $unit:ident, $spans:ident, $from:ident) => {
        $(#[$doc])*
        pub mod $unit {
            use std::time::{Duration, SystemTime, UNIX_EPOCH};

            use serde::{Deserialize, Deserializer, Serializer, de::Error as _};

            /// `moment` as the record's number; 0 for one before the epoch.
            pub fn of(moment: SystemTime) -> u64 {
                moment
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, crate::spans::$spans::of)
            }

            /// The moment of the record's number `count`; none where the
            /// host's clock cannot name it.
            pub fn at(count: u64) -> Option<SystemTime> {
                UNIX_EPOCH.checked_add(Duration::$from(count))
            }

            /// # Errors
            /// The format's own.
            pub fn serialize<S: Serializer>(moment: &SystemTime, out: S) -> Result<S::Ok, S::Error> {
                out.serialize_u64(of(*moment))
            }

            /// # Errors
            /// It is no whole number or no moment, or the format's own.
            pub fn deserialize<'a, D: Deserializer<'a>>(from: D) -> Result<SystemTime, D::Error> {
                at(u64::deserialize(from)?).ok_or_else(|| D::Error::custom("no such moment"))
            }
        }
    };
}

unit!(
    /// Seconds since the epoch.
    seconds,
    seconds,
    from_secs
);
unit!(
    /// Milliseconds since the epoch.
    millis,
    millis,
    from_millis
);

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    #[test]
    fn a_moment_is_its_unit_s_number_in_a_record() {
        #[derive(Debug, PartialEq, serde::Deserialize, serde::Serialize)]
        struct Record {
            #[serde(rename = "granted_unix", with = "super::seconds")]
            granted: SystemTime,
            #[serde(rename = "settled_unix_ms", with = "super::millis")]
            settled: SystemTime,
        }
        let moment = UNIX_EPOCH + Duration::from_micros(1_999_999);
        let text = r#"{"granted_unix":1,"settled_unix_ms":1999}"#;
        let record = Record {
            granted: moment,
            settled: moment,
        };
        assert_eq!(serde_json::to_string(&record).unwrap(), text);
        assert_eq!(
            serde_json::from_str::<Record>(text).unwrap(),
            Record {
                granted: UNIX_EPOCH + Duration::from_secs(1),
                settled: UNIX_EPOCH + Duration::from_millis(1999),
            }
        );
        let beyond = text.replace(":1,", ":18446744073709551615,");
        assert!(serde_json::from_str::<Record>(&beyond).is_err());
        assert_eq!(super::seconds::of(UNIX_EPOCH - Duration::from_secs(9)), 0);
    }
}
