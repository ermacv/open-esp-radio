//! Where the station and its address stand: the task that is told, and the console's answer of it.

use embassy_futures::select::{Either, select};
use oer::network::Eui48;
use oer::station::{
    self, BeaconRefusals, BeaconsStand, Failures, Link, LinkSecurity, StaDisconnectReason,
    StaSaeFailure, StationFailure,
};
use oer::time::{Clock, Instant};
use oer_hil_echo::users::Address;
use oer_hil_services_station::{
    Akm, Beacons, HeDemand, LinkStands, Linked, Management, Observer, Protection, Read, Refusals,
    Stands, Transition, Why,
};
use oer_portable_memory_hand_over::exchange::Asking;
use oer_portable_memory_hand_over::one_context::Latest;

/// Nothing came yet.
pub const NOTHING: Stands = Stands {
    transition: Transition::Unsaid,
    beacons: Beacons::Open,
    beacon_news: 0,
    own: [0; 6],
    link: LinkStands::None,
    interrupted: 0,
    failures: 0,
    last_failure: None,
    random_failures: 0,
    address: None,
    linked_us: 0,
    leased_us: 0,
    now_us: 0,
};

/// Say in `stands` what the station and the network say, for good, or until the controller is gone.
pub async fn follow(
    mut asks: Asking<'_, (), station::Standing>,
    addresses: Asking<'_, (), Address>,
    clock: &impl Clock,
    stands: &Latest<Stands>,
) {
    let mut now = NOTHING;
    let (mut standing, mut address) = (asks.ask(()), addresses.ask(()));
    loop {
        match select(standing.arrived(), address.arrived()).await {
            Either::First(()) => match standing.try_answered() {
                Ok((Ok(said), end)) => {
                    asks = end;
                    now.link = match said.link {
                        station::LinkStands::None => LinkStands::None,
                        station::LinkStands::Linked(link) => {
                            now.linked_us = clock.now().as_micros();
                            LinkStands::Linked(linked(&link))
                        }
                        station::LinkStands::Interrupted { why: reason, .. } => {
                            if matches!(now.link, LinkStands::Linked(_)) {
                                now.interrupted = now.interrupted.saturating_add(1);
                            }
                            LinkStands::Interrupted(why(reason))
                        }
                        station::LinkStands::GivenUp(reason) => LinkStands::GivenUp(why(reason)),
                    };
                    if let Failures::Some { count, last } = said.failures {
                        now.failures = count.get();
                        now.last_failure = Some(why(last));
                    }
                    let beacons = match said.beacons {
                        BeaconsStand::Open => Beacons::Open,
                        BeaconsStand::Proven => Beacons::Proven,
                        BeaconsStand::Refused(refused) => Beacons::Refused(refusals(refused)),
                    };
                    now.transition = match said.transition {
                        station::Transition::Unsaid => Transition::Unsaid,
                        station::Transition::Over => Transition::Over,
                    };
                    if beacons != now.beacons {
                        now.beacons = beacons;
                        now.beacon_news = now.beacon_news.saturating_add(1);
                    }
                    standing = asks.ask(());
                }
                // The controller is gone, and nothing more is said.
                Ok((Err(_), _)) => return,
                Err(waits) => standing = waits,
            },
            Either::Second(()) => match address.try_answered() {
                Ok((Ok(leased), end)) => {
                    now.address = leased;
                    if leased.is_some() {
                        now.leased_us = clock.now().as_micros();
                    }
                    address = end.ask(());
                }
                // The network's users are gone, and nobody says an address.
                Ok((Err(_), _)) => return,
                Err(waits) => address = waits,
            },
        }
        stands.say(now);
    }
}

/// The console's answer.
pub struct Reads<'a, C> {
    pub stands: &'a Latest<Stands>,
    /// How often the random source was refused by its own health tests.
    pub random_failures: &'a Latest<u32>,
    pub own: Eui48,
    pub clock: C,
}

impl<C: Clock> Observer for Reads<'_, C> {
    fn read(&mut self, Read: Read) -> Stands {
        let now: Instant = self.clock.now();
        Stands {
            own: self.own.octets(),
            now_us: now.as_micros(),
            random_failures: self.random_failures.read(),
            ..self.stands.read()
        }
    }
}

