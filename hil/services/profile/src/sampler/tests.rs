extern crate std;

use core::cell::RefCell;
use core::task::Waker;
use std::{collections::VecDeque, vec::Vec};

use oer_protocols_host_link_wire::MAX_PAYLOAD;

use super::*;

/// A sampler whose ticks the test lays, and whose session ends when it says.
#[derive(Default)]
struct Fake {
    ticks: RefCell<VecDeque<u32>>,
    ended: Option<Account>,
    stops: u32,
}

struct Idle;
struct Runs;

impl Sampler for Fake {
    type Idle = Idle;
    type Runs = Runs;

    fn start(&mut self, idle: Idle, period: Duration) -> Result<Runs, Idle> {
        if period.is_zero() {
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

    fn waits(&self) -> usize {
        self.ticks.borrow().len()
    }

    fn poll_ticks(&mut self, _: &Runs, _: &mut Context<'_>) -> Poll<()> {
        if self.waits() >= MOST || self.ended.is_some() {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }

    fn tick(&self) -> Option<Tick> {
        self.ticks.borrow_mut().pop_front().map(tick)
    }
}

const fn tick(pc: u32) -> Tick {
    Tick {
        pc,
        caller: None,
        level: 0,
        beside: None,
    }
}

const ACCOUNT: Account = Account {
    ticks: 40,
    missed: 3,
    end: End::Stopped,
};
const START: Start = Start { period_micros: 250 };

/// The next event as the host reads it, once the stream has one.
fn told(served: &mut Served<Fake>) -> Option<(Vec<u32>, Session)> {
    let mut cx = Context::from_waker(Waker::noop());
    if served.poll_ticks(&mut cx).is_pending() {
        return None;
    }
    let mut buffer = [0; MAX_PAYLOAD];
    let event = postcard::to_slice(&served.next_ticks()?, &mut buffer).unwrap();
    let Told { ticks, session } = postcard::from_bytes(event).unwrap();
    Some((ticks.iter().map(|tick| tick.pc).collect(), session))
}

fn lay(served: &Served<Fake>, ticks: core::ops::Range<u32>) {
    served.sampler.ticks.borrow_mut().extend(ticks);
}

#[test]
fn a_session_s_ticks_are_all_told_before_its_account() {
    let mut served = Served::new(Fake::default(), Idle);
    assert_eq!(told(&mut served), None);
    assert_eq!(served.start(START), Opened::Stream(Started::Started));
    lay(&served, 0..29);
    assert_eq!(told(&mut served), None, "no event of its own for a few");
    lay(&served, 29..40);
    assert_eq!(told(&mut served), Some(((0..30).collect(), Session::Runs)));
    assert_eq!(told(&mut served), None);
    assert_eq!(served.stop(Stop), Stopping::Asked);
    assert_eq!(served.sampler.stops, 1);
    // The end comes with more ticks than one event holds.
    lay(&served, 40..70);
    served.sampler.ended = Some(ACCOUNT);
    assert_eq!(told(&mut served), Some(((30..60).collect(), Session::Runs)));
    let last = (60..70).collect();
    assert_eq!(told(&mut served), Some((last, Session::Ended(ACCOUNT))));
    assert_eq!(told(&mut served), None);
    assert_eq!(served.start(START), Opened::Stream(Started::Started));
}

#[test]
fn a_last_event_that_is_full_has_the_account_too() {
    let mut served = Served::new(Fake::default(), Idle);
    assert_eq!(served.start(START), Opened::Stream(Started::Started));
    lay(&served, 0..30);
    served.sampler.ended = Some(ACCOUNT);
    let all = (0..30).collect();
    assert_eq!(told(&mut served), Some((all, Session::Ended(ACCOUNT))));
    assert_eq!(told(&mut served), None);
}

/// Who starts while a session of another runs hears that, and is told that session to its end:
/// then the next start finds none.
#[test]
fn a_start_beside_a_session_opens_the_stream_of_that_one() {
    let mut served = Served::new(Fake::default(), Idle);
    assert_eq!(served.start(START), Opened::Stream(Started::Started));
    assert_eq!(served.start(START), Opened::Stream(Started::Runs));
    served.sampler.ended = Some(ACCOUNT);
    assert_eq!(served.start(START), Opened::Stream(Started::Runs));
    assert_eq!(
        told(&mut served),
        Some((Vec::new(), Session::Ended(ACCOUNT)))
    );
    assert_eq!(served.start(START), Opened::Stream(Started::Started));
}

#[test]
fn a_refused_period_opens_nothing_and_a_stop_of_nothing_changes_nothing() {
    let mut served = Served::new(Fake::default(), Idle);
    assert_eq!(served.stop(Stop), Stopping::NoSession);
    assert_eq!(
        served.start(Start { period_micros: 0 }),
        Opened::Nothing(Started::PeriodRefused)
    );
    assert_eq!(served.start(START), Opened::Stream(Started::Started));
}

#[test]
fn a_full_event_fits_one_frame() {
    let ticks = core::iter::repeat_n(
        Tick {
            pc: u32::MAX,
            caller: Some(u32::MAX),
            level: u8::MAX,
            beside: Some(u32::MAX),
        },
        MOST,
    )
    .collect();
    let told = Told {
        ticks,
        session: Session::Ended(Account {
            ticks: u32::MAX,
            missed: u32::MAX,
            end: End::RanOut,
        }),
    };
    let mut buffer = [0; 2 * MAX_PAYLOAD];
    let length = postcard::to_slice(&told, &mut buffer)
        .expect("twice the frame holds it")
        .len();
    assert!(length <= MAX_PAYLOAD, "{length}");
}
