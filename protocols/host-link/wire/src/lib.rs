//! The frame between a program on a chip and its host (`README.md` is its contract).
//!
//! One frame carries every kind: a line of the program's log, a request and its answer, an
//! event. [`write`] makes one in its caller's place, [`Receiver`] finds the frames in a stream
//! of octets and gives the rest back as it came, and [`Order`] says of a device's frames which
//! were lost.
//!
//! Nothing here waits, keeps a clock or knows a carrier.

#![no_std]
#![forbid(unsafe_code)]

mod body;
mod frame;
mod order;
mod receive;
mod stuffing;
mod text;

pub use body::{
    Answer, Asked, BodyError, Credit, Event, Hello, Key, Kind, Lane, LaneNames, LaneSaid, Level,
    Log, Lost, MAX_LANES, Request, RequestNumber, Sent, Speaker, Stage, Stamp, Subscription,
    Tables, TooManyLanes,
};
pub use frame::{Full, Head, Octets, VERSION, framed, write, write_asked, write_sent};
pub use order::{Arrival, Order, Speaking};
pub use receive::{Broken, Frame, Piece, Receiver};
pub use text::{Table, Text};

#[cfg(test)]
extern crate std;
#[cfg(test)]
mod tests;
