#![no_std]
#![forbid(unsafe_code)]
//! The HIL service of a station whose radio is made to fail. Each cause for which the radio asks for its own stop is made
//! by one write, which is the probe's (`esp32s31-station-fails`) and no product's.

use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

oer_protocols_host_link_wire::messages! {
    endpoint Provoke = "station-fails/provoke" => Provoked;
    topic Provoked = "station-fails/provoked";
}

/// Make the radio fail.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Provoke {
    pub cause: Cause,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Cause {
    /// The MAC's fatal assertion rises.
    Fatal,
    /// The MAC's line is raised by what its handler does not look for, and stays so.
    Nothing,
    /// The walker of the receive ring is led out of it, into memory of the probe's.
    Walker,
    /// No chain has an end any more: one that is on the air. One that is not yet finds no free channel.
    NoEnd,
    /// Chains go and end again as before [`Cause::NoEnd`].
    Ends,
    /// A chain's end is given a status that has no name, before the port reads it.
    Completion,
}

/// The word that was written, before the write and behind it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Provoked {
    Written {
        before: u32,
        behind: u32,
    },
    /// No chain ended while the probe waited for one.
    NoChain,
    /// No radio runs.
    NoRadio,
}

oer_protocols_host_link_device::service! {
    /// The service's request.
    pub enum Request (observer = Observer, commands = Command, commander = Commander) {
        Provoke(Provoke) => observe provoke,
    }
}