/// A link as the host is told of it.
pub fn linked(link: &Link) -> Linked {
    Linked {
        channel: link.channel.number(),
        protection: match link.security {
            LinkSecurity::Open => Protection::Open,
            LinkSecurity::Rsn { akm, management } => Protection::Rsn {
                akm: match akm {
                    station::Akm::Psk => Akm::Psk,
                    station::Akm::PskSha256 => Akm::PskSha256,
                    station::Akm::Sae => Akm::Sae,
                },
                management: match management {
                    station::FrameProtection::Protected => Management::Protected,
                    station::FrameProtection::Unprotected => Management::Unprotected,
                },
            },
        },
        demand: match link.demand {
            station::HeDemand::Met => HeDemand::Met,
            station::HeDemand::Disregarded => HeDemand::Disregarded,
        },
    }
}

/// A failure as the host is told of it.
pub fn why(failure: StationFailure) -> Why {
    match failure {
        StationFailure::Radio(_) | StationFailure::RadioOff(_) => Why::Radio,
        StationFailure::NotTaken(_) => Why::NotTaken,
        StationFailure::Station(reason) => match reason {
            StaDisconnectReason::NotFound { .. } => Why::NotFound,
            StaDisconnectReason::HandshakeFailed => Why::Handshake,
            StaDisconnectReason::Sae(StaSaeFailure::Rejected { status_code }) => Why::SaeRefused {
                status: status_code.value(),
            },
            StaDisconnectReason::NoRandom | StaDisconnectReason::Sae(StaSaeFailure::NoRandom) => {
                Why::NoRandom
            }
            StaDisconnectReason::Sae(_) => Why::Sae,
            StaDisconnectReason::NoHashToElement { .. } => Why::NoHashToElement,
            StaDisconnectReason::AuthenticationFailed => Why::Authentication,
            StaDisconnectReason::AssociationFailed => Why::Association,
            StaDisconnectReason::Peer { reason_code } => Why::AccessPoint {
                reason: reason_code.value(),
            },
            StaDisconnectReason::Lost => Why::Lost,
            StaDisconnectReason::BeaconsRefused(refused) => Why::BeaconsRefused(refusals(refused)),
            StaDisconnectReason::BeaconContradicts(_) => Why::BeaconContradicts,
            StaDisconnectReason::Requested => Why::Requested,
            StaDisconnectReason::SaQueryTimeout => Why::SaQueryTimeout,
            StaDisconnectReason::NoAdmittedFormat { .. }
            | StaDisconnectReason::NotAMember { .. }
            | StaDisconnectReason::HeWithoutHtCapabilities { .. }
            | StaDisconnectReason::UnsupportedEdca
            | StaDisconnectReason::NoAdmittedAccessCategory => Why::NotAdmitted,
            StaDisconnectReason::HeNotGranted | StaDisconnectReason::HtNotGranted => {
                Why::FormatNotGranted
            }
            StaDisconnectReason::TransmitRefused(_) => Why::TransmitRefused,
            StaDisconnectReason::Refused(_) | StaDisconnectReason::Arbiter(_) => Why::Arbiter,
        },
    }
}

const fn refusals(refused: BeaconRefusals) -> Refusals {
    Refusals {
        unprotected: refused.unprotected,
        unknown_key: refused.unknown_key,
        replayed: refused.replayed,
        forged: refused.forged,
    }
}

#[cfg(test)]
mod tests {
    use core::future::Future as _;
    use core::pin::pin;
    use core::task::{Context, Waker};

    use oer_portable_memory_hand_over::exchange::Exchange;

    use super::*;

    struct At(u64);

    impl Clock for At {
        fn now(&self) -> Instant {
            Instant::from_micros(self.0)
        }
    }

    /// Each address that the network's users answer is said, and the next is asked for at once: they may be on
    /// another hart, and what they are not asked they do not say.
    #[test]
    fn an_address_is_said_and_the_next_one_asked_for() {
        let (mut standing, mut lease) = (Exchange::new(), Exchange::<(), Address>::new());
        let (asks, _controller) = standing.split();
        let (addresses, mut users) = lease.split();
        let (clock, stands) = (At(7), Latest::new(NOTHING));
        let mut follows = pin!(follow(asks, addresses, &clock, &stands));
        let mut cx = Context::from_waker(Waker::noop());
        for (address, leased_us) in [(Some([192, 0, 2, 7]), 7), (None, 7)] {
            assert!(follows.as_mut().poll(&mut cx).is_pending());
            users.try_next().expect("it is asked").give(address);
            assert!(follows.as_mut().poll(&mut cx).is_pending());
            let now = stands.read();
            assert_eq!((now.address, now.leased_us), (address, leased_us));
        }
    }
}
