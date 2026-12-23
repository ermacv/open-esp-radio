extern crate std;

use std::collections::VecDeque;
use std::vec;
use std::vec::Vec;

use super::*;

/// A wire with room for `room` frames of the host's.
#[derive(Default)]
struct Queues {
    room: usize,
    given: Vec<Vec<u8>>,
    waiting: VecDeque<Frame>,
}

impl Wire for Queues {
    fn give(&mut self, frame: &Frame) -> Handed {
        if self.given.len() == self.room {
            return Handed::Full;
        }
        self.given.push(frame.octets().to_vec());
        Handed::Taken
    }

    fn take(&mut self, place: &mut Frame) -> Came {
        match self.waiting.pop_front() {
            Some(frame) => {
                *place = frame;
                Came::Frame
            }
            None => Came::Nothing,
        }
    }
}

fn carrier(room: usize) -> Carrier<Queues> {
    Carrier::new(Queues {
        room,
        ..Queues::default()
    })
}

/// A frame of `length` octets that differ.
fn octets(length: usize) -> Vec<u8> {
    (0..length)
        .map(|at| u8::try_from(at % 251).unwrap())
        .collect()
}

/// Lengths around each border of a part and of a frame.
const LENGTHS: [usize; 8] = [
    1,
    60,
    PART - 1,
    PART,
    PART + 1,
    2 * PART,
    2 * PART + 1,
    MAX_FRAME,
];

#[test]
fn a_frame_given_in_parts_reaches_the_wire_whole() {
    let mut carrier = carrier(LENGTHS.len());
    for length in LENGTHS {
        assert_eq!(parts(&octets(length)).count(), length.div_ceil(PART));
        for part in parts(&octets(length)) {
            assert_eq!(carrier.give(Give(part)), Given::Taken);
        }
    }
    let expected: Vec<_> = LENGTHS.map(octets).into();
    assert_eq!(carrier.wire.given, expected);
}

#[test]
fn a_frame_of_the_device_s_is_taken_in_parts_and_in_order() {
    let mut carrier = carrier(0);
    for length in LENGTHS {
        let mut frame = Frame::EMPTY;
        frame.of(length).unwrap().copy_from_slice(&octets(length));
        carrier.wire.waiting.push_back(frame);
    }
    for length in LENGTHS {
        let mut whole = Vec::new();
        loop {
            let Taken(Some(part)) = carrier.take(Take) else {
                panic!("a part of {length}");
            };
            assert_eq!(usize::from(part.before), whole.len());
            whole.extend_from_slice(&part.octets);
            if part.rest == Rest::None {
                break;
            }
        }
        assert_eq!(whole, octets(length));
    }
    assert_eq!(carrier.take(Take), Taken(None));
}

/// A wire without room refuses the last part, and takes the same one later: the
/// frame is given once.
#[test]
fn a_full_wire_takes_the_last_part_again() {
    let mut carrier = carrier(0);
    let frame = octets(700);
    let [first, last] = parts(&frame).collect::<Vec<_>>().try_into().unwrap();
    assert_eq!(carrier.give(Give(first)), Given::Taken);
    for _ in 0..2 {
        assert_eq!(carrier.give(Give(last.clone())), Given::Full);
    }
    carrier.wire.room = 1;
    assert_eq!(carrier.give(Give(last)), Given::Taken);
    assert_eq!(carrier.wire.given, [frame]);
}

#[test]
fn a_part_out_of_its_place_is_refused_and_a_first_one_begins_anew() {
    let mut carrier = carrier(1);
    let [first, second, third] = parts(&octets(MAX_FRAME))
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    let gap = |before| Given::Gap { before };
    assert_eq!(carrier.give(Give(second.clone())), gap(0));
    assert_eq!(carrier.give(Give(first.clone())), Given::Taken);
    assert_eq!(carrier.give(Give(third.clone())), gap(512));
    // What came of a frame ends with the next one's first part.
    for part in [first, second, third.clone()] {
        assert_eq!(carrier.give(Give(part)), Given::Taken);
    }
    assert_eq!(carrier.wire.given, [octets(MAX_FRAME)]);
    assert_eq!(carrier.give(Give(third)), gap(0));
}

#[test]
fn a_frame_past_the_longest_is_refused() {
    let mut carrier = carrier(1);
    let answers: Vec<_> = parts(&vec![7; MAX_FRAME + 1])
        .map(|part| carrier.give(Give(part)))
        .collect();
    assert_eq!(answers, [Given::Taken, Given::Taken, Given::TooLong]);
    assert!(carrier.wire.given.is_empty());
    let mut frame = Frame::EMPTY;
    assert!(frame.of(MAX_FRAME + 1).is_none());
}

/// The largest part and its answers fit a message.
#[test]
fn a_whole_part_fits_a_message() {
    let part = parts(&octets(MAX_FRAME)).nth(1).unwrap();
    assert_eq!(part.octets.len(), PART);
    let mut buffer = [0; 2 * oer_protocols_hil_protocol::MAX_POSTCARD_BYTES];
    let taken = postcard::to_slice(&Taken(Some(part)), &mut buffer).unwrap();
    assert!(taken.len() <= oer_protocols_hil_protocol::MAX_POSTCARD_BYTES);
}
