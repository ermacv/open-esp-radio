//! Where the station and its address stand: the task that is told, and the console's answer of it.

use embassy_futures::select::{Either, select};
use oer::network::Eui48;
use oer::network::runtime::Watch;
use oer::station::{
    self, BeaconRefusals, BeaconsStand, Link, LinkSecurity, StaDisconnectReason, StationFailure,
};
use oer::time::{Clock, Instant};
use oer_hil_services_station::{
    Akm, Beacons, LinkStands, Linked, Management, Observer, Protection, Read, Refusals, Stands, Why,
};
use oer_portable_memory_hand_over::exchange::Asking;
use oer_portable_memory_hand_over::one_context::Latest;

/// Nothing came yet.
pub const NOTHING: Stands = Stands {
    beacons: Beacons::Open,
    beacon_news: 0,
    own: [0; 6],
    link: LinkStands::None,
    interrupted: 0,
    address: None,
    linked_us: 0,
    leased_us: 0,
    now_us: 0,
};

/// Say in `stands` what the station and the network say, for good, or until the controller is gone.
pub async fn follow(
    mut asks: Asking<'_, (), station::Standing>,
    mut address: Watch<'_>,
    clock: &impl Clock,
    stands: &Latest<Stands>,
) {
    let mut now = NOTHING;
    let mut standing = asks.ask(());
    loop {
        match select(standing.arrived(), address.changed()).await {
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
                    let beacons = match said.beacons {
                        BeaconsStand::Open => Beacons::Open,
                        BeaconsStand::Proven => Beacons::Proven,
                        BeaconsStand::Refused(refused) => Beacons::Refused(refusals(refused)),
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
            Either::Second(said) => {
                let leased = said.and_then(|said| said.ipv4());
                now.address = leased.map(|leased| leased.address().octets());
                if leased.is_some() {
                    now.leased_us = clock.now().as_micros();
                }
            }
        }
        stands.say(now);
    }
}

/// The console's answer.
pub struct Reads<'a, C> {
    pub stands: &'a Latest<Stands>,
    pub own: Eui48,
    pub clock: C,
}

impl<C: Clock> Observer for Reads<'_, C> {
    fn read(&mut self, Read: Read) -> Stands {
        let now: Instant = self.clock.now();
        Stands {
            own: self.own.octets(),
            now_us: now.as_micros(),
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
    }
}

/// A failure as the host is told of it.
pub fn why(failure: StationFailure) -> Why {
    match failure {
        StationFailure::Radio(_) | StationFailure::RadioOff(_) => Why::Radio,
        StationFailure::NotTaken(_) => Why::Other,
        StationFailure::Station(reason) => match reason {
            StaDisconnectReason::NotFound { .. } => Why::NotFound,
            StaDisconnectReason::HandshakeFailed => Why::Handshake,
            StaDisconnectReason::Sae(_) => Why::Sae,
            StaDisconnectReason::AuthenticationFailed => Why::Authentication,
            StaDisconnectReason::AssociationFailed => Why::Association,
            StaDisconnectReason::Peer { reason_code } => Why::AccessPoint {
                reason: reason_code.value(),
            },
            StaDisconnectReason::Lost => Why::Lost,
            StaDisconnectReason::BeaconsRefused(refused) => Why::BeaconsRefused(refusals(refused)),
            StaDisconnectReason::BeaconContradicts(_) => Why::BeaconContradicts,
            StaDisconnectReason::Requested => Why::Requested,
            _ => Why::Other,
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
