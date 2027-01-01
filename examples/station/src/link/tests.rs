//! The program over a station that a test plays.

use core::cell::RefCell;
use core::future::Future as _;
use core::pin::pin;
use core::task::{Context, Poll, Waker};

use oer::station::Failures;
use oer::station::{AirStands, BeaconsStand, StaDisconnectReason, StationFailure, Transition};
use oer::time::Clock as _;
use oer_portable_memory_hand_over::exchange::{Answering, Exchange};
use oer_portable_time_model::VirtualClock;

use super::*;

const LOST: StationFailure = StationFailure::Station(StaDisconnectReason::Lost);

fn at(link: LinkStands) -> Standing {
    Standing {
        link,
        transition: Transition::Unsaid,
        beacons: BeaconsStand::Open,
        air: AirStands::Open,
        failures: Failures::None,
    }
}

/// The station, whose part the test plays: the program is polled behind each word of it.
struct Station<'t, 'd, F> {
    program: &'t mut dyn FnMut() -> Poll<()>,
    connect: Answering<'d, (), ConnectEnd>,
    standing: Answering<'d, (), Standing>,
    clock: &'t VirtualClock,
    said: F,
}

impl<F: Fn() -> usize> Station<'_, '_, F> {
    /// Tell the program where the station stands, and give how many states it said for that.
    fn tells(&mut self, link: LinkStands) -> usize {
        let before = (self.said)();
        self.standing.try_next().expect("asked").give(at(link));
        assert!((self.program)().is_pending());
        (self.said)() - before
    }

    /// Answer the Connect, which waits, and give how many states the program said for that.
    fn answers(&mut self, end: Connected) -> usize {
        let before = (self.said)();
        self.connect.try_next().expect("asked").give(Ok(end));
        assert!((self.program)().is_pending());
        (self.said)() - before
    }

    /// The program's rest, in which it asks for nothing.
    fn rests(&mut self) {
        self.passes(REST.saturating_sub(Duration::from_millis(1)));
        assert!(self.connect.try_next().is_none(), "too soon");
        self.passes(Duration::from_millis(1));
    }

    fn passes(&mut self, time: Duration) {
        self.clock.advance(time).unwrap();
        assert!((self.program)().is_pending());
    }
}

fn played(plays: impl FnOnce(Station<'_, '_, &dyn Fn() -> usize>)) {
    let (mut connect, mut standing) = (Exchange::new(), Exchange::new());
    let (asks_connect, connect) = connect.split();
    let (asks_standing, standing) = standing.split();
    let clock = VirtualClock::new();
    let said = RefCell::new(0);
    let mut program = pin!(stays(asks_connect, asks_standing, &clock, |_| {
        *said.borrow_mut() += 1;
    }));
    let mut poll = || {
        program
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
    };
    assert!(poll().is_pending());
    plays(Station {
        program: &mut poll,
        connect,
        standing,
        clock: &clock,
        said: &|| *said.borrow(),
    });
    // The station's ends are gone, and so is what the program is for.
    assert!(poll().is_ready());
}

/// The router is away for an hour. The station says once that it is given up, for it stays so; the program says of each round
/// why it came to nothing, and asks for the next one behind its rest and not before.
#[test]
fn a_router_that_is_away_ends_nothing() {
    played(|mut station| {
        for round in 0..150 {
            station.passes(Duration::from_secs(14));
            assert_eq!(station.answers(Connected::GivenUp(LOST)), 1, "{round}");
            if round == 0 {
                assert_eq!(station.tells(LinkStands::GivenUp(LOST)), 0);
            }
            station.rests();
        }
        assert_eq!(station.answers(Connected::Replaced), 0, "it asks still");
    });
}

/// A link that stood and is lost: the station seeks it by itself, and the program only says so. Once the station is given up,
/// which no Connect answers, the program asks again.
#[test]
fn a_link_that_is_lost_for_good_is_asked_for_again() {
    played(|mut station| {
        assert_eq!(station.answers(Connected::Replaced), 0);
        let again = station.clock.now();
        let lost = LinkStands::Interrupted { why: LOST, again };
        assert_eq!(station.tells(lost), 1);
        station.passes(REST);
        assert!(station.connect.try_next().is_none(), "the station seeks it");
        assert_eq!(station.tells(LinkStands::GivenUp(LOST)), 1);
        station.rests();
        assert_eq!(station.answers(Connected::Replaced), 0);
    });
}

/// A wrong password is told as one, by whichever side saw it. An access point that ends a link for another reason has not
/// refused the password.
#[test]
fn a_wrong_password_is_told_as_one() {
    let ended = |reason_code| StationFailure::Station(StaDisconnectReason::Peer { reason_code });
    let password = text!("the password was not taken");
    let handshake = StationFailure::Station(StaDisconnectReason::HandshakeFailed);
    assert_eq!(word(handshake), password);
    assert_eq!(
        word(ended(ReasonCode::FOUR_WAY_HANDSHAKE_TIMEOUT)),
        password
    );
    assert_ne!(word(ended(ReasonCode::DEAUTH_LEAVING)), password);
}
