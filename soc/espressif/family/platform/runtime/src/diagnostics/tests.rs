use oer_protocols_host_link_line::Bare;
use oer_protocols_host_link_wire::CrashStack;
use oer_soc_espressif_family_contracts_platform::EndLog;

use super::*;
use crate::panic::{PanicDetails, previous_panic, tests::record};

/// A console with room for so many lines, and what they held.
pub(crate) struct Console {
    pub(crate) room: usize,
    pub(crate) said: Vec<String>,
}

impl EarlyLog for Console {
    fn line(&mut self, line: &EarlyLine) -> Written {
        if self.said.len() == self.room {
            return Written::Cut;
        }
        self.said
            .push(Bare::new(line.values()).unwrap().to_string());
        Written::Whole
    }
}

impl EndLog for Console {
    /// The start and how many addresses are said of its stack.
    fn crash_stack(&mut self, stack: &CrashStack<'_>) -> Written {
        if self.said.len() == self.room {
            return Written::Cut;
        }
        self.said
            .push(format!("{}: {}", stack.start, stack.found().count()));
        Written::Whole
    }
}

/// What a panic with `message` of the start 7 is told as.
fn told(interrupted: Option<u32>, message: Option<&str>, room: usize) -> (Vec<String>, Written) {
    let details = PanicDetails {
        file: "src/main.rs",
        line: 42,
        column: 7,
        message,
    };
    let mut panicked_ = previous_panic(&record(1, 7, &details).peek().unwrap()).unwrap();
    panicked_.in_interrupt = interrupted.is_some();
    panicked_.interrupted_pc = interrupted;
    let mut console = Console {
        room,
        said: Vec::new(),
    };
    let written = panicked(&mut console, &panicked_);
    (console.said, written)
}

#[test]
fn a_panic_is_told_with_its_start_its_place_and_its_message() {
    let (said, written) = told(None, Some("test panic"), 9);
    assert_eq!(said, ["7 1 src/main.rs 42 7 test panic"]);
    assert_eq!(written, Written::Whole);
    // An empty message is one, and one with values is said to be missing.
    assert_eq!(told(None, Some(""), 9).0, ["7 1 src/main.rs 42 7 "]);
    assert_eq!(told(None, None, 9).0, ["7 1 src/main.rs 42 7"]);
}

/// The record is cleared by this answer, so a line that was cut is never a whole one.
#[test]
fn a_panic_whose_line_was_cut_acknowledges_nothing() {
    assert_eq!(told(None, Some("test panic"), 0).1, Written::Cut);
    assert_eq!(told(None, None, 0).1, Written::Cut);
}

/// The longest file and the longest message have room.
#[test]
fn nothing_of_the_longest_panic_is_cut() {
    let (said, _) = told(None, Some(&"m".repeat(MESSAGE_BYTES)), 9);
    assert!(said[0].ends_with(&format!(" {}", "m".repeat(MESSAGE_BYTES))));
}

/// Both lines of a panic in an interrupt acknowledge its record, or none does.
#[test]
fn a_panic_in_an_interrupt_is_whole_with_both_its_lines() {
    let of = |room| told(Some(0x5001_23ab), Some("late"), room);
    let (said, written) = of(2);
    assert_eq!((said[1].as_str(), written), ("0x500123ab", Written::Whole));
    assert_eq!(of(1).1, Written::Cut);
    assert_eq!(of(0).1, Written::Cut);
}

#[test]
fn a_reset_s_cause_is_told_by_its_raw_code() {
    let line = reset_cause(oer_portable_machine_riscv::HartId::new(1), 0x3f);
    assert_eq!(Bare::new(line.values()).unwrap().to_string(), "1 0x3f");
}
