#![no_std]
#![forbid(unsafe_code)]

//! The bridge between an Ethernet network and the IEEE 802.11 data engine: neither knows the
//! other, and this crate has an end for each.
//!
//! [`Radio`] is the network as the engine sees it, on the data's level; [`Port`] is the engine as
//! the network sees it, a port that lends its buffers, on the application's. Between them lie
//! [`Lanes`], whose place the composition gives. [`Both`] joins the [`Radio`]s of a station and an access
//! point on one radio. [`qos`] says which user priority a packet has.

#[cfg(test)]
extern crate std;

mod both;
mod lanes;
mod port;
pub mod qos;
mod radio;

pub use both::{Both, RadioEnd, Raises};
pub use lanes::{Ends, Interface, Lanes, Marks, Places};
pub use port::{Kept, Port};
pub use radio::{Counted, Radio};

#[cfg(all(test, feature = "loom"))]
mod tests;
#[cfg(all(test, not(feature = "loom")))]
mod tests_of_a_short_lane;
