//! The frames of both sides against octets that another program made from `README.md` alone,
//! and what a receiver says of a stream that is not whole.

use core::num::NonZeroU16;
use std::{format, string::String, vec, vec::Vec};

use super::*;

fn hex(octets: &[u8]) -> String {
    octets.iter().map(|octet| format!("{octet:02x}")).collect()
}

const BOOT: u64 = 0x0102_0304_0506_0708;
const BOOTSTRAP: Table = Table(0x5e01_a9c3);
const PROGRAM: Table = Table(0x1122_3344);

fn text(number: u32) -> Text {
    Text::new(number).expect("a text's number")
}

fn head(number: u16) -> Head {
    Head { start: 7, number }
}

/// Every kind that a device sends, and its frame.
fn sent() -> Vec<(u16, Sent<'static>, &'static str)> {
    let answer = |payload| Answer {
        request: RequestNumber(0x1234),
        payload,
    };
    let lanes = [
        LaneSaid {
            name: text(5),
            least: Some(Level::Info),
        },
        LaneSaid {
            name: text(456),
            least: None,
        },
    ];
    vec![
        (
            0,
            Sent::Stage(Stage::Bootstrap {
                turn: Turn::First,
                table: BOOTSTRAP,
            }),
            "00031107010b0101c3a9015ef355d73700",
        ),
        (
            0x102,
            Sent::Hello(Hello {
                boot: BOOT,
                image: 0xa0b0_c0d0,
                table: PROGRAM,
                keys: base::KeysSaid {
                    count: 3,
                    digest: 0x99,
                },
                lanes: LaneNames::new(&lanes).expect("two lanes"),
            }),
            "0016120702010807060504030201d0c0b0a044332211030299010101010101050503c803050b2face000",
        ),
        (
            2,
            Sent::Answer(answer(&[0x2a])),
            "00041307020834122a6b83ec3500",
        ),
        (2, Sent::Answer(answer(&[])), "00041307020734126c6e2a4b00"),
        (
            3,
            Sent::Refusal(Refusal {
                request: RequestNumber(0x1234),
                reason: RejectReason::BootId,
            }),
            "000414070308341201ab792ca900",
        ),
        (
            4,
            Sent::Log(Log {
                lane: Lane(2),
                at: Stamp(1_052_001),
                text: text(412),
                values: &[0x01, 6],
            }),
            "00041507040502610d10099c03010642c77c9500",
        ),
        (
            5,
            Sent::Lost(Lost {
                lane: Lane(2),
                lines: 7,
            }),
            "0004160705030207010105a16828a300",
        ),
        (
            u16::MAX,
            Sent::Event(Event {
                request: RequestNumber(9),
                payload: &[0, 0],
            }),
            "00061707ffff09010105728730d500",
        ),
        (
            6,
            Sent::CrashStack(CrashStack::new(
                3,
                [0x2f00_0010, 0x2f00_0020, 0x2f01_0040],
                &[[0x24, 0, 0, 0x2f], [0x30, 1, 1, 0x50]],
                &[[7, 0], [0x2c, 1]],
            )),
            "00041a070602030101021001032f2001032f4004012f2401072f3001015007072c0190e3bf9800",
        ),
    ]
}

/// Every kind that a host sends, and its frame.
fn asked() -> Vec<(u16, Asked<'static>, &'static str)> {
    vec![
        (
            0,
            Asked::Request(Request {
                boot: BOOT,
                request: RequestNumber(0x1234),
                key: Key([1, 2, 3, 4, 5, 6, 7, 8]),
                payload: &[],
            }),
            "000318070116080706050403020134120102030405060708b7bcf10100",
        ),
        (
            1,
            Asked::Credit(Credit {
                request: RequestNumber(9),
                events: 16,
            }),
            "000419070102090210058c2148e500",
        ),
    ]
}

/// What a receiver says of `stream`, given in pieces of `at_once` octets.
fn heard(stream: &[u8], at_once: usize) -> Vec<String> {
    let mut receiver = Receiver::<PLACE>::new();
    let mut said = Vec::new();
    for mut part in stream.chunks(at_once) {
        while let Some(piece) = receiver.next(&mut part) {
            said.push(say(piece));
        }
    }
    said
}

