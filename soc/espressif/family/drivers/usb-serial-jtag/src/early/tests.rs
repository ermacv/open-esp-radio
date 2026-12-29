//! The writer over the unit's model: what a record does with the room there is, and what it
//! leaves for the driver.

use std::vec::Vec;

use oer_portable_values_counter::Ticks;
use oer_protocols_host_link_line::early_line;
use oer_protocols_host_link_wire::{PLACE, Piece, Receiver, Table, Turn};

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

/// The chip's part, of which an early writer asks one thing: whether the bus clock is open.
struct Untouched(Option<()>);

impl ClocksAndReset for Untouched {
    type Open = ();
    fn found_open(&self) -> Option<()> {
        self.0
    }
    fn compare(&self) -> Option<()> {
        panic!("a record compares nothing")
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
        device: Device::new(block.pads(), Untouched(Some(()))),
    }
}

/// The writer of the start 7, before which nobody spoke.
fn early(block: Bench) -> Early<Place, Untouched, Thousand> {
    Early::new(parts(block), Speaks::alone(7))
}

/// Every octet that the host has read so far.
fn sent(block: Bench) -> Vec<u8> {
    block.host_reads();
    block.packets().concat()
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
            Sent::Stage(stage) => {
                std::format!("stage {:x} {:?}", stage.image().table.0, stage.turn())
            }
            Sent::Log(log) => std::format!("{} at {}: {:?}", log.lane.0, log.at.0, log.values),
            Sent::Lost(lost) => std::format!("{} lost {}", lost.lane.0, lost.lines),
            Sent::CrashStack(stack) => {
                std::format!("stack of {}: {}", stack.start, stack.found().count())
            }
            other => panic!("{other:?}"),
        };
        frames.push((frame.head.start, frame.head.number, said));
    }
    frames
}

fn said(frame: (u8, u16, &str)) -> (u8, u16, std::string::String) {
    (frame.0, frame.1, frame.2.into())
}

/// The first line stands behind who says it, in one packet; each frame begins and ends with a
/// zero, so what stood in the FIFO before is no part of it.
#[test]
fn the_first_line_is_told_with_its_stage() {
    let block = Bench::new();
    let mut early = early(block);
    let line = early_line!(Info, "up {}", 1_u8);
    assert_eq!(early.line(STAGE, Stamp(5), &line), Written::Whole);
    assert!(block.is_in_flight(), "the record went to the host");
    assert_eq!(sent(block).first(), Some(&0));
    // The next has no need of it.
    assert_eq!(early.line(STAGE, Stamp(6), &line), Written::Whole);
    assert_eq!(
        frames(&sent(block)),
        [
            said((7, 0, "stage 9 First")),
            said((7, 1, "0 at 5: [1, 1]")),
            said((7, 2, "0 at 6: [1, 1]")),
        ]
    );
}

/// What an exception left goes as a line does: behind who says it, and one that finds no room is
/// lost whole and told so.
#[test]
fn a_crash_s_stack_is_told_with_its_stage() {
    let block = Bench::new();
    let mut early = early(block);
    let addresses = [[1, 2, 3, 4]; 2];
    let stack = CrashStack::new(6, [1, 2, 3], &addresses, &[[5, 0]; 2]);
    assert_eq!(early.crash_stack(STAGE, &stack), Written::Whole);
    assert_eq!(
        frames(&sent(block)),
        [said((7, 0, "stage 9 First")), said((7, 1, "stack of 6: 2"))]
    );
}

/// A line that ends a start is told with who says it, whatever went out before.
#[test]
fn the_last_line_names_its_image_again() {
    let block = Bench::new();
    let mut early = early(block);
    let line = early_line!(Info, "up {}", 1_u8);
    assert_eq!(early.line(STAGE, Stamp(5), &line), Written::Whole);
    drop(sent(block));
    assert_eq!(early.last(STAGE, Stamp(6), &line), Written::Whole);
    assert_eq!(
        frames(&sent(block))[2..],
        [
            said((7, 2, "stage 9 Again")),
            said((7, 3, "0 at 6: [1, 1]"))
        ]
    );
}

/// A start has ended and nobody reads. Who opens the console then takes what the FIFO held, and
/// the next time that the line comes tells the image and the line, and no loss: what did not go
/// out was the same line.
#[test]
fn who_opens_the_console_late_reads_the_last_line_with_its_image() {
    let block = Bench::new();
    let mut early = early(block);
    let line = early_line!(Info, "up {}", 1_u8);
    let mut second = 0;
    while early.last(STAGE, Stamp(second), &line) == Written::Whole {
        second += 1;
    }
    assert_eq!(early.last(STAGE, Stamp(100), &line), Written::Cut);
    let heard = frames(&sent(block)).len();
    assert_eq!(early.last(STAGE, Stamp(101), &line), Written::Whole);
    // Two frames a line: every cut one has used its numbers up.
    let next = u16::try_from(second).unwrap() * 2 + 4;
    assert_eq!(
        frames(&sent(block))[heard..],
        [
            said((7, next, "stage 9 Again")),
            said((7, next + 1, "0 at 101: [1, 1]")),
        ]
    );
}

