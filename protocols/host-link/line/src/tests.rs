//! Lines as a program makes them and as the host shows them, by a table that names what the
//! octets are.

use core::fmt::Write;
use std::string::{String, ToString};
use std::vec::Vec;

use oer_protocols_host_link_wire::{Image, Level, Speaker, Speaking, Table, Text};

use super::*;

const NAME: Table = Table(0x5e01_a9c3);

fn text(number: u32) -> Text {
    Text::new(number).expect("a text's number")
}

const fn description(format: &str) -> Entry<'_> {
    Entry::Line(Description {
        level: Level::Info,
        file: "protocols/host-link/line/src/tests.rs",
        line: 1,
        format,
    })
}

/// The line that `values` make of `format`, as the host shows it.
fn shown(format: &str, values: impl LineValues) -> Result<String, Unreadable> {
    show(format, Line::new(text(1), values).values())
}

fn show(format: &str, octets: &[u8]) -> Result<String, Unreadable> {
    let entries = [
        (text(1), description(format)),
        (text(2), Entry::Word("kept")),
        (text(300), Entry::Word("Failed")),
        (text(20_000), Entry::Word("Late")),
    ];
    let texts = Texts {
        name: NAME,
        entries: &entries,
    };
    texts.show(text(1), octets).map(|shown| shown.to_string())
}

fn bare(octets: &[u8]) -> Result<String, Unreadable> {
    Bare::new(octets).map(|bare| bare.to_string())
}

#[test]
fn each_value_takes_its_octets_and_is_shown_as_it_was_given() {
    let line = Line::new(text(9), (&6_u8, (&0x1234_u16, (&Hex(0xab), (&true, ())))));
    assert_eq!(line.text(), text(9));
    // Four kinds and their end take three octets.
    assert_eq!(
        line.values(),
        [0x21, 0x89, 0, 6, 0x34, 0x12, 0xab, 0, 0, 0, 1]
    );
    assert_eq!(
        shown(
            "{} {} {} {}",
            (&u8::MAX, (&u16::MAX, (&u32::MAX, (&u64::MAX, ()))))
        )
        .as_deref(),
        Ok("255 65535 4294967295 18446744073709551615")
    );
    assert_eq!(
        shown("{} {} {}", (&i8::MIN, (&i16::MIN, (&i32::MIN, ())))).as_deref(),
        Ok("-128 -32768 -2147483648")
    );
    let address = (&Ipv4([10, 0, 0, 2]), (&24_u8, (&false, (&Hex(0x4ff), ()))));
    assert_eq!(
        shown("ip {}/{} up={} at {}", address).as_deref(),
        Ok("ip 10.0.0.2/24 up=false at 0x4ff")
    );
    assert_eq!(
        shown("console {}", (&text(2), ())).as_deref(),
        Ok("console kept")
    );
    assert_eq!(shown("nothing", ()).as_deref(), Ok("nothing"));
}

/// The kinds end by themselves: a half octet a value and an empty one, filled to an octet.
#[test]
fn the_kinds_take_an_octet_for_one_value_and_five_for_eight() {
    let kinds = |values: usize| crate::value::kinds_octets(values);
    assert_eq!([0, 1, 2, 3, 7, 8].map(kinds), [0, 1, 2, 2, 4, 5]);
    assert_eq!(Line::new(text(1), ()).values(), []);
    assert_eq!(Line::new(text(1), (&6_u8, ())).values(), [0x01, 6]);
    let two = Line::new(text(1), (&6_u8, (&7_u8, ())));
    assert_eq!(two.values(), [0x11, 0, 6, 7]);
}

/// Without a table a line is still its values, each as what it is.
#[test]
fn a_line_without_its_table_is_its_values() {
    let error = Late::Failed { code: 7, at: 300 };
    let line = Line::new(
        text(1),
        (&Ipv4([10, 0, 0, 2]), (&-5_i8, (&text(412), (&error, ())))),
    );
    assert_eq!(
        bare(line.values()).as_deref(),
        Ok("10.0.0.2 -5 text 412 text 300(text 20000) numbers=7,300")
    );
    assert_eq!(bare(&[]).as_deref(), Ok(""));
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
    let error = Late::Failed { code: 7, at: 300 };
    assert_eq!(
        shown("join {}", (&error, ())).as_deref(),
        Ok("join Failed(Late) numbers=7,300")
    );
    let deep = |names: usize| "Late(".repeat(names - 1) + "Late" + &")".repeat(names - 1);
    // The most that a path keeps, alone on its line, and one name more.
    assert_eq!(
        shown("{}", (&Late::Deep(6), ())),
        Ok(deep(6) + " numbers=0,1,2,3")
    );
    assert_eq!(
        shown("{}", (&Late::Deep(7), ())),
        Ok(deep(6) + " numbers=0,1,2,3 line-truncated")
    );
    // Behind other values it takes what is left: here eight octets, its own first among them, and
    // so two names and no number; then its first alone.
    type Two<R> = (&'static u64, (&'static u64, R));
    fn wide<R>(rest: R) -> Two<Two<R>> {
        (&1, (&2, (&3, (&4, rest))))
    }
    assert_eq!(
        shown("{}{}{}{}{}", wide((&Late::Deep(6), ()))),
        Ok("1234".to_string() + &deep(2) + " line-truncated")
    );
    let line = Line::new(text(1), wide((&5_u32, (&6_u16, (&Late::Deep(6), ())))));
    assert_eq!(line.values().len(), VALUES);
    assert_eq!(
        show("{}{}{}{}{}{}{}", line.values()).as_deref(),
        Ok("123456 line-truncated")
    );
}

