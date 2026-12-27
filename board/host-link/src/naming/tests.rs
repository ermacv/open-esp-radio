use oer_protocols_host_link_line::{Description, Entry, Texts};
use oer_protocols_host_link_wire::{
    Head, Lane, LaneNames, Level, Log, PLACE, Sent, Stamp, Table, Text, write_sent,
};

use super::*;
use crate::{Came, Console, Held, test_support::HELLO};

const BOOTSTRAP: Table = Table(0xb007);
const PROGRAM: Table = Table(0x9906);

fn text(number: u32) -> Text {
    Text::new(number).unwrap()
}

/// The two tables of an image, whose texts have the same numbers.
fn show(lines: &[Heard]) -> Vec<String> {
    let line = |format| {
        Entry::Line(Description {
            level: Level::Info,
            file: "src/a.rs",
            line: 1,
            format,
        })
    };
    let entries = |line| [(text(1), Entry::Word("work")), (text(9), line)];
    let (bootstrap, program) = (entries(line("bootstrap {}")), entries(line("program {}")));
    let table = |name, entries| Texts { name, entries };
    let held = Held {
        texts: &[table(BOOTSTRAP, &bootstrap), table(PROGRAM, &program)],
        looked: "a/texts.json",
        functions: &[],
    };
    lines.iter().map(|heard| heard.words(&held).1).collect()
}

/// A line by `lane` whose value is `value`.
fn log(lane: u8, value: &'static [u8]) -> Sent<'static> {
    Sent::Log(Log {
        lane: Lane(lane),
        at: Stamp(1),
        text: text(9),
        values: value,
    })
}

fn hello() -> Sent<'static> {
    let lane = LaneSaid {
        name: text(1),
        least: None,
    };
    Sent::Hello(Hello {
        boot: 7,
        table: PROGRAM,
        lanes: LaneNames::new(&[lane]).unwrap(),
        ..HELLO
    })
}

const FIRST: Sent<'static> = Sent::Stage(Stage::Bootstrap {
    turn: Turn::First,
    table: BOOTSTRAP,
});
const SECOND: Sent<'static> = Sent::Stage(Stage::Program {
    turn: Turn::First,
    table: PROGRAM,
    bootstrap: Some(BOOTSTRAP),
});

/// A whole start as it goes, but its number.
fn start() -> Vec<Sent<'static>> {
    vec![
        FIRST,
        log(0, &[1, 10]),
        log(0, &[1, 11]),
        SECOND,
        log(0, &[1, 20]),
        log(1, &[1, 21]),
        hello(),
        log(1, &[1, 22]),
    ]
}

fn frame(start: u8, number: usize, sent: &Sent<'_>) -> Vec<u8> {
    let number = number.try_into().unwrap();
    let mut place = [0; PLACE];
    write_sent(&mut place, Head { start, number }, sent)
        .unwrap()
        .to_vec()
}

/// What is shown of `octets`, which come in pieces of `size`.
fn heard(octets: &[u8], size: usize) -> Vec<String> {
    let (mut console, mut naming) = (Console::default(), Naming::default());
    let mut lines = Vec::new();
    let mut take = |came: Came<'_>| {
        if let Came::Noted(noted) = came {
            naming.take(noted, &mut lines);
        }
    };
    for octets in octets.chunks(size) {
        console.take(octets, &mut take);
    }
    console.end(&mut take);
    naming.settle(&mut lines);
    show(&lines)
}

const HELLO_LINE: &str = "program 00000000, boot 0000000000000007; its lanes: work off";

/// What is shown of a start without the frame `without`.
fn shown(without: Option<usize>) -> Vec<&'static str> {
    let all = [
        None,
        Some("bootstrap 10"),
        Some("bootstrap 11"),
        None,
        Some("program 20"),
        Some("program 21"),
        Some(HELLO_LINE),
        Some("program 22"),
    ];
    let mut shown = Vec::new();
    for (at, line) in all.into_iter().enumerate() {
        if Some(at) == without {
            shown.push("1 frame did not come");
        } else {
            shown.extend(line);
        }
    }
    shown
}

const ROM: &[u8] = b"ESP-ROM:abc\r\nrst:0x1 (POWERON),boot:0x7f\r\nentry 0x4ff\r\n";

