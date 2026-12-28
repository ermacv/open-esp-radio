//! The diagnostics of a program that runs for long, read within a bound.

use std::io::{BufRead, BufReader, Read};

pub struct Stderr {
    pub text: String,
    pub error: Option<String>,
}

/// Retain observer diagnostics within a declared bound. Overflow/read errors
/// keep the captured prefix and explicitly invalidate the observation.
pub fn read_stderr(reader: impl Read, mut line: impl FnMut(&str)) -> Stderr {
    const LIMIT: usize = 128 * 1024;
    let mut reader = BufReader::new(reader.take(LIMIT as u64 + 1));
    let mut bytes = Vec::new();
    let mut error = None;
    loop {
        let start = bytes.len();
        match reader.read_until(b'\n', &mut bytes) {
            Ok(0) => break,
            Ok(_) => line(&String::from_utf8_lossy(&bytes[start..])),
            Err(_) => {
                error = Some("cannot read its stderr".to_owned());
                break;
            }
        }
    }
    if bytes.len() > LIMIT {
        error = Some("its stderr exceeded 131072-byte bound; captured prefix retained".to_owned());
    }
    let text = match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(bytes) => {
            error = Some("its stderr is not UTF-8; replacement characters recorded".to_owned());
            String::from_utf8_lossy(bytes.as_bytes()).into_owned()
        }
    };
    Stderr { text, error }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streaming_diagnostics_retain_lines_and_make_overflow_explicit() {
        let text = b"listening on bridge\nRTNETLINK answers: No such file or directory\n";
        let mut lines = Vec::new();
        let stderr = read_stderr(text.as_slice(), |line| lines.push(line.to_owned()));
        assert_eq!(lines.len(), 2);
        assert_eq!(stderr.text.as_bytes(), text);
        assert!(stderr.error.is_none());
        let oversized = vec![b'x'; 131074];
        let stderr = read_stderr(oversized.as_slice(), |_| {});
        assert_eq!(stderr.text.len(), 131073);
        assert!(stderr.error.expect("overflow").contains("prefix retained"));
    }
}