fn say(piece: Piece<'_>) -> String {
    match piece {
        Piece::Frame(frame) => format!("{} {:?}", frame.head.number, frame.kind),
        Piece::Other(broken, octets) => format!("{broken:?} {}", octets.escape_ascii()),
    }
}

/// The one frame of `stream`, lent from `receiver`.
fn only<'r>(receiver: &'r mut Receiver<PLACE>, mut stream: &[u8]) -> Frame<'r> {
    let piece = receiver.next(&mut stream);
    assert!(stream.is_empty(), "a frame ends the stream");
    match piece {
        Some(Piece::Frame(frame)) => frame,
        other => panic!("{other:?}"),
    }
}

/// The frame of a line numbered `number`.
fn line(number: u16) -> Vec<u8> {
    let mut place = [0; PLACE];
    let (_, log, _) = sent().swap_remove(5);
    write_sent(&mut place, head(number), &log)
        .expect("room")
        .to_vec()
}

#[test]
fn each_frame_of_a_device_is_its_octets_and_read_as_it_was_said() {
    for (number, sent, octets) in sent() {
        let mut place = [0xff; PLACE];
        let frame = write_sent(&mut place, head(number), &sent).expect("room");
        assert_eq!(hex(frame), octets, "{sent:?}");
        let mut receiver = Receiver::new();
        let frame = only(&mut receiver, frame);
        assert_eq!(frame.head, head(number));
        assert_eq!(frame.sent(), Ok(sent));
        assert_eq!(frame.asked(), Err(BodyError::Kind(sent.kind())));
    }
}

#[test]
fn each_frame_of_a_host_is_its_octets_and_read_as_it_was_said() {
    for (number, asked, octets) in asked() {
        let mut place = [0xff; PLACE];
        let frame = write_asked(&mut place, head(number), &asked).expect("room");
        assert_eq!(hex(frame), octets, "{asked:?}");
        let mut receiver = Receiver::new();
        let frame = only(&mut receiver, frame);
        assert_eq!(frame.head, head(number));
        assert_eq!(frame.asked(), Ok(asked));
        assert_eq!(frame.sent(), Err(BodyError::Kind(asked.kind())));
    }
}

/// A message that borrows its octets, as an answer from where they lie and as a request from the
/// frame.
#[derive(Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize, postcard_schema::Schema)]
struct Part<'a> {
    before: u16,
    octets: &'a [u8],
}

#[derive(Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize, postcard_schema::Schema)]
struct Take;

messages! {
    endpoint Take = "test/take" => Part<'a>;
    topic Part<'a> = "test/part";
}

