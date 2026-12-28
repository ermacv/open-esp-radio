//! The frame between a program on a chip and its host (`README.md` is its contract).
//!
//! One frame carries every kind: a line of the program's log, a request and its answer, an
//! event. [`write`] makes one in its caller's place, [`Receiver`] finds the frames in a stream
//! of octets and gives the rest back as it came, and [`Order`] says of a device's frames which
//! were lost. What a request asks and an answer tells is a [`Message`], known by its [`Key`];
//! what every program is asked by itself lies in [`base`].
//!
//! Nothing here waits, keeps a clock or knows a carrier.

#![no_std]
#![forbid(unsafe_code)]

pub mod base;
mod body;
mod frame;
mod message;
mod order;
mod receive;
mod stuffing;
mod text;

pub use body::{
    Answer, Asked, Before, BodyError, CRASH_ADDRESSES, CrashStack, Credit, Event, Hello, Image,
    Kind, Lane, LaneNames, LaneSaid, Level, Log, Lost, MAX_LANES, Refusal, RejectReason, Request,
    RequestNumber, Sent, Speaker, Stage, Stamp, TooManyLanes, Turn,
};
pub use frame::{
    Full, Head, MAX_PAYLOAD, Octets, PLACE, VERSION, framed, write, write_answer, write_asked,
    write_event, write_request, write_sent,
};
pub use message::{Endpoint, Key, Message, Opens, Service, Undecoded, Whole, read};
pub use order::{Arrival, Order, Speaking};
pub use receive::{Broken, Frame, Piece, Receiver, may_be_a_frame};
pub use text::{Table, Text};

#[cfg(test)]
extern crate std;
#[cfg(test)]
mod tests;