/// What a record of the last start said is text on the wire, and shown so that it cannot move
/// the reader's cursor.
#[test]
fn octets_of_text_are_shown_escaped() {
    assert_eq!(
        show("why: {}", b"\x0d\x06no\x1bway").as_deref(),
        Ok("why: no\\x1bway")
    );
}

/// Octets that are not the kinds and the values that they say are refused whole, by a table and
/// without one: nothing of the line is shown.
#[test]
fn octets_that_are_no_values_are_refused() {
    for octets in [
        // A `u16` that is short, one that is long, a flag that is none, a text and a path that
        // end too soon, a text's number that is zero.
        &[0x02, 1][..],
        &[0x02, 1, 2, 3],
        &[0x08, 2],
        &[0x0d, 3, b'a'],
        &[0x0c, 1],
        &[0x0b, 0],
        // Kinds without an end, a kind that is none, and one behind the end.
        &[0x11],
        &[0x0e, 1],
        &[0x10, 1],
    ] {
        assert_eq!(show("{}", octets), Err(Unreadable::Values), "{octets:x?}");
        assert_eq!(bare(octets), Err(Unreadable::Values), "{octets:x?}");
    }
    // Values without kinds.
    assert_eq!(show("", &[0, 1]), Err(Unreadable::Values));
    assert_eq!(bare(&[0, 1]), Err(Unreadable::Values));
}

#[test]
fn a_line_that_its_description_does_not_fit_is_refused() {
    // A number that the table does not have, and one that is a line's.
    assert_eq!(show("{}", &[0x0b, 3]), Err(Unreadable::Text(text(3))));
    assert_eq!(show("{}", &[0x0b, 1]), Err(Unreadable::Text(text(1))));
    // As many holes as the frame has values, and no other brace.
    for format in ["", "{} {}", "{:?}", "{"] {
        assert_eq!(
            show(format, &[0x01, 1]),
            Err(Unreadable::Format),
            "{format}"
        );
    }
    let entries = [(text(2), Entry::Word("kept"))];
    let texts = Texts {
        name: NAME,
        entries: &entries,
    };
    for number in [2, 9] {
        assert_eq!(
            texts.show(text(number), &[]).err(),
            Some(Unreadable::Text(text(number)))
        );
    }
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
    assert_eq!(word(&Speaking::Unknown), Err(NoTexts::Unsaid));
    let say = |speaker, table| {
        let image = Image { speaker, table };
        (word(&Speaking::Image(image)), image)
    };
    assert_eq!(say(Speaker::Bootstrap, NAME).0, Ok(Ok("of the bootstrap")));
    assert_eq!(say(Speaker::Program, Table(2)).0, Ok(Ok("of the program")));
    let (none, image) = say(Speaker::Program, OTHER);
    assert_eq!(none, Err(NoTexts::NotHeld(image)));
}

const fn octets_of(length: Option<usize>) -> usize {
    match length {
        Some(length) => length,
        None => panic!("a text that is too long"),
    }
}

/// The octets of three descriptions as a link lays them, one behind the other.
fn section() -> Vec<u8> {
    const LINE: [u8; octets_of(__line_octets("src/a.rs", "up {}"))] =
        __line(Level::Warn, "src/a.rs", 258, "up {}");
    const WORD: [u8; octets_of(__word_octets("é"))] = __word("é");
    const EMPTY: [u8; octets_of(__word_octets(""))] = __word("");
    [&[0][..], &LINE, &WORD, &EMPTY].concat()
}

