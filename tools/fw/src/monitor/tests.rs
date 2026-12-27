use oer_board_host_link::Held;
use oer_protocols_host_link_line::{Description, Entry, Texts};
use oer_protocols_host_link_wire::base::KeysSaid;
use oer_protocols_host_link_wire::{
    Asked, Lane, LaneNames, LaneSaid, Log, Piece, Receiver, Stamp, Table, Text, write_sent,
};

use super::*;

const NAME: Table = Table(9);

/// `lines` as they are shown.
fn show(lines: &[Heard]) -> Vec<String> {
    let entries = entries();
    let held = Held {
        texts: &[Texts {
            name: NAME,
            entries: &entries,
        }],
        looked: "a/texts.json",
        functions: &[],
    };
    lines.iter().map(|heard| heard.show(&held)).collect()
}

fn entries() -> [(Text, Entry<'static>); 2] {
    let line = Description {
        level: Level::Info,
        file: "src/main.rs",
        line: 7,
        format: "level {}",
    };
    [
        (Text::new(1).unwrap(), Entry::Word("work")),
        // Its number is the end of a line.
        (Text::new(10).unwrap(), Entry::Line(line)),
    ]
}

/// The octets of `sent`, the frame `number` of the start 1.
fn frame(number: u16, sent: &Sent<'_>) -> Vec<u8> {
    let mut place = [0; PLACE];
    let head = Head { start: 1, number };
    write_sent(&mut place, head, sent).unwrap().to_vec()
}

fn hello(boot: u64) -> Sent<'static> {
    Sent::Hello(Hello {
        boot,
        image: 3,
        table: NAME,
        keys: KeysSaid {
            count: 0,
            digest: 0,
        },
        lanes: LaneNames::new(&[LaneSaid {
            name: Text::new(1).unwrap(),
            least: None,
        }])
        .unwrap(),
    })
}

const LOG: Sent<'static> = Sent::Log(Log {
    lane: Lane(1),
    at: Stamp(2_000_000),
    text: Text::placed(10),
    values: &[1, 42],
});

const SHOWN: &str = "    2.000000 work     info  level 42";
const PROGRAM: &str = "program 00000003, boot 0000000000000007; its lanes: work off";

/// What a board is asked by `octets`: the boot and the key.
fn asked(octets: &[u8]) -> (u64, oer_protocols_host_link_wire::Key) {
    let mut octets = octets;
    let mut receiver = Receiver::<PLACE>::new();
    let Some(Piece::Frame(frame)) = receiver.next(&mut octets) else {
        panic!("a frame")
    };
    match frame.asked() {
        Ok(Asked::Request(request)) => (request.boot, request.key),
        other => panic!("{other:?}"),
    }
}

/// The octets may come in any pieces, and the text before the frames is all there.
#[test]
fn text_and_frames_are_shown_in_their_order() {
    let mut stream = b"ESP-ROM:abc\r\nok\r\n".to_vec();
    stream.extend(frame(0, &hello(7)));
    stream.extend(b"\r\n");
    stream.extend(frame(1, &LOG));
    stream.extend(b"\r\n");
    for size in [1, 7, stream.len()] {
        let mut monitor = Monitor::new(None);
        let mut lines = Vec::new();
        for octets in stream.chunks(size) {
            let told = monitor.take(octets);
            assert_eq!(told.asks, Vec::<Vec<u8>>::new());
            lines.extend(show(&told.lines));
        }
        assert_eq!(lines, ["ESP-ROM:abc", "ok", PROGRAM, SHOWN], "{size}");
    }
}

#[test]
fn a_program_that_is_joined_is_asked_who_it_is_and_each_boot_for_its_lines_once() {
    let mut monitor = Monitor::new(Some(Level::Debug));
    let told = monitor.take(&frame(5, &LOG));
    assert_eq!(told.asks.len(), 1);
    assert_eq!(asked(&told.asks[0]), (0, GetHello::KEY));
    // It is asked once, however much it says meanwhile, and its lines wait for the answer.
    let more = monitor.take(&frame(6, &LOG));
    assert_eq!(
        (more.asks.len(), told.lines, more.lines),
        (0, vec![], vec![])
    );
    let told = monitor.take(&frame(7, &hello(7)));
    assert_eq!(show(&told.lines), [SHOWN, SHOWN, PROGRAM]);
    assert_eq!(asked(&told.asks[0]), (7, SetLevels::KEY));
    assert!(monitor.take(&frame(8, &hello(7))).asks.is_empty());
    assert_eq!(show(&monitor.take(&frame(9, &LOG)).lines), [SHOWN]);
    let told = monitor.take(REOPENED);
    assert_eq!(
        show(&told.lines),
        ["fw: the console closed and was opened again"]
    );
    let told = monitor.take(&frame(40, &LOG));
    assert_eq!(asked(&told.asks[0]), (0, GetHello::KEY));
    // A program that does not answer is shown all the same.
    let lines = show(&monitor.quiet());
    assert!(lines[0].contains("text 10  42  (no table"), "{lines:?}");
    assert_eq!(monitor.quiet(), []);
}
