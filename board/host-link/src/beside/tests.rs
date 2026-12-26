use oer_portable_records_diagnostics::{Console, Note, name};

use super::*;

/// The record number `sequence` of a refused start.
fn record(sequence: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    Console::starting_at(
        |chunk: &[u8]| {
            bytes.extend_from_slice(chunk);
            Ok::<_, ()>(())
        },
        sequence,
    )
    .note(&Note::fatal_fail(0, name!("refused")))
    .unwrap();
    bytes
}

const REFUSED: &str = "OPEN_RADIO_HIL runtime=FAIL boot=previous hart=0 reason=refused";

/// What is read of `octets` in pieces of `size`, none of which is a frame; flaws under a mark.
fn read(octets: &[u8], size: usize) -> Vec<String> {
    let mut lines = Lines::default();
    let mut out = Vec::new();
    for octets in octets.chunks(size) {
        for part in octets.split_inclusive(|octet| *octet == 0) {
            let text = part.strip_suffix(&[0]);
            lines.feed(text.unwrap_or(part), &mut out);
            if text.is_some() {
                lines.zero(false, &mut out);
            }
        }
        lines.settle(&mut out);
    }
    lines.end(&mut out);
    out.into_iter()
        .map(|line| match line {
            Beside::Text(text)
            | Beside::Reset(text)
            | Beside::Reopened(text)
            | Beside::Record(text) => text,
            Beside::Flaw(text) => format!("FLAW {text}"),
        })
        .collect()
}

#[test]
fn text_and_records_are_read_in_their_order_whatever_the_pieces() {
    let stream = [
        &b"ESP-ROM:abc\r\nok\r\n"[..],
        &record(0),
        b"\0ok\n\n",
        &record(1),
    ]
    .concat();
    for size in [1, 2, 7, stream.len()] {
        assert_eq!(
            read(&stream, size),
            ["ESP-ROM:abc", "ok", REFUSED, "ok", REFUSED],
            "{size}"
        );
    }
}

/// Octets of a torn frame have letters and ends of lines among them, and are no text; a whole
/// line of the ROM behind them is.
#[test]
fn what_stands_behind_a_torn_frame_is_shown_and_its_octets_are_not() {
    let stream =
        b"\0\x03\x17abc\nab\nwaiting for download\r\n\x01what is this\n\0rst:0x3 (SW),boot:0x7f\n";
    for size in [1, stream.len()] {
        assert_eq!(
            read(stream, size),
            ["waiting for download", "rst:0x3 (SW),boot:0x7f"]
        );
    }
}

#[test]
fn a_lost_and_a_garbled_record_are_told_with_what_came() {
    let said = read(&[record(4), record(6)].concat(), 5);
    assert_eq!(said.len(), 3, "{said:?}");
    assert!(said[1].starts_with("FLAW a loss"), "{said:?}");
    assert_eq!([&said[0], &said[2]], [REFUSED; 2]);
    let said = read(b"\r\nOER-DIAG:01 garbage\r\n", 5);
    assert!(said[0].starts_with("FLAW") && said[0].ends_with("OER-DIAG:01 garbage"));
    // A record that the stream's end cuts is one too.
    let whole = record(0);
    for cut in 2 + MARKER.len()..whole.len() - 2 {
        let said = read(&whole[..cut], 64);
        assert!(said[0].starts_with("FLAW"), "{cut} {said:?}");
    }
}

/// The records are numbered anew behind a reset, and from the first that is heard behind a
/// console that was opened again.
#[test]
fn a_reset_begins_the_numbers_and_an_opened_console_takes_them_as_they_come() {
    let reset = b"rst:0x0 boot:0x0\r\n".to_vec();
    let flaws = |stream: &[Vec<u8>]| {
        let said = read(&stream.concat(), 9);
        said.iter().filter(|line| line.starts_with("FLAW")).count()
    };
    assert_eq!(flaws(&[record(0), record(0)]), 1);
    assert_eq!(flaws(&[record(0), reset.clone(), record(0)]), 0);
    assert_eq!(flaws(&[record(0), reset, record(1)]), 1);
    let again = REOPENED.to_vec();
    assert_eq!(flaws(&[record(0), again.clone(), record(7), record(8)]), 0);
    assert_eq!(flaws(&[record(0), again, record(7), record(9)]), 1);
}

/// A console that is opened in the middle of a frame begins with the rest of it, which the link's
/// end of line follows. That is no text, whether the console was opened once or again.
#[test]
fn the_rest_of_a_frame_at_a_console_s_opening_is_not_shown() {
    let rest = b"r\xf4\xa1\xde\x83\xb7:OJ;\xf9\r\nESP-ROM:abc\r\n";
    assert_eq!(read(rest, 5), ["ESP-ROM:abc"]);
    let again = [REOPENED, rest].concat();
    let said = read(&again, 5);
    assert_eq!(said[1..], ["ESP-ROM:abc"], "{said:?}");
    // Text that begins there is shown, and an octet of it that came wrong later on too.
    let text = "ведёт\n".as_bytes();
    assert_eq!(
        read(&[text, b"b\xffd\n"].concat(), 5),
        ["ведёт", "b\u{fffd}d"]
    );
}
