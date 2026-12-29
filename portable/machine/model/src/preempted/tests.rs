use alloc::vec::Vec;
use core::cell::RefCell;

use oer_portable_machine_mmio::Instance;

use super::*;
use crate::{AsWritten, Offset, Unmarked, Width};

struct Block;
impl Instance for Block {
    const BASE: usize = 0x6000_0000;
    const BYTES: usize = 8;
}

type Log = JournalLog<AsWritten, Unmarked>;

/// Writes down what the block's first word held at each moment, and stores into the second at one.
struct Handler<'l> {
    log: &'l Log,
    at: usize,
    found: RefCell<Vec<u32>>,
}

impl Preempts for Handler<'_> {
    fn comes(&self, moment: usize) {
        let memory = self.log.memory::<Block>();
        let word = self.log.sample_at(memory, Offset::new(0), Width::Word);
        self.found.borrow_mut().push(word);
        assert_eq!(self.found.borrow().len(), moment + 1);
        if moment == self.at {
            Hook::store(self.log, memory, 4, 9);
        }
    }
}

/// Each access stands in the journal as somebody comes behind it, a step beside the journal is a moment too, and what
/// the handler does the run finds. Nothing comes behind the handler's own accesses.
#[test]
fn somebody_comes_behind_each_step_and_the_run_finds_what_was_done() {
    let mut found = Vec::new();
    let moments = every_moment(|at| {
        let log = Log::new(AsWritten);
        let handler = Handler {
            log: &log,
            at,
            found: RefCell::default(),
        };
        let run = Preempted::new(&log, &handler);
        let memory = run.memory::<Block>();
        run.store(memory, 0, 1);
        run.fence(Fence::All);
        run.step();
        run.store_byte(memory, 0, 2);
        found.push(run.load(memory, 4));
        run.load_byte(memory, 0);
        assert_eq!(*handler.found.borrow(), [1, 1, 1, 2, 2, 2]);
        run.made()
    });
    assert_eq!(moments, 6);
    // The run for the moment behind the last step, in which nobody did anything, among them.
    assert_eq!(found, [9, 9, 9, 9, 0, 0, 0]);
}

#[test]
#[should_panic(expected = "the run made no step")]
fn a_run_without_a_step_shows_nothing() {
    every_moment(|_| 0);
}

#[test]
#[should_panic(expected = "the run has no end")]
fn a_run_that_grows_with_its_moment_ends() {
    every_moment(|moment| moment + 1);
}
