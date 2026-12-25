use std::cell::RefCell;
use std::rc::Rc;
use std::vec::Vec;

use oer_portable_values_counter::{Reading, Ticks};

use super::{Fifo, FifoWriter, Patience, Tally};
use crate::{Note, Record, Topic, decode, record::MAX_PAYLOAD};

/// A FIFO that holds `room` bytes until the receiver empties it.
#[derive(Clone)]
struct Fake(Rc<RefCell<State>>);

#[derive(Default)]
struct State {
    room: usize,
    /// Polls of `has_room` so far, and the poll from which the receiver has
    /// emptied the FIFO (none: it never does).
    polls: std::cell::Cell<u32>,
    drains_at: Option<u32>,
    /// The cycle counter: each sample advances it by one cycle.
    cycle: std::cell::Cell<u32>,
    bytes: Vec<u8>,
    flushes: usize,
}

impl Fake {
    fn with_room(room: usize) -> Self {
        Self(Rc::new(RefCell::new(State {
            room,
            ..State::default()
        })))
    }

    /// The receiver reads everything and leaves `room` bytes of space.
    fn drain(&self, room: usize) -> Vec<u8> {
        let mut state = self.0.borrow_mut();
        state.room = room;
        core::mem::take(&mut state.bytes)
    }
}

impl Fifo for Fake {
    type Counter = Self;

    fn has_room(&self) -> bool {
        let state = self.0.borrow();
        state.polls.set(state.polls.get() + 1);
        if state.drains_at.is_some_and(|at| state.polls.get() >= at) {
            drop(state);
            let mut state = self.0.borrow_mut();
            state.bytes.clear();
            state.drains_at = None;
            state.room = 64;
            return true;
        }
        state.bytes.len() < state.room
    }

    fn push(&mut self, byte: u8) {
        self.0.borrow_mut().bytes.push(byte);
    }

    fn flush(&mut self) {
        self.0.borrow_mut().flushes += 1;
    }

    fn cycles(&self) -> Reading<Self> {
        let state = self.0.borrow();
        let now = state.cycle.get();
        state.cycle.set(now.wrapping_add(1));
        Reading::new(now)
    }
}

fn lines(bytes: &[u8]) -> Vec<Vec<u8>> {
    bytes
        .split(|&byte| byte == b'\n')
        .map(|line| line.strip_suffix(b"\r").unwrap_or(line))
        .filter(|line| !line.is_empty())
        .map(<[u8]>::to_vec)
        .collect()
}

fn decoded(line: &[u8]) -> (Topic, Vec<u32>) {
    let mut scratch = [0; MAX_PAYLOAD + 7];
    let Ok(Some((_, Record::Note(note)))) = decode(line, &mut scratch) else {
        panic!("the line is a note");
    };
    (note.topic, note.words().to_vec())
}

#[test]
fn a_note_that_fits_is_written_whole_and_flushed_once() {
    let fifo = Fake::with_room(4096);
    let mut tally = Tally::new();
    FifoWriter::new(fifo.clone(), &mut tally, Patience::NONE)
        .note(&Note::fatal_irq_pending(1, 2, 3, 4, 5, 6));
    assert_eq!(tally.lost(), 0);
    assert_eq!(fifo.0.borrow().flushes, 1);
    let written = fifo.drain(0);
    let lines = lines(&written);
    assert_eq!(lines.len(), 1);
    assert_eq!(decoded(&lines[0]).0, Topic::FatalIrqPending);
}

#[test]
fn a_full_fifo_drops_the_note_and_counts_every_byte() {
    let fifo = Fake::with_room(0);
    let mut tally = Tally::new();
    FifoWriter::new(fifo.clone(), &mut tally, Patience::NONE).note(&Note::fatal_start(1, 42));
    let counted = tally.lost();
    assert!(counted > 0);
    assert!(fifo.drain(0).is_empty());

    // The same note into a roomy FIFO is as long as the count says.
    let roomy = Fake::with_room(4096);
    FifoWriter::new(roomy.clone(), &mut Tally::new(), Patience::NONE)
        .note(&Note::fatal_start(1, 42));
    assert_eq!(roomy.drain(0).len(), counted as usize);
}

#[test]
fn a_note_is_written_in_parts_until_the_room_ends() {
    let fifo = Fake::with_room(20);
    let mut tally = Tally::new();
    FifoWriter::new(fifo.clone(), &mut tally, Patience::NONE)
        .note(&Note::fatal_irq_pending(1, 2, 3, 4, 5, 6));
    assert_eq!(fifo.drain(0).len(), 20);
    assert!(tally.lost() > 0);
}

