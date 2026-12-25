use oer_protocols_host_link_line::{Description, Entry};
use oer_protocols_host_link_wire::{Head, LaneNames, PLACE, Piece, Receiver, Table, write_sent};

use oer_protocols_host_link_wire::Log;

use super::*;
use crate::test_support::HELLO;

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
    let entries = entries();
    let held = [Texts {
        name,
        entries: &entries,
    }];
    let mut reader = LogReader::default();
    let mut lines = Vec::new();
    for (number, sent) in sent {
        let (start, number) = (1, *number);
        let mut place = [0; PLACE];
        let mut octets = write_sent(&mut place, Head { start, number }, sent).unwrap();
        let mut receiver = Receiver::<PLACE>::new();
        let Some(Piece::Frame(frame)) = receiver.next(&mut octets) else {
            panic!("one frame")
        };
        lines.extend(reader.read(&frame).iter().map(|heard| heard.show(&held)));
    }
    lines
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

#[test]
fn a_line_whose_table_is_not_at_hand_is_its_numbers() {
    assert_eq!(
        read(Table(1), &[(0, hello()), (1, log(9))]),
        [
            "program 000000a0, boot 0000000000000007; its lanes: text 1 info; its table of texts \
             5e01a9c3 is not at hand",
            "    1.052001 text 1         text 9 (table 5e01a9c3)  42",
        ]
    );
    assert_eq!(
        read(NAME, &[(4, log(9))]),
        ["    1.052001 lane 1         text 9 (no table is known)  42"]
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