#[test]
fn a_message_goes_from_where_it_lies_into_the_frame_and_is_read_in_the_receiver_s_place() {
    let octets = [7; 300];
    let part = Part {
        before: 9,
        octets: &octets,
    };
    let number = RequestNumber(3);
    let mut place = [0; PLACE];
    let frame = write_answer(&mut place, head(0), number, &part).expect("room");
    let mut receiver = Receiver::new();
    let from = core::ptr::from_ref(&receiver.place).cast::<u8>().addr();
    let Ok(Sent::Answer(answer)) = only(&mut receiver, frame).sent() else {
        panic!("an answer")
    };
    assert_eq!(answer.request, number);
    let told = read::<<Take as Endpoint>::Response<'_>>(answer.payload).expect("a part");
    assert_eq!(told, part);
    assert!((from..from + PLACE).contains(&told.octets.as_ptr().addr()));
    // The request names its message by the key that both sides have of it.
    let mut place = [0; PLACE];
    let frame = write_request(&mut place, head(1), BOOT, number, &Take).expect("room");
    let mut receiver = Receiver::new();
    let Ok(Asked::Request(request)) = only(&mut receiver, frame).asked() else {
        panic!("a request")
    };
    assert_eq!((request.boot, request.key), (BOOT, Take::KEY));
    assert_eq!(read::<Take>(request.payload), Ok(Take));
    assert_eq!(read::<Part<'_>>(&[1]), Err(Undecoded));
    assert_eq!(KEYS, [Take::KEY, <Part<'_> as Message>::KEY]);
}

/// The longest message fits the place of either side, and one octet more is no frame.
#[test]
fn a_place_has_room_for_the_longest_message() {
    let mut place = [0; PLACE];
    // The octets stand behind `before` and a length of two octets each at the most.
    let octets = [0; MAX_PAYLOAD - 3];
    let part = |octets| Part { before: 0, octets };
    let number = RequestNumber(1);
    assert!(write_request(&mut place, head(0), BOOT, number, &part(&octets)).is_ok());
    let more = [0xff; MAX_PAYLOAD + 32];
    assert_eq!(
        write_request(&mut place, head(0), BOOT, number, &part(&more)),
        Err(Full)
    );
}

/// Bodies whose stuffing has long blocks, and ends on, before and behind one's end.
#[test]
fn a_body_of_any_length_comes_back_and_fits_what_is_said_of_it() {
    for length in (0..=600).filter(|length| length % 254 < 12 || length % 254 > 236) {
        for payload in [
            vec![0x55; length],
            vec![0; length],
            (0..length).map(|octet| octet as u8).collect(),
        ] {
            let sent = Sent::Answer(Answer {
                request: RequestNumber(0x0101),
                payload: &payload,
            });
            let mut place = vec![0; framed(2 + length)];
            let room = place.len();
            let frame = write_sent(&mut place, head(0x0101), &sent)
                .expect("what is said of it suffices")
                .to_vec();
            assert!(!frame[1..frame.len() - 1].contains(&0));
            assert_eq!(
                only(&mut Receiver::new(), &frame).sent(),
                Ok(sent),
                "{length}"
            );
            // A place that is too short gives nothing to send.
            for short in [0, 1, 2, frame.len() - 1] {
                assert_eq!(
                    write_sent(&mut vec![0; short], head(0x0101), &sent),
                    Err(Full)
                );
            }
            assert!(frame.len() <= room);
        }
    }
}

#[test]
fn a_frame_is_found_behind_the_rom_s_text_however_the_stream_is_cut() {
    let stream = [&b"ESP-ROM:esp32s31\r\nrst:0x1\r\n"[..], &line(0), &line(1)].concat();
    for at_once in 1..stream.len() {
        assert_eq!(
            heard(&stream, at_once),
            ["Torn ESP-ROM:esp32s31\\r\\nrst:0x1\\r\\n", "0 Log", "1 Log"]
        );
    }
}

/// Whatever octet of a frame is another, no frame is taken of it, and the next one is whole.
#[test]
fn a_corrupt_frame_is_none_and_costs_no_other() {
    let (first, next) = (line(0), line(1));
    for at in 0..first.len() {
        for flipped in 1..=u8::MAX {
            let mut stream = first.clone();
            stream[at] ^= flipped;
            stream.extend(&next);
            let said = heard(&stream, 64);
            assert_eq!(said.last().map(String::as_str), Some("1 Log"));
            assert_eq!(said.iter().filter(|said| said.ends_with("Log")).count(), 1);
        }
    }
}

#[test]
fn a_frame_torn_anywhere_costs_no_other() {
    let (first, next) = (line(0), line(1));
    for left in 0..first.len() - 1 {
        let said = heard(&[&first[..left], &next].concat(), 7);
        assert_eq!(said.last().map(String::as_str), Some("1 Log"));
        assert_eq!(said.iter().filter(|said| said.ends_with("Log")).count(), 1);
    }
}

#[test]
fn what_is_longer_than_the_place_is_given_in_parts_and_the_next_frame_is_whole() {
    let mut receiver = Receiver::<32>::new();
    let mut said = Vec::new();
    let stream = [&[b'x'; 70][..], &line(3)].concat();
    let mut stream = &stream[..];
    while let Some(piece) = receiver.next(&mut stream) {
        said.push(say(piece));
    }
    let part = |length| format!("Overlong {}", "x".repeat(length));
    assert_eq!(said, [part(32), part(32), part(6), "3 Log".into()]);
}

/// What a frame asks is lent from the receiver's place, so its octets are nowhere twice, and are
/// gone once the next piece is asked for.
#[test]
fn a_request_is_lent_from_the_receiver_s_place_and_erased_behind_its_use() {
    let secret = [0xa5; 32];
    let asked = Asked::Request(Request {
        boot: BOOT,
        request: RequestNumber(1),
        key: Key([1; 8]),
        payload: &secret,
    });
    let mut place = [0; PLACE];
    let frame = write_asked(&mut place, head(0), &asked)
        .expect("room")
        .to_vec();
    let mut receiver = Receiver::<PLACE>::new();
    let from = core::ptr::from_ref(&receiver.place).cast::<u8>().addr();
    let Ok(Asked::Request(request)) = only(&mut receiver, &frame).asked() else {
        panic!("a request")
    };
    assert_eq!(request.payload, secret);
    let at = request.payload.as_ptr().addr();
    assert!((from..from + PLACE).contains(&at));
    // An octet of the next piece stands in the place, and nothing of the last one.
    assert_eq!(receiver.next(&mut &[7][..]), None);
    assert_eq!(receiver.place[0], 7);
    assert_eq!(receiver.place[1..], [0; PLACE - 1]);
}

/// A frame whose head is `head`, whatever this version makes of it.
fn raw(head: [u8; 4], body: &[u8]) -> Vec<u8> {
    let mut raw = [&head, body].concat();
    raw.extend(crate::frame::CRC32C.checksum(&raw).to_le_bytes());
    let mut stuffed = vec![0; cobs::max_encoding_length(raw.len())];
    let length = cobs::encode(&raw, &mut stuffed);
    [&[0], &stuffed[..length], &[0]].concat()
}

#[test]
fn a_whole_frame_of_another_version_or_of_no_kind_is_named_and_not_read() {
    let said = |frame: &[u8]| heard(frame, 64).join("|");
    assert!(said(&raw([0x25, 7, 0, 0], b"later")).starts_with("Version(2) "));
    assert!(said(&raw([0x1b, 7, 0, 0], b"later")).starts_with("Kind(11) "));
    assert_eq!(said(&raw([0x15, 7, 0, 0], b"later")), "0 Log");
}

/// Of a body that is too short, too long, or holds a value of no meaning.
#[test]
fn a_whole_frame_whose_body_is_none_of_its_kind_is_a_defect_that_is_said() {
    let sent: &[(Kind, &[u8])] = &[
        (Kind::Stage, &[1, 1, 0, 0, 0]),
        (Kind::Stage, &[1, 1, 0, 0, 0, 0, 0]),
        // Of no image, and of no turn.
        (Kind::Stage, &[3, 1, 0, 0, 0, 0]),
        (Kind::Stage, &[1, 0, 0, 0, 0, 0]),
        (Kind::Stage, &[1, 3, 0, 0, 0, 0]),
        // The program names the bootstrap's table too, or says by a zero that it knows none.
        (Kind::Stage, &[2, 1, 0, 0, 0, 0]),
        (Kind::Stage, &[1, 1, 0, 0, 0, 0, 0, 0, 0, 0]),
        (Kind::Hello, &[0; 25]),
        // A lane without a level, one of an unknown level, one without a name, one too many.
        (Kind::Hello, &[&[0; 26][..], &[5]].concat()),
        (Kind::Hello, &[&[0; 26][..], &[5, 5]].concat()),
        (Kind::Hello, &[&[0; 26][..], &[0, 1]].concat()),
        (Kind::Hello, &[&[0; 26][..], &[5, 1].repeat(17)].concat()),
        (Kind::Answer, &[1]),
        (Kind::Refusal, &[1, 0]),
        (Kind::Refusal, &[1, 0, 0]),
        (Kind::Refusal, &[1, 0, 1, 0]),
        // A line without a text, and one whose text's number is zero, is written longer than it
        // is, or goes on past three octets.
        (Kind::Log, &[0; 5]),
        (Kind::Log, &[0, 0, 0, 0, 0, 0]),
        (Kind::Log, &[0, 0, 0, 0, 0, 0x85, 0]),
        (Kind::Log, &[0, 0, 0, 0, 0, 0x80, 0x80, 0x80, 1]),
        (Kind::Lost, &[0; 4]),
        (Kind::Event, &[0]),
        // Without its registers, with a part of an address, and one address too many.
        (Kind::CrashStack, &[0; 15]),
        (Kind::CrashStack, &[0; 16 + 6 + 4]),
        (Kind::CrashStack, &[0; CrashStack::MOST + 6]),
    ];
    for (kind, body) in sent {
        assert_eq!(
            Sent::read(*kind, body),
            Err(BodyError::Body(*kind)),
            "{body:?}"
        );
    }
    for (kind, body) in [(Kind::Request, &[0; 17][..]), (Kind::Credit, &[0; 5])] {
        assert_eq!(Asked::read(kind, body), Err(BodyError::Body(kind)));
    }
    assert!(Sent::read(Kind::Hello, &[&[0; 26][..], &[5, 1].repeat(16)].concat()).is_ok());
}

/// What a chip kept goes into the longest frame, and what is over that is left out.
#[test]
fn the_addresses_of_a_crash_are_read_as_they_were_kept() {
    let addresses: Vec<[u8; 4]> = (0..50_u32).map(|at| (at * 7).to_le_bytes()).collect();
    let words: Vec<[u8; 2]> = (0..50_u16).map(|at| (at * 3).to_le_bytes()).collect();
    let stack = CrashStack::new(1, [2, 3, 4], &addresses, &words);
    assert_eq!(stack.found().count(), CRASH_ADDRESSES);
    let mut place = [0; framed(CrashStack::MOST)];
    let head = Head {
        start: 2,
        number: 0,
    };
    let frame = write_sent(&mut place, head, &Sent::CrashStack(stack)).unwrap();
    let mut receiver = Receiver::<PLACE>::new();
    let mut octets = frame;
    let Some(Piece::Frame(frame)) = receiver.next(&mut octets) else {
        panic!("a whole frame");
    };
    assert_eq!(frame.sent(), Ok(Sent::CrashStack(stack)));
    assert_eq!(stack.found().last(), Some((39 * 3, 39 * 7)));
    // One of no partner.
    assert_eq!(
        CrashStack::new(1, [2, 3, 4], &addresses, &words[..1])
            .found()
            .count(),
        1
    );
}

#[test]
fn a_text_s_number_takes_the_octets_that_are_said_of_it() {
    for (number, octets) in [
        (1, 1),
        (127, 1),
        (128, 2),
        (16_383, 2),
        (16_384, 3),
        (2_097_151, 3),
    ] {
        let (written, length) = text(number).octets();
        assert_eq!(length, octets, "{number}");
        let mut from = oer_portable_values_wire::Reader::new(&written[..length]);
        assert_eq!(Text::read(&mut from), Ok(text(number)));
        assert!(from.is_empty());
    }
    assert_eq!(Text::new(0), None);
    assert_eq!(Text::new(2_097_152), None);
}

#[test]
fn more_lanes_than_hello_tells_are_refused() {
    let lane = LaneSaid {
        name: text(1),
        least: None,
    };
    assert!(LaneNames::new(&[lane; MAX_LANES]).is_ok());
    assert_eq!(LaneNames::new(&[lane; MAX_LANES + 1]), Err(TooManyLanes));
}

#[test]
fn a_lost_a_repeated_and_another_start_s_frame_are_told_by_the_number() {
    let mut order = Order::Unheard;
    let after = |frames| Arrival::After(NonZeroU16::new(frames).expect("a loss"));
    let mut take = |start, number| order.take(Head { start, number });
    assert_eq!(take(7, 40), Arrival::First);
    assert_eq!(take(7, 41), Arrival::Next);
    assert_eq!(take(7, 41), Arrival::Again);
    assert_eq!(take(7, 42), Arrival::Next);
    assert_eq!(take(7, 45), after(2));
    assert_eq!(take(7, 65_535), after(65_489));
    // The number begins again behind its last.
    assert_eq!(take(7, 0), Arrival::Next);
    assert_eq!(take(8, 0), Arrival::Started { missed: 0 });
    assert_eq!(take(8, 1), Arrival::Next);
    assert_eq!(take(9, 3), Arrival::Started { missed: 3 });
    // A reset that was seen makes even the same head another start's.
    order.reset();
    let head = Head {
        start: 9,
        number: 3,
    };
    assert_eq!(order.take(head), Arrival::Started { missed: 3 });
    assert_eq!(order.take(head), Arrival::Again);
}

/// What the numbers of `frames`, each of a start and a number, mean, frame by frame.
fn speakers(frames: &[(u8, u16, Sent<'_>)]) -> Vec<Option<Speaker>> {
    let (mut order, mut speaking) = (Order::Unheard, Speaking::Unknown);
    frames
        .iter()
        .map(|(start, number, sent)| {
            let arrival = order.take(Head {
                start: *start,
                number: *number,
            });
            speaking.take(arrival, sent);
            match speaking {
                Speaking::Unknown => None,
                Speaking::Image(image) => Some(image.speaker),
            }
        })
        .collect()
}

#[test]
fn two_images_speak_in_one_start_and_a_line_is_never_given_to_the_wrong_one() {
    const B: Option<Speaker> = Some(Speaker::Bootstrap);
    const P: Option<Speaker> = Some(Speaker::Program);
    let bootstrap = Sent::Stage(Stage::Bootstrap {
        turn: Turn::First,
        table: BOOTSTRAP,
    });
    let program = Sent::Stage(Stage::Program {
        turn: Turn::First,
        table: PROGRAM,
        bootstrap: Some(BOOTSTRAP),
    });
    let mut sent = sent();
    let log = sent.swap_remove(5).1;
    let hello = sent.swap_remove(1).1;
    // As it goes.
    assert_eq!(
        speakers(&[
            (7, 0, bootstrap),
            (7, 1, log),
            (7, 2, program),
            (7, 3, log),
            (8, 0, bootstrap)
        ]),
        [B, B, P, P, B]
    );
    // The program's first frame is lost: whose the next line is, nobody knows until it says so.
    assert_eq!(
        speakers(&[(7, 0, bootstrap), (7, 1, log), (7, 3, log), (7, 4, hello)]),
        [B, B, None, P]
    );
    // A gap in the program's own frames hides nobody else.
    assert_eq!(
        speakers(&[(7, 2, program), (7, 9, log), (7, 9, log)]),
        [P, P, P]
    );
    // Another start, whose first frame is lost, and a host that joins in the middle.
    assert_eq!(speakers(&[(7, 2, program), (8, 1, log)]), [P, None]);
    assert_eq!(speakers(&[(7, 9, log), (7, 10, hello)]), [None, P]);
    // The number goes back within a start's number: the chip lost its supply and counts anew.
    assert_eq!(speakers(&[(1, 9, program), (1, 2, log)]), [P, None]);
}

/// The program's `Stage` as another program made it from `README.md`, and one that knows no
/// table of the bootstrap.
#[test]
fn a_program_names_the_table_of_its_bootstrap_too() {
    let mut place = [0; PLACE];
    let mut said = |turn, bootstrap| {
        let stage = Sent::Stage(Stage::Program {
            turn,
            table: PROGRAM,
            bootstrap,
        });
        let frame = write_sent(&mut place, head(9), &stage).expect("it fits");
        let octets = hex(frame);
        let mut frame = frame;
        let mut receiver = Receiver::<PLACE>::new();
        let read = match receiver.next(&mut frame) {
            Some(Piece::Frame(frame)) => frame.sent(),
            other => panic!("{other:?}"),
        };
        assert_eq!(read, Ok(stage));
        octets
    };
    assert_eq!(
        said(Turn::First, Some(BOOTSTRAP)),
        "00041107090f020144332211c3a9015ec859ec7300"
    );
    assert_eq!(
        said(Turn::Again, Some(BOOTSTRAP)),
        "00041107090f020244332211c3a9015ee155436a00"
    );
    said(Turn::First, None);
}

/// No line of text is held for a frame that may come of it: the ROM's follow a frame's end at
/// once.
#[test]
fn a_text_s_beginning_is_no_frame_s() {
    for text in [&b"\r\nESP-ROM"[..], b"rst:0x3", b"OK", b"\n\n"] {
        assert!(!may_be_a_frame(text), "{text:?}");
    }
    let mut place = [0; PLACE];
    for (number, sent, _) in sent() {
        let frame = write_sent(&mut place, head(number), &sent).expect("it fits");
        for length in 1..frame.len() {
            assert!(may_be_a_frame(&frame[1..length]), "{sent:?}");
        }
    }
}

/// SOURCE: RFC 3720, B.4 (the CRC-32C of 32 octets of zeros and of ones).
#[test]
fn a_table_s_name_is_the_check_of_its_octets() {
    assert_eq!(Table::of(&[0; 32]), Table(0x8a91_36aa));
    assert_eq!(Table::of(&[0xff; 32]), Table(0x62a8_ab43));
}
