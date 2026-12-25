//! Lines as a program makes them and as the host shows them, by a table that names what the
//! octets are.

use std::string::{String, ToString};

use oer_protocols_host_link_wire::{Arrival, Level, Sent, Speaker, Speaking, Stage, Table, Text};

use super::*;

const NAME: Table = Table(0x5e01_a9c3);

fn text(number: u32) -> Text {
    Text::new(number).expect("a text's number")
}

const fn description<'a>(format: &'a str, kinds: &'a [ValueKind]) -> Entry<'a> {
    Entry::Line(Description {
        level: Level::Info,
        file: "protocols/host-link/line/src/tests.rs",
        line: 1,
        format,
        kinds,
    })
}

/// The line that `values` make of `format`, as the host shows it.
fn shown(format: &str, kinds: &[ValueKind], values: impl LineValues) -> Result<String, Unreadable> {
    let line = Line::new(text(1), values);
    show(format, kinds, line.values())
}

fn show(format: &str, kinds: &[ValueKind], values: &[u8]) -> Result<String, Unreadable> {
    let entries = [
        (text(1), description(format, kinds)),
        (text(2), Entry::Word("kept")),
        (text(300), Entry::Word("Failed")),
        (text(20_000), Entry::Word("Late")),
    ];
    let texts = Texts {
        name: NAME,
        entries: &entries,
    };
    texts.show(text(1), values).map(|shown| shown.to_string())
}

#[test]
fn each_value_takes_its_octets_and_is_shown_as_it_was_given() {
    use ValueKind::*;
    let line = Line::new(
        text(9),
        (&6_u8, (&0x1234_u16, (&super::Hex(0xab), (&true, ())))),
    );
    assert_eq!(line.text(), text(9));
    assert_eq!(line.values(), [6, 0x34, 0x12, 0xab, 0, 0, 0, 1]);
    let sums = |line: Result<String, _>| line.expect("a line that is shown");
    assert_eq!(
        sums(shown(
            "{} {} {} {}",
            &[U8, U16, U32, U64],
            (&u8::MAX, (&u16::MAX, (&u32::MAX, (&u64::MAX, ()))))
        )),
        "255 65535 4294967295 18446744073709551615"
    );
    assert_eq!(
        sums(shown(
            "{} {} {}",
            &[I8, I16, I32],
            (&i8::MIN, (&i16::MIN, (&i32::MIN, ())))
        )),
        "-128 -32768 -2147483648"
    );
    assert_eq!(
        sums(shown(
            "ip {}/{} up={} at {}, {}",
            &[Ipv4, U8, Flag, Hex, U64],
            (
                &super::Ipv4([10, 0, 0, 2]),
                (&24_u8, (&false, (&super::Hex(0x4ff), (&7_usize, ()))))
            )
        )),
        "ip 10.0.0.2/24 up=false at 0x4ff, 7"
    );
    assert_eq!(
        sums(shown("console {}", &[Text], (&text(2), ()))),
        "console kept"
    );
    assert_eq!(sums(shown("nothing", &[], ())), "nothing");
}

#[derive(Clone, Copy)]
enum Late {
    Failed { code: u32, at: u32 },
    Deep(u8),
}

impl DiagnosticPath for Late {
    fn push_path(&self, path: &mut DiagPath) {
        match *self {
            Self::Failed { code, at } => {
                path.name(text(300));
                path.name(text(20_000));
                path.word(code);
                path.word(at);
            }
            Self::Deep(names) => {
                for _ in 0..names {
                    path.name(text(20_000));
                }
                for word in 0..4 {
                    path.word(word);
                }
            }
        }
    }
}

