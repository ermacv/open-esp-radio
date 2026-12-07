//! The one text protocol of the stand's reference peers (`tools/lab/peers/*`) on
//! their USB Serial/JTAG console: `@READY protocol=N key=value...`, `@OK
//! <command>`, `@ERR <command> <reason>` and `@<REPORT> fields...` lines,
//! and the hex encoding of their byte fields.
#![forbid(unsafe_code)]

/// One line of the peer protocol.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Line {
    /// `@READY protocol=N ...`: the peer is ready, speaking protocol `N`;
    /// its other `key=value` fields describe the image.
    Ready { protocol: u32, report: Report },
    /// `@OK <command>`.
    Ok { command: String },
    /// `@ERR <command> <reason...>`.
    Err { command: String, reason: String },
    /// Any other `@<NAME> fields...` line.
    Report(Report),
}

/// A report line: its name and its space-separated fields.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Report {
    pub name: String,
    pub fields: Vec<String>,
}

impl Report {
    /// The `index`th field.
    pub fn positional(&self, index: usize) -> Option<&str> {
        self.fields.get(index).map(String::as_str)
    }

    /// The value of the first `key=value` field.
    pub fn field(&self, key: &str) -> Option<&str> {
        self.fields
            .iter()
            .find_map(|field| field.strip_prefix(key)?.strip_prefix('='))
    }

    /// The value of `key=value`, parsed.
    pub fn parsed<T: std::str::FromStr>(&self, key: &str) -> Option<T> {
        self.field(key)?.parse().ok()
    }

    /// The `0`/`1` flag `key=value`.
    pub fn flag(&self, key: &str) -> Option<bool> {
        match self.field(key)? {
            "0" => Some(false),
            "1" => Some(true),
            _ => None,
        }
    }
}

/// Parse one console line; a line without the `@` prefix is no protocol
/// line, and neither is a known answer missing its command.
pub fn parse(line: &str) -> Option<Line> {
    let line = line.trim_end_matches(['\r', '\n']).strip_prefix('@')?;
    let mut words = line.split(' ');
    let name = words.next().filter(|name| !name.is_empty())?;
    let fields: Vec<String> = words.map(str::to_owned).collect();
    match name {
        "OK" => Some(Line::Ok {
            command: fields.first()?.clone(),
        }),
        "ERR" => Some(Line::Err {
            command: fields.first()?.clone(),
            reason: fields.get(1..)?.join(" "),
        }),
        _ => {
            let report = Report {
                name: name.to_owned(),
                fields,
            };
            match name {
                "READY" => Some(Line::Ready {
                    protocol: report.parsed("protocol")?,
                    report,
                }),
                _ => Some(Line::Report(report)),
            }
        }
    }
}

/// Bytes from lowercase or uppercase hex digits, two per byte.
pub fn hex(text: &str) -> Option<Vec<u8>> {
    hex::decode(text).ok()
}

/// Lowercase hex digits of `bytes`, as the peers read them.
pub fn to_hex(bytes: &[u8]) -> String {
    hex::encode(bytes)
}

/// Bytes 12..507 of the vendor's stored calibration blob, as a peer's
/// `CAL` prints them: the library's calibration state and its sum.
pub const CALIBRATION_BYTES: usize = 496;

/// A peer's `@CAL` line: the calibration the vendor's registration stored,
/// or why there is none. Only `Stored` carries data.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Calibration {
    /// `state=stored version=<v> data=<hex>`: the blob's bytes 12..507.
    Stored { version: u32, data: Vec<u8> },
    /// `state=absent error=<code>`: no stored blob; the vendor's error code.
    Absent { error: u32 },
    /// `state=length length=<n> expected=<n>`: a blob of another size.
    Length { length: u32, expected: u32 },
    /// `state=version stored=<v> expected=<v>`: a blob of another version.
    Version { stored: u32, expected: u32 },
}

/// The calibration a `@CAL` report names; none for another report, an
/// unknown state, a missing or malformed field, or data that is not
/// exactly [`CALIBRATION_BYTES`] bytes.
pub fn calibration(report: &Report) -> Option<Calibration> {
    if report.name != "CAL" {
        return None;
    }
    match report.field("state")? {
        "stored" => {
            let data = hex(report.field("data")?)?;
            (data.len() == CALIBRATION_BYTES).then_some(Calibration::Stored {
                version: report.parsed("version")?,
                data,
            })
        }
        "absent" => Some(Calibration::Absent {
            error: code(report.field("error")?)?,
        }),
        "length" => Some(Calibration::Length {
            length: report.parsed("length")?,
            expected: report.parsed("expected")?,
        }),
        "version" => Some(Calibration::Version {
            stored: report.parsed("stored")?,
            expected: report.parsed("expected")?,
        }),
        _ => None,
    }
}

/// A `0x`-prefixed hexadecimal code, as the peers print `esp_err_t`.
fn code(text: &str) -> Option<u32> {
    u32::from_str_radix(text.strip_prefix("0x")?, 16).ok()
}

#[cfg(test)]
mod library_tests {
    use super::*;
    #[test]
    fn peer_byte_fields_keep_their_hex_contract() {
        assert_eq!(to_hex(&[0, 15, 127, 255]), "000f7fff");
        assert_eq!(hex("000F7fFf"), Some(vec![0, 15, 127, 255]));
        assert_eq!(hex(""), Some(vec![]));
        for malformed in ["0", "0g", "é", "ab cd"] {
            assert_eq!(hex(malformed), None);
        }
    }
    fn report(line: &str) -> Report {
        match parse(line) {
            Some(Line::Report(report)) => report,
            other => panic!("not a report: {other:?}"),
        }
    }

    #[test]
    fn a_stored_calibration_is_its_version_and_its_bytes() {
        let data: Vec<u8> = (0..=u8::MAX).cycle().take(CALIBRATION_BYTES).collect();
        let line = format!("@CAL state=stored version=1040 data={}\n", to_hex(&data));
        assert_eq!(
            calibration(&report(&line)),
            Some(Calibration::Stored {
                version: 1040,
                data
            })
        );
    }

    #[test]
    fn a_missing_short_or_other_version_blob_is_its_own_answer() {
        assert_eq!(
            calibration(&report("@CAL state=absent error=0x1102")),
            Some(Calibration::Absent { error: 0x1102 })
        );
        assert_eq!(
            calibration(&report("@CAL state=length length=1900 expected=1904")),
            Some(Calibration::Length {
                length: 1900,
                expected: 1904
            })
        );
        assert_eq!(
            calibration(&report("@CAL state=version stored=1039 expected=1040")),
            Some(Calibration::Version {
                stored: 1039,
                expected: 1040
            })
        );
    }

    #[test]
    fn a_malformed_calibration_line_is_none() {
        let short = to_hex(&[0; CALIBRATION_BYTES - 1]);
        let long = to_hex(&[0; CALIBRATION_BYTES + 1]);
        for line in [
            format!("@CAL state=stored version=1 data={short}"),
            format!("@CAL state=stored version=1 data={long}"),
            format!("@CAL state=stored data={}", to_hex(&[0; CALIBRATION_BYTES])),
            "@CAL state=stored version=1 data=zz".to_owned(),
            "@CAL state=absent error=1102".to_owned(),
            "@CAL state=absent".to_owned(),
            "@CAL state=length length=1900".to_owned(),
            "@CAL state=version stored=x expected=1".to_owned(),
            "@CAL state=other error=0x1".to_owned(),
            "@CAL".to_owned(),
            "@REGS state=absent error=0x1".to_owned(),
        ] {
            assert_eq!(calibration(&report(&line)), None, "{line}");
        }
    }
}