#[test]
fn a_section_is_read_as_its_lines_were_compiled() {
    let octets = section();
    assert_eq!(
        octets[..29],
        *b"\x00\x01\x02\x02\x01\x00\x00\x08\x00src/a.rs\x05\x00up {}\x02\x02\x00\xc3\xa9"
    );
    let read: Vec<_> = Descriptions::new(&octets).expect("a section").collect();
    let line = Entry::Line(Description {
        level: Level::Warn,
        file: "src/a.rs",
        line: 258,
        format: "up {}",
    });
    assert_eq!(
        read,
        [
            Ok((text(1), line)),
            Ok((text(24), Entry::Word("é"))),
            Ok((text(29), Entry::Word(""))),
        ]
    );
}

#[test]
fn a_section_that_is_not_whole_is_refused_where_it_ends() {
    let octets = section();
    assert_eq!(Descriptions::new(&[]).err(), Some(Broken::Begins));
    assert_eq!(Descriptions::new(&octets[1..]).err(), Some(Broken::Begins));
    fn last(octets: &[u8]) -> Option<Result<(Text, Entry<'_>), Broken>> {
        Descriptions::new(octets).expect("a section").last()
    }
    // Cut anywhere but between two descriptions, the one that is cut is named.
    for end in 2..octets.len() {
        let begins = [1, 24, 29].into_iter().rfind(|at| *at < end).expect("one");
        if [24, 29].contains(&end) {
            assert!(last(&octets[..end]).is_some_and(|last| last.is_ok()));
        } else {
            assert_eq!(
                last(&octets[..end]),
                Some(Err(Broken::Description { at: begins })),
                "{end}"
            );
        }
    }
    // An unknown description, an unknown level, and octets that are no text.
    for (at, octet) in [(1, 3), (2, 0), (9, 0xff)] {
        let mut octets = octets.clone();
        octets[at] = octet;
        assert_eq!(last(&octets), Some(Err(Broken::Description { at: 1 })));
    }
}

#[test]
fn a_path_of_the_machine_that_builds_is_refused() {
    let read = |file: &str| {
        let mut octets = std::vec![0, 1, 3, 1, 0, 0, 0, file.len() as u8, 0];
        octets.extend(file.as_bytes());
        octets.extend([0, 0]);
        let mut read = Descriptions::new(&octets).expect("a section");
        read.next().expect("a line").map(|_| ())
    };
    for own in ["examples/a/src/main.rs", "a..b.rs", "src\\main.rs"] {
        assert_eq!(read(own), Ok(()), "{own}");
    }
    for foreign in [
        "/home/a/.cargo/registry/src/b.rs",
        "C:\\work\\b.rs",
        "../other/b.rs",
        "\\\\host\\b.rs",
    ] {
        assert_eq!(
            read(foreign),
            Err(Broken::ForeignPath { at: 1 }),
            "{foreign}"
        );
    }
}

/// What the macros give on this computer: the line's values as `Line::new` lays them, and a
/// number that is the text's own.
#[test]
fn the_macros_make_the_line_and_a_number_for_each_text() {
    let line = crate::line!(Info, "channel {} of {}", 6_u8, 13_u8);
    let same = Line::new(line.text(), (&6_u8, (&13_u8, ())));
    assert_eq!(line, same);
    let word = || crate::text!("kept");
    assert_eq!(word(), word());
    assert_ne!(word(), crate::text!("set-up"));
    // Alike lines at two places are two texts: each says its own.
    let first = crate::line!(Info, "alike");
    let second = crate::line!(Info, "alike");
    assert_ne!(first.text(), second.text());
}

/// An address of code says whether a call returns to it; whoever knows more of it writes that behind
/// it, and of no other value.
#[test]
fn an_address_of_code_is_shown_with_what_its_reader_knows() {
    let values = (
        &Code::At(0x4200_0044),
        (&Code::Return(0x4200_0040), (&Hex(5), ())),
    );
    let line = Line::new(text(1), values);
    assert_eq!(
        line.values(),
        [
            0xee, 0x09, 0, 0x44, 0, 0, 0x42, 1, 0x40, 0, 0, 0x42, 5, 0, 0, 0
        ]
    );
    let format = "mepc={} ra={} mcause={}";
    let plain = "mepc=0x42000044 ra=0x42000040 mcause=0x5";
    assert_eq!(shown(format, values).as_deref(), Ok(plain));
    let entries = [(text(1), description(format))];
    let texts = Texts {
        name: NAME,
        entries: &entries,
    };
    let mut known = String::new();
    let told = texts.show(text(1), line.values()).expect("it reads");
    told.write_with(&mut known, &mut |code, to| write!(to, " ({code:?})"))
        .expect("a text takes it");
    assert_eq!(
        known,
        "mepc=0x42000044 (At(1107296324)) ra=0x42000040 (Return(1107296320)) mcause=0x5"
    );
    // A word before the address that is neither.
    assert_eq!(show("{}", &[0x0e, 2, 0, 0, 0, 0]), Err(Unreadable::Values));
}