/// What was lost may be the frame that named the image. So behind a loss the next line that
/// finds room goes with the name again, then with how many were lost; its numbers show the gap,
/// and the first zero ends what of the lost ones went out.
#[test]
fn behind_a_loss_the_image_is_named_again_before_the_line() {
    let block = Bench::new();
    let mut early = early(block);
    let long = oer_protocols_host_link_line::Octets::<100>::of(&[b'x'; 100]);
    let long = early_line!(Info, "{}", long);
    let line = early_line!(Info, "up {}", 1_u8);
    assert_eq!(early.line(STAGE, Stamp(1), &long), Written::Cut);
    assert_eq!(early.line(STAGE, Stamp(2), &line), Written::Cut);
    let before = cycles_now();
    drop(sent(block));
    assert_eq!(early.line(STAGE, Stamp(3), &line), Written::Whole);
    assert!(
        cycles_now().wrapping_sub(before) < 1_000,
        "one wait at the most"
    );
    // The first `Stage` went out before the line that was cut. The two lines and the frames
    // before them have used their numbers up.
    assert_eq!(
        frames(&sent(block)),
        [
            said((7, 0, "stage 9 First")),
            said((7, 5, "stage 9 Again")),
            said((7, 6, "0 lost 2")),
            said((7, 7, "0 at 3: [1, 1]")),
        ]
    );
    let (_, _, before) = early.retire();
    assert_eq!(before, Before { next: 8, lost: 0 });
}

/// The program goes on in the bootstrap's sequence. Its first frame, which names it, finds no
/// room: the next line names it again and tells what both lost.
#[test]
fn the_next_image_goes_on_and_is_named_though_its_first_frame_is_lost() {
    let block = Bench::new();
    let mut bootstrap = early(block);
    let line = early_line!(Info, "up {}", 1_u8);
    while bootstrap.line(STAGE, Stamp(1), &line) == Written::Whole {}
    let before = bootstrap.before();
    assert_eq!(before.lost, 1);
    let behind = Speaks::behind(7, before);
    let mut program = Early::<_, _, Thousand>::new(parts(block), behind);
    assert_eq!(program.line(STAGE, Stamp(8), &line), Written::Cut);
    let heard = frames(&sent(block)).len();
    assert_eq!(program.line(STAGE, Stamp(9), &line), Written::Whole);
    // The line that was lost had a `Stage` and the bootstrap's loss before it.
    let next = before.next + 3;
    assert_eq!(
        frames(&sent(block))[heard..],
        [
            said((7, next, "stage 9 Again")),
            said((7, next + 1, "0 lost 2")),
            said((7, next + 2, "0 at 9: [1, 1]")),
        ]
    );
}

/// The host finds the board while the bootstrap speaks: the reset of the bus takes what lay
/// there and tells no room. The next record asks for it by an empty packet, so the line after
/// the host's reading goes out.
#[test]
fn a_record_after_a_bus_reset_finds_room_once_the_host_reads() {
    let block = Bench::new();
    let mut early = early(block);
    let line = early_line!(Info, "up {}", 1_u8);
    assert_eq!(early.line(STAGE, Stamp(1), &line), Written::Whole);
    block.host_resets_the_bus();
    assert_eq!(early.line(STAGE, Stamp(2), &line), Written::Cut);
    block.host_releases_the_bus();
    assert_eq!(early.line(STAGE, Stamp(3), &line), Written::Cut);
    block.host_reads();
    assert_eq!(early.line(STAGE, Stamp(4), &line), Written::Whole);
}

#[test]
fn a_line_that_finds_no_room_waits_the_console_s_patience_once() {
    let mut early = early(Bench::new());
    // The host never reads: after one packet the FIFO stays full.
    let long = oer_protocols_host_link_line::Octets::<100>::of(&[b'x'; 100]);
    let before = cycles_now();
    assert_eq!(
        early.line(STAGE, Stamp(1), &early_line!(Info, "{}", long)),
        Written::Cut,
        "a prefix acknowledges nothing"
    );
    let waited = cycles_now().wrapping_sub(before);
    assert!((1_000..1_000 + 3).contains(&waited), "{waited} cycles");
}

/// A record behind a shut bus clock reaches no word of the block and is told as lost by the next that goes out.
#[test]
fn a_record_behind_a_shut_clock_is_cut_and_counted() {
    let block = Bench::new();
    let shut = Parts {
        device: Device::new(block.pads(), Untouched(None)),
        ..parts(block)
    };
    let mut early: Early<Place, Untouched, Thousand> = Early::new(shut, Speaks::alone(7));
    let line = early_line!(Info, "unheard");
    assert_eq!(early.line(STAGE, Stamp::of_micros(0), &line), Written::Cut);
    assert!(sent(block).is_empty());
    assert_eq!(early.before().lost, 1);
}