/// The reviewer's own condition: a start loses nothing but the frame that was torn, wherever
/// octets are lost, a `Stage` among them.
#[test]
fn a_loss_at_any_octet_of_a_start_costs_the_torn_frame_and_no_line() {
    let frames: Vec<_> = start()
        .iter()
        .enumerate()
        .map(|(number, sent)| frame(1, number, sent))
        .collect();
    let rom = ["ESP-ROM:abc", "rst:0x1 (POWERON),boot:0x7f", "entry 0x4ff"];
    let whole = [ROM, &frames.concat()].concat();
    for size in [1, 7, whole.len()] {
        assert_eq!(heard(&whole, size), [&rom[..], &shown(None)].concat());
    }
    for (torn, octets) in frames.iter().enumerate() {
        // The two zeros around a frame are the neighbours' too: one alone costs nothing.
        for cut in 1..octets.len() - 1 {
            // What stands before the cut is lost, what stands behind it, and one octet alone.
            let left = [
                [&octets[..1], &octets[cut + 1..]].concat(),
                [&octets[..cut], &octets[octets.len() - 1..]].concat(),
                [&octets[..cut], &octets[cut + 1..]].concat(),
            ];
            for left in left {
                let mut stream = ROM.to_vec();
                for (at, frame) in frames.iter().enumerate() {
                    stream.extend(if at == torn { &left } else { frame });
                }
                // The last frame's loss is told by none behind it.
                let mut told = shown(Some(torn));
                if torn == frames.len() - 1 {
                    told.pop();
                }
                assert_eq!(
                    heard(&stream, stream.len()),
                    [&rom[..], &told].concat(),
                    "frame {torn}, octet {cut}"
                );
            }
        }
    }
}

/// A frame begins with a zero, so what stands before it without an end is no part of it.
#[test]
fn a_text_that_has_no_end_costs_the_first_frame_nothing() {
    let stream = [
        b"the start before was cut"[..].to_vec(),
        frame(1, 0, &FIRST),
    ]
    .concat();
    let stream = [stream, frame(1, 1, &log(0, &[1, 10]))].concat();
    for size in [1, stream.len()] {
        assert_eq!(
            heard(&stream, size),
            ["the start before was cut", "bootstrap 10"]
        );
    }
}

/// The stream ends in the middle of a frame, where the next start's ROM begins at once: its
/// first line is behind the torn octets, and every other is there.
#[test]
fn a_start_that_was_cut_off_hides_nothing_of_the_next() {
    let frames = start();
    for (last, sent) in frames.iter().enumerate() {
        let torn = frame(1, last, sent);
        for cut in 1..torn.len() {
            let mut stream = ROM.to_vec();
            for (at, sent) in frames[..last].iter().enumerate() {
                stream.extend(frame(1, at, sent));
            }
            stream.extend(&torn[..cut]);
            stream.extend(ROM);
            for (at, sent) in frames.iter().enumerate() {
                stream.extend(frame(1, at, sent));
            }
            let said = heard(&stream, stream.len());
            let rst = said
                .iter()
                .rposition(|line| line.starts_with("rst:"))
                .unwrap();
            assert_eq!(said[rst + 1..rst + 2], ["entry 0x4ff"]);
            assert_eq!(said[rst + 2..], shown(None), "frame {last}, octet {cut}");
        }
    }
}

/// What is shown of `frames`, each under its number.
fn numbered(frames: &[(usize, Sent<'_>)]) -> Vec<String> {
    let octets: Vec<_> = frames
        .iter()
        .flat_map(|(number, sent)| frame(1, *number, sent))
        .collect();
    heard(&octets, octets.len())
}

/// Between two losses either may have been the program's `Stage`: such a line keeps its numbers,
/// and is given to no table by a guess.
#[test]
fn a_line_that_may_be_of_either_image_is_given_to_none() {
    let said = numbered(&[
        (0, FIRST),
        (1, log(0, &[1, 10])),
        (3, log(0, &[1, 11])),
        (4, log(1, &[1, 21])),
        (6, log(0, &[1, 20])),
        (7, hello()),
    ]);
    assert_eq!(said[..2], ["bootstrap 10", "1 frame did not come"]);
    assert!(
        said[2].ends_with("text 9  11  (no table, no image said its name)"),
        "{said:?}"
    );
    // The bootstrap has no lane, so this one is the program's all the same.
    assert_eq!(
        said[3..],
        [
            "program 21",
            "1 frame did not come",
            "program 20",
            HELLO_LINE
        ]
    );
}

/// The end of a start is told behind the name of who tells it, which came before or was lost.
const FIRST_AGAIN: Sent<'static> = Sent::Stage(Stage::Bootstrap {
    turn: Turn::Again,
    table: BOOTSTRAP,
});
const SECOND_AGAIN: Sent<'static> = Sent::Stage(Stage::Program {
    turn: Turn::Again,
    table: PROGRAM,
    bootstrap: Some(BOOTSTRAP),
});

