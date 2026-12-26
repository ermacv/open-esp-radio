//! The writer over the unit's model: what a record does with the room there is, and what it
//! leaves for the driver.

use std::vec::Vec;

use oer_ip_espressif_usb_serial_jtag_block::Wiring;
use oer_portable_values_counter::Ticks;
use oer_protocols_host_link_line::early_line;
use oer_protocols_host_link_wire::{Piece, Receiver, Table, Turn};

use super::*;
use crate::bench::{Bench, Place};

std::thread_local! {
    /// The test thread's cycle counter: each sample advances it by one.
    static CYCLE: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// The cycles this thread's counter has given so far.
fn cycles_now() -> u32 {
    CYCLE.with(std::cell::Cell::get)
}

struct Thousand;

impl Waits for Thousand {
    type Counter = ();
    const PATIENCE: Patience<()> = Patience::cycles(Ticks::new(1_000));

    fn cycles() -> Reading<()> {
        CYCLE.with(|cycle| {
            let now = cycle.get();
            cycle.set(now.wrapping_add(1));
            Reading::new(now)
        })
    }
}

/// The chip's part, which an early writer never reaches.
struct Untouched;

impl ClocksAndReset for Untouched {
    fn compare(&self) -> Found {
        panic!("a record asks nothing of the chip")
    }
    fn open(&mut self) {
        panic!("a record opens nothing")
    }
    fn reset(&mut self) {
        panic!("a record resets nothing")
    }
    fn close(&mut self) {
        panic!("a record closes nothing")
    }
}

fn parts(block: Bench) -> Parts<Place, Untouched> {
    Parts {
        fifo: block.fifo(),
        handler: block.handler(),
        device: Device::new(Wiring::new(block.pads()), Untouched),
    }
}

fn early(block: Bench) -> Early<Place, Untouched, Thousand, Plain> {
    Early::plain(parts(block))
}

/// The writer of the start 7.
fn framed(block: Bench) -> Early<Place, Untouched, Thousand, Framed> {
    Early::framed(parts(block), 7)
}

fn sent(block: Bench) -> Vec<u8> {
    block.host_reads();
    block.packets().concat()
}

#[test]
fn the_early_writer_writes_and_hands_the_record_over() {
    let block = Bench::new();
    let mut early = early(block);
    assert_eq!(early.text(b"OER_BOOT bootstrap=START\r\n"), Written::Whole);
    assert!(block.is_in_flight(), "the record went to the host");
    assert_eq!(sent(block), b"OER_BOOT bootstrap=START\r\n");
}

/// The host finds the board while the bootstrap prints: the reset of the bus takes what lay
/// there and tells no room. The next record asks for it by an empty packet, so the line after
/// the host's reading goes out.
#[test]
fn a_record_after_a_bus_reset_finds_room_once_the_host_reads() {
    let block = Bench::new();
    let mut early = early(block);
    assert_eq!(early.text(b"before"), Written::Whole);
    block.host_resets_the_bus();
    assert_eq!(early.text(b"during"), Written::Cut);
    block.host_releases_the_bus();
    assert_eq!(early.text(b"unread"), Written::Cut);
    block.host_reads();
    assert_eq!(early.text(b"after"), Written::Whole);
    block.host_reads();
    assert_eq!(block.packets(), [Vec::new(), b"after".to_vec()]);
}

#[test]
fn what_finds_no_room_is_dropped_after_the_wait() {
    let block = Bench::new();
    let mut early = early(block);
    // The host never reads: after one packet the FIFO stays full.
    let record = [b'x'; 100];
    let before = cycles_now();
    assert_eq!(
        early.text(&record),
        Written::Cut,
        "a prefix acknowledges nothing"
    );
    let waited = cycles_now().wrapping_sub(before);
    assert!(
        (1_000..1_000 + 3).contains(&waited),
        "the record waited the console's patience once: {waited} cycles"
    );
    assert_eq!(block.in_fifo().len(), 64, "the FIFO took what fit");
}

const STAGE: Stage = Stage::Program {
    turn: Turn::First,
    table: Table(9),
    bootstrap: None,
};

/// The frames in `octets`: the start and the number of each, and what it says in short.
fn frames(mut octets: &[u8]) -> Vec<(u8, u16, std::string::String)> {
    let mut receiver = Receiver::<PLACE>::new();
    let mut frames = Vec::new();
    while let Some(piece) = receiver.next(&mut octets) {
        let Piece::Frame(frame) = piece else { continue };
        let said = match frame.sent().unwrap() {
            Sent::Stage(stage) => std::format!("stage {:x}", stage.image().table.0),
            Sent::Log(log) => std::format!("{} at {}: {:?}", log.lane.0, log.at.0, log.values),
            Sent::Lost(lost) => std::format!("{} lost {}", lost.lane.0, lost.lines),
            other => panic!("{other:?}"),
        };
        frames.push((frame.head.start, frame.head.number, said));
    }
    frames
}

fn said(frame: (u8, u16, &str)) -> (u8, u16, std::string::String) {
    (frame.0, frame.1, frame.2.into())
}

/// The first line stands behind who says it, in one packet; each begins and ends with a zero, so
/// what stood in the FIFO before is no part of it.
#[test]
fn a_program_s_first_line_is_told_with_its_stage() {
    let block = Bench::new();
    let mut early = framed(block);
    let line = early_line!(Info, "up {}", 1_u8);
    assert_eq!(early.first(STAGE, Stamp(5), &line), Written::Whole);
    assert_eq!(
        early.line(Stamp(6), &line),
        Written::Cut,
        "the host reads nothing"
    );
    let octets = sent(block);
    assert_eq!((octets.first(), octets.last().is_some()), (Some(&0), true));
    assert_eq!(
        frames(&octets),
        [said((7, 0, "stage 9")), said((7, 1, "0 at 5: [1, 1]"))]
    );
}

/// A line that found no room is told of behind the next that does, and its number shows the gap.
/// What of it went out is ended by the next frame's zero.
#[test]
fn a_lost_line_leaves_a_gap_and_is_told_of() {
    let block = Bench::new();
    let mut early = framed(block);
    let long = early_line!(
        Info,
        "{}",
        oer_protocols_host_link_line::Octets::<100>::of(&[b'x'; 100])
    );
    let line = early_line!(Info, "up {}", 1_u8);
    assert_eq!(early.line(Stamp(1), &long), Written::Cut);
    assert_eq!(early.line(Stamp(2), &line), Written::Cut);
    let mut octets = sent(block);
    assert!(!octets.is_empty(), "a part of the first went out");
    assert_eq!(early.line(Stamp(3), &line), Written::Whole);
    octets.extend(sent(block));
    let heard = frames(&octets);
    // The two lines, and the word of the first's loss before the second, have used theirs up.
    assert_eq!(
        heard,
        [said((7, 3, "0 lost 2")), said((7, 4, "0 at 3: [1, 1]"))]
    );
    let (_, _, before) = early.retire();
    assert_eq!(before, Before { next: 5, lost: 0 });
}

/// The link is told of the lines that nobody said were lost.
#[test]
fn a_loss_at_the_end_is_left_to_the_link() {
    let block = Bench::new();
    let mut early = framed(block);
    let line = early_line!(Info, "up {}", 1_u8);
    while early.line(Stamp(1), &line) == Written::Whole {}
    let (_, _, before) = early.retire();
    assert_eq!(before.lost, 1);
}
