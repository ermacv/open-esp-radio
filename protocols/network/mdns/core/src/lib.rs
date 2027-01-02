#![no_std]
#![forbid(unsafe_code)]

//! Multicast DNS without input and output: a host that has a name and services in its local network, defends them and answers
//! for them (RFC 6762 and 6763).
//!
//! [`Responder`] is the machine, and [`Finder`] the one that looks for others, which hears the same messages. Who runs it gives it what came and the time, and takes messages and the next time from it.

mod finder;
mod found;
mod responder;

pub use finder::{Does, Finder, Host, Listens, Nobody, NotFound, Notes, Rest, Room};
pub use found::{Found, HostName, Service};
pub use responder::{Came, Here, NoRoom, Out, Responder, Stands, To};