#[test]
fn the_loss_is_reported_before_the_next_note_and_then_cleared() {
    let fifo = Fake::with_room(0);
    let mut tally = Tally::new();
    FifoWriter::new(fifo.clone(), &mut tally, Patience::NONE).note(&Note::fatal_start(1, 42));
    let counted = tally.lost();

    fifo.drain(4096);
    FifoWriter::new(fifo.clone(), &mut tally, Patience::NONE)
        .note(&Note::fatal_irq_pending(1, 2, 3, 4, 5, 6));
    assert_eq!(tally.lost(), 0);
    let written = fifo.drain(0);
    let lines = lines(&written);
    assert_eq!(lines.len(), 2);
    assert_eq!(decoded(&lines[0]), (Topic::DiagLost, std::vec![counted]));
    assert_eq!(decoded(&lines[1]).0, Topic::FatalIrqPending);
}

#[test]
fn a_report_that_did_not_fit_keeps_the_count() {
    let fifo = Fake::with_room(0);
    let mut tally = Tally::new();
    FifoWriter::new(fifo.clone(), &mut tally, Patience::NONE).note(&Note::fatal_start(1, 42));
    let counted = tally.lost();

    // Room for the start of the report only.
    fifo.drain(10);
    FifoWriter::new(fifo.clone(), &mut tally, Patience::NONE).note(&Note::fatal_start(1, 42));
    assert!(tally.lost() >= counted);
}

#[test]
fn text_is_flushed_and_its_loss_counted() {
    let fifo = Fake::with_room(5);
    let mut tally = Tally::new();
    FifoWriter::new(fifo.clone(), &mut tally, Patience::NONE).text(b"OER_BOOT bootstrap=START\r\n");
    assert_eq!(fifo.drain(0), b"OER_B");
    assert_eq!(tally.lost(), 21);
}

#[test]
fn a_writer_with_patience_gets_the_whole_note_when_room_appears_in_time() {
    let fifo = Fake::with_room(0);
    fifo.0.borrow_mut().drains_at = Some(500);
    let mut tally = Tally::new();
    FifoWriter::new(
        fifo.clone(),
        &mut tally,
        Patience::cycles(Ticks::new(1_000)),
    )
    .note(&Note::fatal_start(1, 42));
    assert_eq!(tally.lost(), 0);
    let written = fifo.drain(0);
    assert_eq!(decoded(&lines(&written)[0]).0, Topic::FatalStart);
}

#[test]
fn a_writer_with_patience_drops_and_counts_when_room_never_comes_and_stops_polling() {
    let fifo = Fake::with_room(0);
    let mut tally = Tally::new();
    FifoWriter::new(fifo.clone(), &mut tally, Patience::cycles(Ticks::new(100)))
        .note(&Note::fatal_irq_pending(1, 2, 3, 4, 5, 6));
    assert!(tally.lost() > 0);
    // The patience is per record: the polls of the one record are bounded
    // by its cycles (one sample a poll here) and the one after they were
    // spent, plus one plain check per byte.
    let polls = fifo.0.borrow().polls.get();
    assert!(polls <= 100 + 1 + tally.lost(), "{polls} polls");
}

#[test]
fn the_patience_counts_across_the_counter_s_wrap() {
    let fifo = Fake::with_room(0);
    fifo.0.borrow().cycle.set(u32::MAX - 10);
    let mut tally = Tally::new();
    let dropped = FifoWriter::new(fifo.clone(), &mut tally, Patience::cycles(Ticks::new(100)))
        .text(b"OER_BOOT\r\n");
    assert_eq!(dropped, 10);
    // The record waited its 100 cycles across the wrap, not 10 nor 2^32.
    let polls = fifo.0.borrow().polls.get();
    assert!((100..=100 + 1 + 10).contains(&polls), "{polls} polls");
}

#[test]
fn room_that_comes_as_the_patience_is_spent_is_taken() {
    // A sample a poll: the poll that sees 100 cycles spent is the 101st, and
    // it still asks for room before giving up.
    let fifo = Fake::with_room(0);
    fifo.0.borrow_mut().drains_at = Some(101);
    let mut tally = Tally::new();
    let dropped = FifoWriter::new(fifo.clone(), &mut tally, Patience::cycles(Ticks::new(100)))
        .text(b"OER\r\n");
    assert_eq!(dropped, 0);
    assert_eq!(fifo.drain(0), b"OER\r\n");
}