/// The program ends before its Hello, and its first `Stage` is lost: what it said is its own,
/// and not the bootstrap's.
#[test]
fn the_lines_of_a_program_that_ends_are_its_own_where_its_first_stage_is_lost() {
    let end = log(0, &[1, 22]);
    let ended = [
        (0, FIRST),
        (1, log(0, &[1, 10])),
        (3, log(0, &[1, 20])),
        (4, log(0, &[1, 21])),
        (5, SECOND_AGAIN),
        (6, end),
    ];
    assert_eq!(
        numbered(&ended),
        [
            "bootstrap 10",
            "1 frame did not come",
            "program 20",
            "program 21",
            "program 22"
        ]
    );
    // With another gap the lines before it may be of either image.
    let said = numbered(&[
        (0, FIRST),
        (2, log(0, &[1, 20])),
        (4, log(0, &[1, 21])),
        (5, SECOND_AGAIN),
        (6, end),
    ]);
    assert!(said[1].contains("no image said its name"), "{said:?}");
    assert_eq!(said[3..], ["program 21", "program 22"]);
}

/// A program that fails at every start before its Hello: its first frames are lost, and the line
/// that tells of the last failure stands behind its name again. It is shown as text, by the
/// program's own table and not by the bootstrap's.
#[test]
fn a_line_behind_a_loss_is_text_though_no_hello_ever_comes() {
    let lost = Sent::Lost(oer_protocols_host_link_wire::Lost {
        lane: Lane(0),
        lines: 1,
    });
    let said = numbered(&[
        (0, FIRST),
        (1, log(0, &[1, 10])),
        // The program's first `Stage` and its first line are the frames 2 and 3.
        (4, SECOND_AGAIN),
        (5, lost),
        (6, log(0, &[1, 20])),
    ]);
    assert_eq!(said[..2], ["bootstrap 10", "2 frames did not come"]);
    assert!(said[2].ends_with("1 lines lost"), "{said:?}");
    assert_eq!(said[3..], ["program 20"]);
}

#[test]
fn a_start_that_ends_in_the_bootstrap_is_read_where_its_first_stage_is_lost() {
    let ended = [
        (1, log(0, &[1, 10])),
        (2, FIRST_AGAIN),
        (3, log(0, &[1, 11])),
    ];
    assert_eq!(numbered(&ended), ["bootstrap 10", "bootstrap 11"]);
}

/// A name said in one start tells nothing of the lines of the one before.
#[test]
fn a_line_that_nobody_named_is_not_given_to_the_next_start() {
    let stream = [
        frame(1, 3, &log(0, &[1, 10])),
        frame(2, 0, &FIRST),
        frame(2, 1, &log(0, &[1, 11])),
        // The same number of the start again, and the ROM lost: the number went back.
        frame(2, 0, &log(0, &[1, 12])),
    ]
    .concat();
    let said = heard(&stream, 5);
    assert!(said[0].contains("no image said its name"), "{said:?}");
    assert_eq!(said[1], "bootstrap 11");
    assert!(said[2].contains("no image said its name"), "{said:?}");
}

/// A program that never says who it is does not keep a person waiting.
#[test]
fn what_waits_has_a_bound() {
    let mut naming = Naming::default();
    let mut lines = Vec::new();
    let mut console = Console::default();
    for number in 0..=MAX_WAITING {
        assert!(lines.is_empty());
        console.take(&frame(1, number, &log(0, &[1, 10])), &mut |came| {
            if let Came::Noted(noted) = came {
                naming.take(noted, &mut lines);
            }
        });
    }
    assert_eq!(lines.len(), MAX_WAITING + 1);
}
