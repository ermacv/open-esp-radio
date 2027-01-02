#![forbid(unsafe_code)]

//! What a monitor capture heard, a transmitter at a time, and what it did not hear.
//!
//! A count of the air is set against a count of a driver. So a capture is evidence only where
//! it says how much it missed. The kernel's drops are `tcpdump`'s to count; the two ends of a
//! capture are [`Table::within`]'s; and a frame that the listener's radio missed is told by the
//! transmitter's own peer: an acknowledgement, or a bit of a BlockAck, for a frame that the
//! capture does not hold ([`Row::unheard`]).
//!
//! It knows two formats, the capture's ([`pcap`], [`radiotap`]) and the frames of the standard
//! (`oer-protocols-ieee80211-wire`), and no equipment, address or scenario: the run gives them.

mod a_set;
mod beacons;
mod block_ack;
mod comeback;
mod ends;
mod farewells;
mod group_key;
mod joining;
mod levels;
mod overlap;
mod pcap;
pub mod radiotap;
mod sequence;
mod sleep;
mod tally;
mod waiting;
mod widening;

pub use a_set::{Told, told};
pub use beacons::beacons_late;
pub use block_ack::block_acks;
pub use comeback::{Heard, Step, between};
pub use ends::{Ended, open_ends};
pub use farewells::{Farewell, Receiver, farewells, farewells_again, receivers};
pub use group_key::{UnderAKey, group_keys};
pub use joining::{Joining, Request, Response, Ways, joining};
pub use levels::{AtARate, Kind, Levels, Rates, Sent, Way, levels, sent_by};
pub use overlap::{Overlap, Report};
pub use pcap::{Record, Records, Refusal};
pub use radiotap::Fcs;
pub use sleep::{Sleep, behind_the_beat};
pub use tally::{Count, End, Listened, Rate, Row, Station, Table, Touch, judge};
pub use waiting::{Untold, Waits, Went};
pub use widening::{Wide, Widening};

#[cfg(test)]
mod tests;
