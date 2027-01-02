//! The program over a station that a test plays.

use core::cell::RefCell;
use core::future::Future as _;
use core::pin::pin;
use core::task::{Context, Poll, Waker};

use oer::station::{
    AirStands, BeaconsStand, Channel, ChannelWidth, Failures, HeDemand, Link, LinkSecurity,
    PhyFormat, StaPhyRequest, StaSecurity, Standing, Transition, Width,
};
use oer::time::Clock as _;
use oer_portable_memory_hand_over::exchange::{Answering, Exchange};
use oer_portable_time_model::VirtualClock;
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_core_controller::station::StationRefusal;
use oer_protocols_ieee80211_core_upper_mac::phy_mode::PhyMode;
use oer_protocols_ieee80211_testing_model::ModelCaps;
use oer_protocols_ieee80211_wire::address::Bssid;
use oer_protocols_ieee80211_wire::channel::Band;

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
struct Played<'t, 'd, F> {
    program: &'t mut dyn FnMut() -> Poll<()>,
    connect: Answering<'d, StaProfile<ModelCaps>, Result<Connected, StationRefusal>>,
    standing: Answering<'d, (), Standing>,
    clock: &'t VirtualClock,
    said: F,
}

impl<F: Fn() -> Vec<LinkStands>> Played<'_, '_, F> {
    /// Tell the program where the station stands, and give what it said for that.
    fn tells(&mut self, link: LinkStands) -> Vec<LinkStands> {
        self.standing.try_next().expect("asked").give(at(link));
        assert!((self.program)().is_pending());
        (self.said)()
    }

    /// Answer the Connect, which waits with the program's network, and give what the program said for that.
    fn answers(&mut self, end: Connected) -> Vec<LinkStands> {
        let asked = self.connect.try_next().expect("asked");
        assert!(asked.look(|network| network.ssid == b"home"));
        asked.give(Ok(end));
        assert!((self.program)().is_pending());
        (self.said)()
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

fn link() -> Link {
    Link {
        bssid: Bssid::new(IndividualAddress::new(Eui48::new([2, 0, 0, 0, 0, 1])).unwrap()).unwrap(),
        channel: Channel::new(Band::Ghz2_4, 6, ChannelWidth::Mhz20).unwrap(),
        phy: PhyMode::NON_HT,
        demand: HeDemand::Met,
        security: LinkSecurity::Open,
    }
}

fn played(plays: impl FnOnce(Played<'_, '_, &dyn Fn() -> Vec<LinkStands>>)) {
    let (mut connect, mut disconnect, mut standing) =
        (Exchange::new(), Exchange::new(), Exchange::new());
    let (asks_connect, connect) = connect.split();
    let (asks_disconnect, _disconnect) = disconnect.split();
    let (asks_standing, standing) = standing.split();
    let mut station = Station::new(asks_connect, asks_disconnect);
    let mut watch = StationWatch::new(asks_standing);
    let network = StaProfile {
        ssid: heapless::Vec::from_slice(b"home").unwrap(),
        security: StaSecurity::Open,
        phy: StaPhyRequest::new(PhyFormat::NonHt.set(), Width::Mhz20).unwrap(),
    };
    let clock = VirtualClock::new();
    let said = RefCell::new(Vec::new());
    let mut program = pin!(stays(
        &mut station,
        &mut watch,
        &network,
        &clock,
        |stands| said.borrow_mut().push(*stands)
    ));
    let mut poll = || {
        program
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
    };
    assert!(poll().is_pending());
    plays(Played {
        program: &mut poll,
        connect,
        standing,
        clock: &clock,
        said: &|| said.take(),
    });
    // The station's ends are gone, and so is what the program is for.
    assert!(poll().is_ready());
}

/// The router is away for an hour. The program says of each round why it came to nothing, by the answer to its Connect, and
/// asks for the next one behind its rest and not before. The watch's word of the round before, which comes with the next
/// Connect, ends nothing and is not said again.
#[test]
fn a_router_that_is_away_ends_nothing() {
    played(|mut station| {
        let given_up = LinkStands::GivenUp(LOST);
        for round in 0..150 {
            station.passes(Duration::from_secs(14));
            assert_eq!(station.answers(Connected::GivenUp(LOST)), [given_up]);
            station.rests();
            if round == 0 {
                assert_eq!(station.tells(given_up), []);
            }
        }
        assert_eq!(station.answers(Connected::Linked(link())), []);
        let linked = LinkStands::Linked(link());
        assert_eq!(station.tells(linked), [linked], "it asked still");
    });
}

/// A link that stood and is lost: the station seeks it by itself, and the program only says so. Once the station is given up,
/// which no Connect answers, the program asks again.
#[test]
fn a_link_that_is_lost_for_good_is_asked_for_again() {
    played(|mut station| {
        assert_eq!(station.answers(Connected::Linked(link())), []);
        let again = station.clock.now();
        let lost = LinkStands::Interrupted { why: LOST, again };
        assert_eq!(station.tells(lost), [lost]);
        station.passes(REST);
        assert!(station.connect.try_next().is_none(), "the station seeks it");
        let given_up = LinkStands::GivenUp(LOST);
        assert_eq!(station.tells(given_up), [given_up]);
        station.rests();
        assert_eq!(station.answers(Connected::Linked(link())), []);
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
