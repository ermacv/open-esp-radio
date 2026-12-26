use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::vec::Vec;

use super::*;

/// A FIFO that holds `room` bytes until the receiver empties it.
#[derive(Clone, Default)]
struct Fake(Rc<State>);

#[derive(Default)]
struct State {
    room: Cell<usize>,
    /// Pushes tried so far, and the poll from which the receiver has
    /// emptied the FIFO (none: it never does).
    polls: Cell<u32>,
    drains_at: Cell<Option<u32>>,
    /// The cycle counter: each sample advances it by one cycle.
    cycle: Cell<u32>,
    bytes: RefCell<Vec<u8>>,
    flushes: Cell<usize>,
}

impl Fake {
    fn with_room(room: usize) -> Self {
        let fifo = Self::default();
        fifo.0.room.set(room);
        fifo
    }

    fn record(&self, patience: u32) -> Record<Self> {
        Record::begin(self.clone(), Patience::cycles(Ticks::new(patience)))
    }
}

impl Fifo for Fake {
    type Counter = Self;

    fn push(&mut self, byte: u8) -> Result<(), Full> {
        self.0.polls.set(self.0.polls.get() + 1);
        if self
            .0
            .drains_at
            .get()
            .is_some_and(|at| self.0.polls.get() >= at)
        {
            self.0.drains_at.set(None);
            self.0.room.set(self.0.bytes.borrow().len() + 64);
        }
        if self.0.bytes.borrow().len() >= self.0.room.get() {
            return Err(Full);
        }
        self.0.bytes.borrow_mut().push(byte);
        Ok(())
    }

    fn flush(&mut self) {
        self.0.flushes.set(self.0.flushes.get() + 1);
    }

    fn cycles(&self) -> Reading<Self> {
        let now = self.0.cycle.get();
        self.0.cycle.set(now.wrapping_add(1));
        Reading::new(now)
    }
}

#[test]
fn a_record_that_fits_is_handed_over_once_at_its_end() {
    let fifo = Fake::with_room(64);
    let mut record = fifo.record(100);
    assert!(record.push(b"one ") && record.push(b"two"));
    assert_eq!(fifo.0.flushes.get(), 0);
    drop(record);
    assert_eq!(fifo.0.flushes.get(), 1);
    assert_eq!(*fifo.0.bytes.borrow(), b"one two");
}

#[test]
fn room_that_appears_in_time_takes_the_whole_record() {
    let fifo = Fake::with_room(0);
    fifo.0.drains_at.set(Some(500));
    assert!(fifo.record(1_000).push(b"late"));
    assert_eq!(*fifo.0.bytes.borrow(), b"late");
}

/// All parts of a record share one wait: what follows a spent one asks for room once and goes.
#[test]
fn a_record_waits_its_patience_once_and_nothing_goes_in_behind_a_hole() {
    let fifo = Fake::with_room(3);
    let mut record = fifo.record(100);
    assert!(!record.push(b"cut here"));
    let polls = fifo.0.polls.get();
    assert!((100..=100 + 6).contains(&polls), "{polls} polls");
    assert!(!record.push(b"behind"));
    assert_eq!(fifo.0.polls.get(), polls + 1);
    assert_eq!(*fifo.0.bytes.borrow(), b"cut");
}

#[test]
fn the_patience_counts_across_the_counter_s_wrap() {
    let fifo = Fake::with_room(0);
    fifo.0.cycle.set(u32::MAX - 10);
    assert!(!fifo.record(100).push(b"OER_BOOT\r\n"));
    // It waited its 100 cycles across the wrap, not 10 nor 2^32.
    let polls = fifo.0.polls.get();
    assert!((100..=100 + 2).contains(&polls), "{polls} polls");
}

#[test]
fn room_that_comes_as_the_patience_is_spent_is_taken() {
    // A sample a poll: the poll that sees 100 cycles spent is the 101st behind the first, and
    // it still asks for room before giving up.
    let fifo = Fake::with_room(0);
    fifo.0.drains_at.set(Some(101));
    assert!(fifo.record(100).push(b"OER\r\n"));
}
