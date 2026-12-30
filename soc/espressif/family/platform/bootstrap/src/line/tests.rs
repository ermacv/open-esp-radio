use std::vec::Vec;

use oer_portable_time_model::VirtualClock;
use oer_portable_time_values::Duration;
use oer_protocols_host_link_line::early_line;

use super::*;

/// A writer that keeps what it is given: whether the line ends the start, who says it, and when.
#[derive(Default)]
struct Kept {
    said: Vec<(bool, Stage, Stamp)>,
    /// How many of the next records find no room.
    cut: usize,
}

impl Kept {
    fn keep(&mut self, ends: bool, stage: Stage, at: Stamp) -> Written {
        self.said.push((ends, stage, at));
        match self.cut.checked_sub(1) {
            Some(left) => {
                self.cut = left;
                Written::Cut
            }
            None => Written::Whole,
        }
    }
}

impl EarlyFrames for &mut Kept {
    fn line(&mut self, stage: Stage, at: Stamp, _: &EarlyLine) -> Written {
        self.keep(false, stage, at)
    }
    fn last(&mut self, stage: Stage, at: Stamp, _: &EarlyLine) -> Written {
        self.keep(true, stage, at)
    }
    fn before(&self) -> Before {
        Before {
            next: u16::try_from(self.said.len()).unwrap(),
            lost: 0,
        }
    }
}

/// How far each reading of the clock moves it, in microseconds: a wait of a second is twenty of them, for a reading costs
/// Miri milliseconds.
const READING: u32 = 50_000;

/// The boot's time from the counter's zero.
struct FromZero<'a>(&'a VirtualClock);

impl Clock<Boot> for FromZero<'_> {
    fn now(&self) -> BootInstant {
        BootInstant::from_micros(
            self.0
                .advance(Duration::from_micros(READING.into()))
                .unwrap()
                .as_micros(),
        )
    }
}

#[test]
fn each_line_has_the_boot_s_time_and_the_name_of_the_bootstrap_s_texts() {
    let clock: VirtualClock = VirtualClock::new();
    let begins = clock.advance(Duration::from_micros(1)).unwrap().as_micros();
    let clock = FromZero(&clock);
    let mut kept = Kept::default();
    let mut console = Console::new(&mut kept, Some(&clock), Table(9));
    let line = early_line!(Info, "up");
    assert_eq!(console.line(&line), Written::Whole);
    // What the program goes on from.
    assert_eq!(console.left(), (Table(9), Before { next: 1, lost: 0 }));
    assert_eq!(console.last(&line), LastLine::Again);
    let who = Stage::Bootstrap {
        turn: Turn::First,
        table: Table(9),
    };
    let at = |micros| Stamp::of_micros(begins + u64::from(micros));
    assert_eq!(
        kept.said,
        [(false, who, at(READING)), (true, who, at(2 * READING))]
    );
}

/// Who opens the console after a start has ended reads why within a second: the line comes each
/// second, with the name of its texts and with the time at which it is said.
#[test]
fn the_line_that_ends_a_start_is_said_each_second() {
    let clock: VirtualClock = VirtualClock::new();
    let clock = FromZero(&clock);
    let mut kept = Kept::default();
    let mut console = Console::new(&mut kept, Some(&clock), Table(9));
    let line = early_line!(Error, "failed");
    for _ in 0..3 {
        assert_eq!(console.last(&line), LastLine::Again);
    }
    let said: Vec<u32> = kept.said.iter().map(|(_, _, at)| at.0).collect();
    assert!(kept.said.iter().all(|(ends, ..)| *ends));
    let second = 1_000_000;
    // The reading that finds the second over, and the next line's own.
    for pair in said.windows(2) {
        assert_eq!(pair[1] - pair[0], second + READING);
    }
}

/// The counter's latch did not settle: that is what the start's one line says. It is tried until
/// it goes out, and no more: nobody knows when a second is over.
#[test]
fn without_a_clock_a_line_has_the_time_zero_and_is_said_until_it_goes_out() {
    let mut kept = Kept {
        cut: 2,
        ..Kept::default()
    };
    let mut console = Console::new(&mut kept, None::<&FromZero<'_>>, Table(9));
    let line = early_line!(Error, "failed");
    assert_eq!(console.last(&line), LastLine::Again);
    assert_eq!(console.last(&line), LastLine::Again);
    assert_eq!(console.last(&line), LastLine::Said);
    assert!(kept.said.iter().all(|(_, _, at)| *at == Stamp(0)));
}
