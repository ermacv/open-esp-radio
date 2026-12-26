use super::*;

/// What is read of `octets` in pieces of `size`, none of which is a frame.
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
            Beside::Text(text) | Beside::Reset(text) | Beside::Reopened(text) => text,
        })
        .collect()
}

#[test]
fn text_is_read_in_its_order_whatever_the_pieces() {
    let stream = b"ESP-ROM:abc\r\nok\r\n\0ok\n\nand on";
    for size in [1, 2, 7, stream.len()] {
        assert_eq!(read(stream, size), ["ESP-ROM:abc", "ok", "ok", "and on"]);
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
