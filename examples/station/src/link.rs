//! The program's word on its link: it wants one for as long as it runs, however long its router is away.
//!
//! The station tries as often as the program's policy says (`settings::RETRY`), and then it is given up and says why. The program
//! rests, and asks again; it has no last time. A policy without a last attempt would wait as long, and the program here says no more of an
//! attempt that failed than that the station was given up ([`Standing::failures`](oer::station::Standing) has each), so nobody would hear
//! that the password is wrong.

use embassy_futures::select::{Either, select};
use oer::host_link::{Text, text};
use oer::station::{
    ConnectRefused, Connected, LinkStands, ReasonCode, StaDisconnectReason, StaProfile, Station,
    StationFailure, StationWatch,
};
use oer::time::{Duration, Timer};

/// Between a station that was given up and the next Connect.
pub const REST: Duration = Duration::from_secs(10);

/// Keep the station linked to `network` until nobody serves it, and `say` where it stands. Why a round came to nothing is said by the
/// answer to its Connect alone: the watch may have the word of the round before.
pub async fn stays<K>(
    station: &mut Station<'_, K>,
    watch: &mut StationWatch<'_>,
    network: &StaProfile<K>,
    timer: &impl Timer,
    mut say: impl FnMut(&LinkStands),
) {
    // What was said last of the link: the station tells of its beacons and its failures too.
    let mut link = LinkStands::None;
    loop {
        let mut beside = async || {
            loop {
                match next(watch, &mut link).await {
                    // The Connect's answer says it.
                    Some(LinkStands::GivenUp(_)) => {}
                    Some(now) => say(&now),
                    None => return,
                }
            }
        };
        match select(station.connect(network), beside()).await {
            // A link that is lost the station seeks by itself, as often as the policy says: until it is lost for good.
            Either::First(Ok(Connected::Linked(_))) => loop {
                let Some(now) = next(watch, &mut link).await else {
                    return;
                };
                say(&now);
                if matches!(now, LinkStands::GivenUp(_)) {
                    break;
                }
            },
            Either::First(Ok(Connected::GivenUp(why))) => say(&LinkStands::GivenUp(why)),
            // Nobody else has the station or its radio here, and the program would ask again.
            Either::First(Ok(Connected::Replaced))
            | Either::First(Err(ConnectRefused::Linked | ConnectRefused::GoesOn)) => {}
            Either::First(Err(ConnectRefused::Unserved)) | Either::Second(()) => return,
        }
        timer.wait_until(timer.now().saturating_add(REST)).await;
    }
}

/// How the link stands, once that is not `last`; `None` as nobody says it any more.
async fn next(watch: &mut StationWatch<'_>, last: &mut LinkStands) -> Option<LinkStands> {
    loop {
        let now = watch.changed().await?.link;
        if core::mem::replace(last, now) != now {
            return Some(now);
        }
    }
}

/// The few reasons that somebody at the board can do something about.
pub fn word(why: StationFailure) -> Text {
    match why {
        StationFailure::Radio(_) | StationFailure::RadioOff(_) => text!("the radio failed"),
        StationFailure::NotTaken(_) => text!("the station was busy"),
        StationFailure::Station(why) => match why {
            StaDisconnectReason::NotFound { .. } => text!("the network is not there"),
            StaDisconnectReason::Lost => text!("the network is gone"),
            // By WPA2 the access point alone sees that the keys are not the same: it waits for a Message 2 that verifies, and
            // then ends the association so. By WPA3 the station sees it too.
            StaDisconnectReason::Sae(_)
            | StaDisconnectReason::HandshakeFailed
            | StaDisconnectReason::Peer {
                reason_code: ReasonCode::FOUR_WAY_HANDSHAKE_TIMEOUT,
            } => text!("the password was not taken"),
            StaDisconnectReason::Peer { .. } => text!("the access point ended it"),
            _ => text!("the join came to nothing"),
        },
    }
}

#[cfg(test)]
mod tests;
