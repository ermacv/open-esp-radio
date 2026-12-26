use std::vec::Vec;

use oer_portable_time_model::VirtualClock;
use oer_portable_time_values::Duration;
use oer_protocols_host_link_line::early_line;

use super::*;

/// A writer that keeps what it is given: whether the line ends the start, who says it, and when.
#[derive(Default)]
struct Kept(Vec<(bool, Stage, Stamp)>);

impl EarlyFrames for &mut Kept {
    fn line(&mut self, stage: Stage, at: Stamp, _: &EarlyLine) -> Written {
        self.0.push((false, stage, at));
        Written::Whole
    }
    fn last(&mut self, stage: Stage, at: Stamp, _: &EarlyLine) -> Written {
        self.0.push((true, stage, at));
        Written::Whole
    }
    fn before(&self) -> Before {
        Before {
            next: u16::try_from(self.0.len()).unwrap(),
            lost: 0,
        }
    }
}

/// The boot's time from the counter's zero.
struct FromZero<'a>(&'a VirtualClock);

impl Clock<Boot> for FromZero<'_> {
    fn now(&self) -> BootInstant {
        BootInstant::from_micros(
            self.0
                .advance(Duration::from_micros(5))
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
    assert_eq!(console.last(&line), Written::Whole);
    // What the program goes on from.
    assert_eq!(console.left(), (Table(9), Before { next: 2, lost: 0 }));
    let who = Stage::Bootstrap {
        turn: Turn::First,
        table: Table(9),
    };
    let at = |micros| Stamp::of_micros(begins + micros);
    assert_eq!(kept.0, [(false, who, at(5)), (true, who, at(10))]);
}

/// The counter's latch did not settle: that is what the start's one line says.
#[test]
fn without_a_clock_a_line_has_the_time_zero() {
    let mut kept = Kept::default();
    let mut console = Console::new(&mut kept, None::<&FromZero<'_>>, Table(9));
    let _ = console.last(&early_line!(Error, "failed"));
    assert_eq!(kept.0[0].2, Stamp(0));
}