#[test]
fn an_error_s_path_ends_its_line_and_says_when_something_did_not_fit() {
    const P: ValueKind = ValueKind::Path;
    let error = Late::Failed { code: 7, at: 300 };
    assert_eq!(
        shown("join {}", &[P], (&error, ())).as_deref(),
        Ok("join Failed(Late) numbers=7,300")
    );
    let deep = |names: usize| "Late(".repeat(names - 1) + "Late" + &")".repeat(names - 1);
    // The most that a path keeps, alone on its line, and one name more.
    assert_eq!(
        shown("{}", &[P], (&Late::Deep(6), ())),
        Ok(deep(6) + " numbers=0,1,2,3")
    );
    assert_eq!(
        shown("{}", &[P], (&Late::Deep(7), ())),
        Ok(deep(6) + " numbers=0,1,2,3 line-truncated")
    );
    // Behind other values it takes what is left: here 11 octets, its own first among them, and
    // so three names and no number; then its first alone.
    type Two<R> = (&'static u64, (&'static u64, R));
    fn wide<R>(rest: R) -> Two<Two<R>> {
        (&1, (&2, (&3, (&4, rest))))
    }
    let u64s = [ValueKind::U64; 4];
    assert_eq!(
        shown(
            "{}{}{}{}{}",
            &[&u64s[..], &[P]].concat(),
            wide((&Late::Deep(6), ()))
        ),
        Ok("1234".to_string() + &deep(3) + " line-truncated")
    );
    let kinds = [&u64s[..], &[ValueKind::U64, ValueKind::U16, P]].concat();
    let line = Line::new(text(1), wide((&5_u64, (&6_u16, (&Late::Deep(6), ())))));
    assert_eq!(line.values().len(), VALUES);
    assert_eq!(
        show("{}{}{}{}{}{}{}", &kinds, line.values()).as_deref(),
        Ok("123456 line-truncated")
    );
}

/// What a record of the last start said is text on the wire, and shown so that it cannot move
/// the reader's cursor.
#[test]
fn octets_of_text_are_shown_escaped() {
    assert_eq!(
        show("why: {}", &[ValueKind::Octets], b"\x06no\x1bway").as_deref(),
        Ok("why: no\\x1bway")
    );
}

/// The octets of a line that is not the description's are refused whole: nothing of it is shown.
#[test]
fn a_line_that_its_description_does_not_fit_is_refused() {
    use ValueKind::*;
    let values = Err(Unreadable::Values);
    assert_eq!(show("{}", &[U16], &[1]), values);
    assert_eq!(show("{}", &[U16], &[1, 2, 3]), values);
    assert_eq!(show("{}", &[Flag], &[2]), values);
    assert_eq!(show("{}", &[Octets], &[3, b'a']), values);
    assert_eq!(show("{}", &[Path], &[1]), values);
    assert_eq!(show("{}", &[Text], &[0]), values);
    // A number that the table does not have, and one that is a line's.
    assert_eq!(show("{}", &[Text], &[3]), Err(Unreadable::Text(text(3))));
    assert_eq!(show("{}", &[Text], &[1]), Err(Unreadable::Text(text(1))));
    for format in ["", "{} {}", "{:?}", "{"] {
        assert_eq!(
            show(format, &[U8], &[1]),
            Err(Unreadable::Format),
            "{format}"
        );
    }
    let entries = [(text(2), Entry::Word("kept"))];
    let texts = Texts {
        name: NAME,
        entries: &entries,
    };
    assert_eq!(
        texts.show(text(2), &[]).err(),
        Some(Unreadable::Text(text(2)))
    );
    assert_eq!(
        texts.show(text(9), &[]).err(),
        Some(Unreadable::Text(text(9)))
    );
}

/// A line of an image is shown by the table of its name alone, and by none if that one is not
/// at hand, however alike another is.
#[test]
fn a_table_of_another_name_is_never_taken() {
    const OTHER: Table = Table(0x5e01_a9c4);
    let bootstrap = [(text(1), Entry::Word("of the bootstrap"))];
    let program = [(text(1), Entry::Word("of the program"))];
    let held = [
        Texts {
            name: NAME,
            entries: &bootstrap,
        },
        Texts {
            name: Table(2),
            entries: &program,
        },
    ];
    let word = |speaking: &Speaking| texts_of(&held, speaking).map(|texts| texts.word(text(1)));
    let mut speaking = Speaking::Unknown;
    assert_eq!(word(&speaking), Err(NoTexts::Unsaid));
    let mut say = |speaker, table| {
        let stage = Stage { speaker, table };
        speaking.take(Arrival::Next, &Sent::Stage(stage));
        (word(&speaking), stage)
    };
    assert_eq!(say(Speaker::Bootstrap, NAME).0, Ok(Ok("of the bootstrap")));
    assert_eq!(say(Speaker::Program, Table(2)).0, Ok(Ok("of the program")));
    let (none, stage) = say(Speaker::Program, OTHER);
    assert_eq!(none, Err(NoTexts::NotHeld(stage)));
}
