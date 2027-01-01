//! What the console's task asks of the data's level, and what that answers. A command of the host's that
//! the network has a part in is asked in several ([`crate::owner`]).

use core::num::NonZeroU8;

use oer_hil_services_wifi_port::{
    Category, Disturbance, Forge, Interface, Join, Key, Listen, Looks, Move, PowerMode, Queues,
    Rate, Received, Refusal, Renew, Settled, StartBss,
};

use crate::image::Answer;

/// Whom frames go to.
#[derive(Clone, Copy)]
pub(crate) enum To {
    /// The peer of the host's number.
    Peer(u8),
    /// The access point's group.
    Group,
}

/// A frame that a station's controller gives.
#[derive(Clone, Copy)]
pub(crate) enum Own {
    /// A Probe Request.
    Probes,
    /// Data from an address that nobody has.
    Forged(Forge),
}

/// A question to the data's level.
#[derive(Clone)]
pub(crate) enum Ask {
    BringUp,
    Reinstall,
    Disturb(Disturbance),
    WatchMemory(Looks),
    Stop,
    Join(Join),
    Renew(Renew),
    Agree(u8, Category),
    StartBss(StartBss),
    HearGroup(Key),
    /// Send so many frames of the station's own.
    Own(Own, u16),
    Listen(Listen),
    SetPowerMode(PowerMode),
    Move(Move),
    SetRate(Rate),
    /// Watch the channel in windows of so many microseconds.
    WatchChannel(u32),
    Lines,
    /// Frames are to go: the counts of what settles begin anew.
    Begins(To),
    /// Wait until so many chains settled since then.
    Settles(u16),
    /// End the link of peer `at` once `behind` chains settled.
    Leave {
        at: u8,
        behind: u16,
    },
    /// End the interface once `behind` chains settled.
    EndInterface {
        of: Interface,
        behind: u16,
    },
    /// Leave the channel once `behind` chains settled, and come back.
    MoveUnder {
        away: u8,
        home: u8,
        behind: u16,
    },
    /// Wait until the group's frames went: the network wrote them all.
    GroupWent,
    /// Frames of the first two peers go on to each other from now on.
    Relays(Queues),
    /// Wait until none of those is in the port.
    RelayWent(Queues),
    /// What the data's level counts of what came.
    Took,
}

/// An answer of the data's level.
#[derive(Clone)]
pub(crate) enum Reply {
    /// The host's, whole.
    Host(Answer),
    /// Nothing was done.
    Refused(Refusal),
    /// The address that the frames go to.
    Began([u8; 6]),
    Settled(Settling),
    /// The link ended, and so many frames were on the air.
    Left {
        settled: Settled,
        on_the_air: u32,
    },
    /// The interface ended, so many microseconds behind its command.
    Ended {
        micros: u32,
    },
    /// The radio came back, its gate shut within so many microseconds.
    CameBack {
        shut_micros: u32,
        /// How long the two tunings took, there and back.
        tuned_micros: [u32; 2],
    },
    /// Not within the bound.
    Hung,
    /// The group's frames went, in so many chains.
    GroupWent {
        ends: u32,
    },
    /// The addresses of the two.
    Relays([[u8; 6]; 2]),
    RelayWent(Settled),
    Took(Received),
}

/// How a wait for chains' ends ended, with what settled.
#[derive(Clone, Copy)]
pub(crate) enum Settling {
    Settled(Settled),
    Hung(Settled),
    NeedsStop(Settled),
}

/// The attempts of each frame that is relayed by `over`.
pub(crate) const fn attempts(over: Queues) -> NonZeroU8 {
    match over {
        Queues::One => NonZeroU8::MIN,
        Queues::Two => const { NonZeroU8::new(oer_hil_services_wifi_port::ATTEMPTS).unwrap() },
    }
}
