use oer_protocols_host_link_line::{Description, Entry, Texts};
use oer_protocols_host_link_wire::{
    Head, Lane, Level, Log, PLACE, Sent, Stage, Stamp, Table, Text, Turn, write_sent,
};

use super::*;

/// The frame `number` of a start, of whose image the first is.
fn frame(number: u16) -> Vec<u8> {
    let sent = match number {
        0 => Sent::Stage(Stage::Program {
            turn: Turn::First,
            table: Table(9),
            bootstrap: None,
        }),
        _ => Sent::Log(Log {
            lane: Lane(0),
            at: Stamp(1),
            text: Text::placed(1),
            values: &[],
        }),
    };
    let mut place = [0; PLACE];
    let head = Head { start: 1, number };
    write_sent(&mut place, head, &sent).unwrap().to_vec()
}

/// What a replay shows of `bytes`, and whether it is whole.
fn replayed(bytes: &[u8]) -> (String, bool) {
    let line = Entry::Line(Description {
        level: Level::Info,
        file: "src/main.rs",
        line: 1,
        format: "OER-RESULT: pass example",
    });
    let entries = [(Text::placed(1), line)];
    let held = Held {
        texts: &[Texts {
            name: Table(9),
            entries: &entries,
        }],
        looked: "a/texts.json",
        functions: &[],
    };
    let mut output = Vec::new();
    let whole = show(&mut std::io::Cursor::new(bytes), &held, &mut output).is_ok();
    (String::from_utf8(output).unwrap(), whole)
}

/// A loss is told with all that came, and is the replay's end too: a verdict behind it hides
/// nothing.
#[test]
fn a_verdict_does_not_hide_that_something_before_it_is_lost() {
    const SHOWN: &str = "    0.000001 start    info  OER-RESULT: pass example\n";
    let reset = b"rst:0x1 (POWERON),boot:0x7f\r\n".to_vec();
    let whole = [reset.clone(), frame(0), frame(1), frame(2)].concat();
    let (text, is_whole) = replayed(&whole);
    assert!(is_whole);
    assert_eq!(text, format!("rst:0x1 (POWERON),boot:0x7f\n{SHOWN}{SHOWN}"));
    let (text, is_whole) = replayed(&[reset, frame(0), frame(2)].concat());
    assert!(!is_whole && text.ends_with(SHOWN), "{text}");
}

/// The octets of a kept console come in no particular pieces, and its end may cut a line short.
#[test]
fn a_kept_console_is_shown_to_its_last_octet() {
    let (text, is_whole) = replayed(b"ESP-ROM:abc\r\nentry 0x4ff");
    assert!(is_whole);
    assert_eq!(text, "ESP-ROM:abc\nentry 0x4ff\n");
}
