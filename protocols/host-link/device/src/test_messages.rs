//! Messages of a test program's own services, as its dictionary declares them.

use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

oer_protocols_host_link_wire::messages! {
    endpoint Probe = "test/probe" => ProbeArmed;
    topic ProbeArmed = "test/probe/armed";
    endpoint Switch = "test/switch" => Switched;
    topic Switched = "test/switched";
    endpoint Trigger = "test/trigger" => Triggered;
    topic Triggered = "test/triggered";
    endpoint Retrigger = "test/retrigger" => Triggered;
    endpoint Put<'p> = "test/put" => Switched;
    endpoint Get = "test/get" => Octets<'a>;
    topic Octets<'p> = "test/octets";
    stream Open = "test/open" => Opening, Counted;
    stream OpenOther = "test/open/other" => Opening, Octets<'a>;
    topic Opening = "test/opening";
    topic Counted = "test/counted";
}

/// How a probe request should behave.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum ProbeMode {
    Complete,
    Stall,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Probe(pub ProbeMode);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct ProbeArmed(pub ProbeMode);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Switch;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Switched;

/// Asked by two services at once.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Trigger;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Triggered;

/// Answered as [`Trigger`] is: two services of a program that share a response.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Retrigger;

/// A request that borrows its octets from the frame it comes in.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Put<'p>(pub &'p [u8]);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Get;

/// An answer that borrows its octets from where they lie.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Octets<'p>(pub &'p [u8]);

/// Opens a stream, or asks for what opens none.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Open {
    Stream,
    Nothing,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct OpenOther;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Opening;

/// The events of a stream since it was opened.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Counted(pub u8);