#[test]
fn a_patience_s_cycles_are_its_own() {
    assert_eq!(
        Patience::<Fake>::cycles(Ticks::new(800_000)).get(),
        Ticks::new(800_000)
    );
    assert_eq!(Patience::<Fake>::NONE.get(), Ticks::ZERO);
}

#[test]
fn a_writer_without_patience_never_waits() {
    let fifo = Fake::with_room(0);
    let mut tally = Tally::new();
    FifoWriter::new(fifo.clone(), &mut tally, Patience::NONE)
        .note(&Note::fatal_irq_pending(1, 2, 3, 4, 5, 6));
    // One check per byte of the note and no more, and no flush before the
    // final one.
    assert!(tally.lost() > 0);
    assert_eq!(fifo.0.borrow().polls.get(), tally.lost());
    assert_eq!(fifo.0.borrow().flushes, 1);
}

#[test]
fn a_record_reports_the_bytes_it_dropped_and_only_none_is_whole() {
    let mut tally = Tally::new();
    let full = Fake::with_room(5);
    let dropped = FifoWriter::new(full.clone(), &mut tally, Patience::NONE).text(b"OER_BOOT\r\n");
    assert_eq!(dropped, 5);
    assert_eq!(
        super::Written::of_dropped(dropped),
        super::Written::Partial { dropped: 5 }
    );
    assert!(!super::Written::of_dropped(dropped).is_whole());
    let mut tally = Tally::new();
    let roomy = Fake::with_room(64);
    let dropped =
        FifoWriter::new(roomy, &mut tally, Patience::NONE).note(&Note::fatal_start(1, 42));
    assert_eq!(dropped, 0);
    assert!(super::Written::of_dropped(dropped).is_whole());
}

/// The number that the line `line` carries.
fn number(line: &[u8]) -> u32 {
    let hex = core::str::from_utf8(&line[crate::PREFIX.len()..][..8]).expect("ASCII");
    u32::from_str_radix(hex, 16).expect("a number").swap_bytes()
}

/// One writer, one sequence: a note, the report of a loss and a panic each take the next number,
/// and what did not go out has used its own up, so that the host sees the gap.
#[test]
fn every_line_takes_the_next_number_and_a_lost_one_leaves_a_gap() {
    let panic = crate::PreviousPanic {
        hart: 0,
        in_interrupt: false,
        interrupted_pc: None,
        line: 1,
        column: 1,
        file: "valid.rs",
        message: None,
    };
    let mut tally = Tally::new();
    let fifo = Fake::with_room(4096);
    let mut writer = FifoWriter::new(fifo.clone(), &mut tally, Patience::NONE);
    writer.note(&Note::fatal_start(1, 42));
    assert_eq!(writer.previous_panic(&panic), Ok(0));
    let full = Fake::with_room(0);
    let mut writer = FifoWriter::new(full, &mut tally, Patience::NONE);
    assert_ne!(writer.previous_panic(&panic), Ok(0));
    let mut writer = FifoWriter::new(fifo.clone(), &mut tally, Patience::NONE);
    writer.note(&Note::fatal_start(1, 42));
    let written = fifo.drain(0);
    // The third is the panic that was lost, the fourth says so.
    let numbers = lines(&written)
        .iter()
        .map(|line| number(line))
        .collect::<Vec<_>>();
    assert_eq!(numbers, [0, 1, 3, 4]);
    assert_eq!(tally.number(), 5);
}

/// A panic whose texts are longer than a record's is refused before anything: no byte is
/// written and no number is used up, so the host sees no gap.
#[test]
fn a_panic_with_too_long_a_text_is_refused_and_takes_no_number() {
    let file = "x".repeat(49);
    let panic = crate::PreviousPanic {
        hart: 0,
        in_interrupt: false,
        interrupted_pc: None,
        line: 1,
        column: 1,
        file: &file,
        message: None,
    };
    let mut tally = Tally::new();
    let fifo = Fake::with_room(4096);
    assert_eq!(
        FifoWriter::new(fifo.clone(), &mut tally, Patience::NONE).previous_panic(&panic),
        Err(crate::PanicTextError::FileTooLong { bytes: 49 })
    );
    assert!(fifo.drain(0).is_empty());
    assert_eq!(tally, Tally::new());
}
