use oer_protocols_host_link_line::{Description, Entry};
use oer_protocols_host_link_wire::{
    CrashStack, Head, LaneNames, PLACE, Stage, Table, Turn, write_sent,
};

use oer_protocols_host_link_wire::Log;

use super::*;
use crate::{Came, Console, Naming, test_support::HELLO};

const NAME: Table = Table(0x5e01_a9c3);

fn text(number: u32) -> Text {
    Text::new(number).unwrap()
}

fn entries() -> Vec<(Text, Entry<'static>)> {
    let line = Description {
        level: Level::Warn,
        file: "src/main.rs",
        line: 7,
        format: "level {}",
    };
    vec![(text(1), Entry::Word("work")), (text(9), Entry::Line(line))]
}

/// What the reader makes of `sent`, each the next frame of the start 1 but where a number is
/// given, by a table of the name `name`.
fn read(name: Table, sent: &[(u16, Sent<'_>)]) -> Vec<String> {
    read_with(&[], name, sent)
}

/// As [`read`], with the functions of `images` at hand.
fn read_with(images: &[Functions], name: Table, sent: &[(u16, Sent<'_>)]) -> Vec<String> {
    let entries = entries();
    let held = Held {
        texts: &[Texts {
            name,
            entries: &entries,
        }],
        looked: "a/texts.json",
        functions: images,
    };
    let (mut console, mut naming) = (Console::default(), Naming::default());
    let mut lines = Vec::new();
    for (number, sent) in sent {
        let (start, number) = (1, *number);
        let mut place = [0; PLACE];
        let octets = write_sent(&mut place, Head { start, number }, sent).unwrap();
        console.take(octets, &mut |came| {
            if let Came::Noted(noted) = came {
                naming.take(noted, &mut lines);
            }
        });
    }
    naming.settle(&mut lines);
    lines.iter().map(|heard| heard.show(&held)).collect()
}

fn hello() -> Sent<'static> {
    let least = Some(Level::Info);
    Sent::Hello(Hello {
        boot: 7,
        image: 0xa0,
        table: NAME,
        lanes: LaneNames::new(&[LaneSaid {
            name: text(1),
            least,
        }])
        .unwrap(),
        ..HELLO
    })
}

fn log(number: u32) -> Sent<'static> {
    Sent::Log(Log {
        lane: Lane(1),
        at: Stamp(1_052_001),
        text: text(number),
        values: &[1, 42],
    })
}

#[test]
fn a_line_is_shown_under_its_lane_with_what_was_lost_before_it() {
    let lost = Sent::Lost(Lost {
        lane: Lane(1),
        lines: 7,
    });
    assert_eq!(
        read(NAME, &[(0, hello()), (1, log(9)), (1, log(9)), (4, lost)]),
        [
            "program 000000a0, boot 0000000000000007; its lanes: work info",
            "    1.052001 work     warn  level 42",
            "2 frames did not come",
            "             work     7 lines lost",
        ]
    );
}

/// The chain of an exception is told by the ELF at hand, and without one the addresses are.
#[test]
fn what_an_exception_left_is_told_as_the_chain_of_its_calls() {
    let program = crate::chain::tests::program();
    let (addresses, words) = crate::chain::tests::whole();
    let [mepc, ra, sp] = crate::chain::tests::REGISTERS;
    let stack = Sent::CrashStack(CrashStack::new(6, [mepc, ra, sp], &addresses, &words));
    assert_eq!(
        read_with(&[program], NAME, &[(0, hello()), (1, stack)])[1..],
        [[
            "             start          called from 0x5000010c: runtime stores+0xc",
            "             start          called from 0x50000208: runtime pushes+0x8",
            "             start          called from 0x50000408: runtime _runtime_isr_h0_l17+0x8",
            "             start          interrupted 0x50000604: runtime task+0x4",
            "             start          the chain is whole; 0 addresses are of older calls",
        ]
        .join("\n")]
    );
    let bare = &read(NAME, &[(0, hello()), (1, stack)])[1];
    assert!(
        bare.starts_with("             start          3 addresses of code on its stack: sp+0x"),
        "{bare}"
    );
}

/// A board that another computer wrote is not mute: whose line it is, its number, what it holds
/// and where a table was looked for.
#[test]
fn a_line_whose_table_is_not_at_hand_is_its_numbers() {
    assert_eq!(
        read(Table(1), &[(0, hello()), (1, log(9))]),
        [
            "program 000000a0, boot 0000000000000007; its lanes: text 1 info; no table 5e01a9c3 of \
             the program, looked in a/texts.json",
            "    1.052001 text 1         text 9  42  (no table 5e01a9c3 of the program, looked in \
             a/texts.json)",
        ]
    );
    assert_eq!(
        read(NAME, &[(4, log(9))]),
        ["    1.052001 lane 1         text 9  42  (no table, the program did not name its own)"]
    );
    let early = Sent::Log(Log {
        lane: Lane(0),
        at: Stamp(5),
        text: text(9),
        values: &[],
    });
    let bootstrap = Sent::Stage(Stage::Bootstrap {
        turn: Turn::First,
        table: Table(2),
    });
    let unnamed = Sent::Stage(Stage::Program {
        turn: Turn::First,
        table: NAME,
        bootstrap: None,
    });
    assert_eq!(
        read(NAME, &[(0, bootstrap), (1, early)]),
        [
            "    0.000005 start          text 9  (no table 00000002 of the bootstrap, looked in \
             a/texts.json)"
        ]
    );
    assert_eq!(
        read(NAME, &[(1, early), (2, unnamed)]),
        ["    0.000005 start          text 9  (no table, the bootstrap did not name its own)"]
    );
    assert_eq!(
        read(NAME, &[(1, early)]),
        ["    0.000005 start          text 9  (no table, no image said its name)"]
    );
}

#[test]
fn a_line_that_its_own_table_does_not_read_is_shown_as_octets() {
    let lines = read(NAME, &[(0, hello()), (1, log(1))]);
    assert_eq!(
        lines[1],
        "    1.052001 work     error the line of text 1 does not read (Text(Text(1))): [01, 2a]"
    );
}

/// How the start before ended is told in values, and what a panic said as octets, whose image may
/// be another than the one that tells it.
#[test]
fn the_end_of_the_start_before_is_a_line_with_its_text_in_it() {
    let line = Description {
        level: Level::Error,
        file: "src/panic.rs",
        line: 1,
        format: "the last start ended by a panic at {}:{}: {}",
    };
    let entries = [(text(9), Entry::Line(line))];
    let held = Held {
        texts: &[Texts {
            name: NAME,
            entries: &entries,
        }],
        looked: "a/texts.json",
        functions: &[],
    };
    // Octets, a `u16`, octets.
    let values = [&[0x2d, 0x0d][..], b"\x04a.rs", &[42, 0], b"\x05boom\n"].concat();
    let heard = Heard {
        whose: Whose::Image(Image {
            speaker: Speaker::Program,
            table: NAME,
        }),
        what: What::Line {
            lane: Named {
                lane: Lane(0),
                name: None,
            },
            at: Stamp(5),
            text: text(9),
            values,
        },
    };
    let words = "the last start ended by a panic at a.rs:42: boom\\n";
    assert_eq!(heard.words(&held), (Voice::Line, words.to_owned()));
    assert_eq!(
        heard.show(&held),
        format!("    0.000005 start    error {words}")
    );
    // Who judges by it has the values, and reads no sentence.
    assert_eq!(
        heard.told(&held).said,
        Some(Said {
            format: line.format.to_owned(),
            values: vec![
                SaidValue::Octets(b"a.rs".to_vec()),
                SaidValue::Number(42),
                SaidValue::Octets(b"boom\n".to_vec()),
            ],
        })
    );
}

/// An address of code is shown with its function by the images at hand; the words that a verdict
/// reads stay the line's own.
#[test]
fn an_address_of_code_in_a_line_is_named_by_the_functions_at_hand() {
    let line = Description {
        level: Level::Error,
        file: "src/trap.rs",
        line: 1,
        format: "mepc={} mtval={}",
    };
    let entries = [(text(9), Entry::Line(line))];
    let functions = [Functions {
        label: "runtime",
        instructions: None,
        functions: vec![crate::Function {
            start: oer_portable_values_address_space::Address::new(0x4200_0040),
            size: oer_portable_values_address_space::Offset::new(0x40),
            name: "app::wait".to_owned(),
        }],
    }];
    let mut held = Held {
        texts: &[Texts {
            name: NAME,
            entries: &entries,
        }],
        looked: "a/texts.json",
        functions: &functions,
    };
    // An address of code and a `Hex`, both within the function.
    let values = [&[0x9e, 0][..], &[0, 0x44, 0, 0, 0x42], &[0x44, 0, 0, 0x42]].concat();
    let heard = Heard {
        whose: Whose::Image(Image {
            speaker: Speaker::Program,
            table: NAME,
        }),
        what: What::Line {
            lane: Named {
                lane: Lane(0),
                name: None,
            },
            at: Stamp(5),
            text: text(9),
            values,
        },
    };
    let shown = heard.show(&held);
    assert!(
        shown.ends_with("mepc=0x42000044 (runtime app::wait+0x4) mtval=0x42000044"),
        "{shown}"
    );
    let words = "mepc=0x42000044 mtval=0x42000044";
    assert_eq!(heard.words(&held), (Voice::Line, words.to_owned()));
    held.functions = &[];
    assert!(heard.show(&held).ends_with(words));
}
