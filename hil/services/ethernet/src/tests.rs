extern crate std;

use std::collections::VecDeque;
use std::vec;
use std::vec::Vec;

use super::*;

/// A wire with places for `room` frames of the host's.
struct Queues {
    room: usize,
    coming: Frame,
    given: Vec<Vec<u8>>,
    waiting: VecDeque<Frame>,
}

impl Wire for Queues {
    fn coming(&mut self) -> Option<&mut Frame> {
        (self.given.len() < self.room).then_some(&mut self.coming)
    }

    fn give(&mut self) {
        self.given.push(self.coming.octets().to_vec());
        self.coming.clear();
    }

    fn going(&mut self) -> Option<&Frame> {
        self.waiting.front()
    }

    fn poll_going(&mut self, _: &mut Context<'_>) -> Poll<()> {
        if self.waiting.is_empty() {
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    }

    fn taken(&mut self) {
        self.waiting.pop_front();
    }
}

fn carrier(room: usize) -> Carrier<Queues> {
    Carrier::new(Queues {
        room,
        coming: Frame::EMPTY,
        given: Vec::new(),
        waiting: VecDeque::new(),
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
            let Some(part) = carrier.next_part() else {
                panic!("a part of {length}");
            };
            assert_eq!(usize::from(part.before), whole.len());
            whole.extend_from_slice(part.octets);
            if part.rest == Rest::None {
                break;
            }
        }
        assert_eq!(whole, octets(length));
    }
    assert_eq!(carrier.next_part(), None);
}

/// Who opens the stream anew was told nothing: a frame begins again, and one that was told whole
/// is not told twice.
#[test]
fn a_stream_opened_anew_tells_a_frame_from_its_first_part() {
    let mut carrier = carrier(0);
    for length in [700, 60] {
        let mut frame = Frame::EMPTY;
        frame.of(length).unwrap().copy_from_slice(&octets(length));
        carrier.wire.waiting.push_back(frame);
    }
    let mut next = |opens| {
        if opens {
            let serve::Opened::Stream(Opened) = carrier.frames(Frames) else {
                panic!("it opens always");
            };
        }
        let part = carrier.next_part().unwrap();
        (part.before, part.octets.len())
    };
    assert_eq!(next(true), (0, 512));
    assert_eq!(next(true), (0, 512));
    assert_eq!(next(false), (512, 188));
    assert_eq!(next(true), (0, 60));
}

/// The last part is told from where the frame lies, so the frame goes at the next look alone.
#[test]
fn a_frame_stays_in_its_place_until_the_next_look() {
    let mut carrier = carrier(0);
    let mut frame = Frame::EMPTY;
    frame.of(60).unwrap().copy_from_slice(&octets(60));
    carrier.wire.waiting.push_back(frame);
    let lies = carrier.wire.waiting[0].octets().as_ptr();
    let Some(part) = carrier.next_part() else {
        panic!("the frame")
    };
    assert_eq!((part.octets.as_ptr(), part.rest), (lies, Rest::None));
    assert_eq!(carrier.wire.waiting.len(), 1);
    let mut cx = Context::from_waker(core::task::Waker::noop());
    assert!(carrier.poll_part(&mut cx).is_pending());
    assert!(carrier.wire.waiting.is_empty());
}

/// A wire without a place refuses a frame at its first part, and takes the whole frame later.
#[test]
fn a_full_wire_refuses_the_first_part_and_takes_the_frame_later() {
    let mut carrier = carrier(0);
    let frame = octets(700);
    let [first, last] = parts(&frame).collect::<Vec<_>>().try_into().unwrap();
    for _ in 0..2 {
        assert_eq!(carrier.give(Give(first)), Given::Full);
    }
    // No part of a frame came, so what follows one does not either.
    assert_eq!(carrier.give(Give(last)), Given::Gap { before: 0 });
    carrier.wire.room = 1;
    for part in [first, last] {
        assert_eq!(carrier.give(Give(part)), Given::Taken);
    }
    assert_eq!(carrier.wire.given, [frame]);
}

#[test]
fn a_part_out_of_its_place_is_refused_and_a_first_one_begins_anew() {
    let mut carrier = carrier(2);
    let frame = octets(MAX_FRAME);
    let [first, second, third] = parts(&frame).collect::<Vec<_>>().try_into().unwrap();
    let gap = |before| Given::Gap { before };
    assert_eq!(carrier.give(Give(second)), gap(0));
    assert_eq!(carrier.give(Give(first)), Given::Taken);
    assert_eq!(carrier.give(Give(third)), gap(512));
    // What came of a frame ends with the next one's first part.
    for part in [first, second, third] {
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

/// The largest part fits a message.
#[test]
fn a_whole_part_fits_a_message() {
    let frame = octets(MAX_FRAME);
    let part = parts(&frame).nth(1).unwrap();
    assert_eq!(part.octets.len(), PART);
    let mut buffer = [0; 2 * oer_protocols_host_link_wire::MAX_PAYLOAD];
    let taken = postcard::to_slice(&part, &mut buffer).unwrap();
    assert!(taken.len() <= oer_protocols_host_link_wire::MAX_PAYLOAD);
}
