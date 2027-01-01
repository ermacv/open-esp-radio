//! The program's word on its link: it wants one for as long as it runs, however long its router is away.
//!
//! The station tries as often as the program's policy says (`settings::RETRY`), and then it is given up and says why. The program
//! rests, and asks again; it has no last time. A policy without a last attempt would wait as long, and the program here says no more of an
//! attempt that failed than that the station was given up ([`Standing::failures`] has each), so nobody would hear that the password is wrong.

use embassy_futures::select::{Either, select};
use oer::host_link::{Text, text};
use oer::station::{
    ConnectEnd, Connected, LinkStands, ReasonCode, StaDisconnectReason, Standing, StationFailure,
};
use oer::time::{Duration, Instant, Timer};
use oer_portable_memory_hand_over::exchange::{Asked, Asking};

/// Between a station that was given up and the next Connect.
pub const REST: Duration = Duration::from_secs(10);

/// Where the program's Connect is.
enum Connect<'d> {
    /// The station works on it: it joins, and tries again.
    Asked(Asked<'d, (), ConnectEnd>),
    /// It was answered by a link. One that is lost the station seeks by itself, as often as the policy says.
    Linked(Asking<'d, (), ConnectEnd>),
    /// The station was given up.
    Rests(Asking<'d, (), ConnectEnd>, Instant),
}

/// Keep the station linked until its controller is gone, and `say` where it stands: why each round came to nothing among it, by the
/// answer to the round's Connect. The station's own word of that comes once, and not again while it stays the same.
pub async fn stays(
    connect: Asking<'_, (), ConnectEnd>,
    standing: Asking<'_, (), Standing>,
    timer: &impl Timer,
    mut say: impl FnMut(&LinkStands),
) {
    let mut connect = Connect::Asked(connect.ask(()));
    let mut standing = standing.ask(());
    // What was said last of the link: the station tells of its beacons and its failures too.
    let mut link = LinkStands::None;
    let rests = |end| Connect::Rests(end, timer.now().saturating_add(REST));
    loop {
        // What came of the Connect; nothing where it is the station's word that came.
        connect = match connect {
            Connect::Asked(mut asked) => match select(asked.arrived(), standing.arrived()).await {
                Either::First(()) => match asked.try_answered() {
                    Ok((Ok(Ok(Connected::Linked(_) | Connected::Replaced)), end)) => {
                        Connect::Linked(end)
                    }
                    Ok((Ok(Ok(Connected::GivenUp(why))), end)) => {
                        say(&LinkStands::GivenUp(why));
                        rests(end)
                    }
                    Ok((Ok(Err(_)), end)) => rests(end),
                    Ok((Err(_), _)) => return,
                    Err(asked) => Connect::Asked(asked),
                },
                Either::Second(()) => Connect::Asked(asked),
            },
            Connect::Linked(end) => {
                standing.arrived().await;
                Connect::Linked(end)
            }
            Connect::Rests(end, until) => {
                match select(timer.wait_until(until), standing.arrived()).await {
                    Either::First(()) => Connect::Asked(end.ask(())),
                    Either::Second(()) => Connect::Rests(end, until),
                }
            }
        };
        standing = match standing.try_answered() {
            Ok((Ok(said), end)) => {
                let another = said.link != link;
                link = said.link;
                connect = match (connect, said.link) {
                    // A link that stood is lost for good.
                    (Connect::Linked(link), LinkStands::GivenUp(_)) => {
                        say(&said.link);
                        rests(link)
                    }
                    // The Connect's answer says it.
                    (connect, LinkStands::GivenUp(_)) => connect,
                    (connect, _) => {
                        if another {
                            say(&said.link);
                        }
                        connect
                    }
                };
                end.ask(())
            }
            Ok((Err(_), _)) => return,
            Err(waits) => waits,
        };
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
