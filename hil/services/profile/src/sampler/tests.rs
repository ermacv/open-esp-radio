extern crate std;

use std::{collections::VecDeque, vec::Vec};

use oer_protocols_hil_protocol::MAX_POSTCARD_BYTES;

use super::*;

/// A sampler whose ticks the test lays, and whose session ends when it says.
#[derive(Default)]
struct Fake {
    ticks: VecDeque<u32>,
    ended: Option<Account>,
    stops: u32,
}

struct Idle;
struct Runs;

impl Sampler for Fake {
    type Idle = Idle;
    type Runs = Runs;

    fn start(&mut self, idle: Idle, period_micros: u32) -> Result<Runs, Idle> {
        if period_micros == 0 {
            Err(idle)
        } else {
            Ok(Runs)
        }
    }

    fn stop(&mut self, runs: Runs) -> Runs {
        self.stops += 1;
        runs
    }

    fn ended(&mut self, runs: Runs) -> Result<(Account, Idle), Runs> {
        self.ended.take().map(|account| (account, Idle)).ok_or(runs)
    }

    fn tick(&mut self) -> Option<Tick> {
        self.ticks.pop_front().map(tick)
    }
}

const fn tick(pc: u32) -> Tick {
    Tick {
        pc,
        caller: None,
        level: 0,
    }
}

const ACCOUNT: Account = Account {
    ticks: 40,
    missed: 3,
    end: End::Stopped,
};
const START: Start = Start { period_micros: 250 };

fn taken(served: &mut Served<Fake>) -> (Vec<u32>, Session) {
    let Taken { ticks, session } = served.take(Take);
    (ticks.iter().map(|tick| tick.pc).collect(), session)
}

#[test]
fn a_session_s_ticks_are_all_told_before_its_account() {
    let mut served = Served::new(Fake::default(), Idle);
    assert_eq!(taken(&mut served), (Vec::new(), Session::None));
    assert_eq!(served.start(START), Started::Started);
    assert_eq!(served.start(START), Started::Runs);
    served.sampler.ticks.extend(0..3);
    assert_eq!(taken(&mut served), ((0..3).collect(), Session::Runs));
    assert_eq!(served.stop(Stop), Stopping::Asked);
    assert_eq!(served.sampler.stops, 1);
    // The end comes with more ticks than one answer holds.
    served.sampler.ticks.extend(3..40);
    served.sampler.ended = Some(ACCOUNT);
    assert_eq!(taken(&mut served), ((3..35).collect(), Session::Runs));
    assert_eq!(
        served.start(START),
        Started::Runs,
        "its account was not taken yet"
    );
    assert_eq!(
        taken(&mut served),
        ((35..40).collect(), Session::Ended(ACCOUNT))
    );
    assert_eq!(taken(&mut served), (Vec::new(), Session::None));
    assert_eq!(served.start(START), Started::Started);
}

#[test]
fn a_full_last_answer_is_followed_by_the_account_alone() {
    let mut served = Served::new(Fake::default(), Idle);
    assert_eq!(served.start(START), Started::Started);
    served.sampler.ticks.extend(0..32);
    served.sampler.ended = Some(ACCOUNT);
    assert_eq!(taken(&mut served), ((0..32).collect(), Session::Runs));
    assert_eq!(taken(&mut served), (Vec::new(), Session::Ended(ACCOUNT)));
}

#[test]
fn a_refused_period_and_a_stop_of_nothing_change_nothing() {
    let mut served = Served::new(Fake::default(), Idle);
    assert_eq!(served.stop(Stop), Stopping::NoSession);
    assert_eq!(
        served.start(Start { period_micros: 0 }),
        Started::PeriodRefused
    );
    assert_eq!(served.start(START), Started::Started);
}

#[test]
fn a_full_answer_fits_one_frame() {
    let ticks = core::iter::repeat_n(
        Tick {
            pc: u32::MAX,
            caller: Some(u32::MAX),
            level: u8::MAX,
        },
        MOST,
    )
    .collect();
    let taken = Taken {
        ticks,
        session: Session::Ended(Account {
            ticks: u32::MAX,
            missed: u32::MAX,
            end: End::RanOut,
        }),
    };
    let mut buffer = [0; 2 * MAX_POSTCARD_BYTES];
    let length = postcard::to_slice(&taken, &mut buffer)
        .expect("twice the frame holds it")
        .len();
    assert!(length <= MAX_POSTCARD_BYTES, "{length}");
}
