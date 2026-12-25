//! What a program and its host say to each other over one stream: the host's requests with their
//! answers, and the lines of the program's log. The chip's module of the same name serves it.
//!
//! **A log.** Each task or level that logs has a lane ([`LanePlace`]), and says a line by
//! [`log`]. It waits for nothing: what finds no room is lost and counted, and the host is told.
//! The text stays in the ELF; `cargo fw monitor` shows it.
//!
//! **A service** is declared by [`service`], and its keys by [`image_keys`].

/// A lane's place, its writer's end, and the link's ends of all of them.
pub use oer_protocols_host_link_device::lanes::{Lane, LaneEnd, LanePlace, Lanes, Logs, Said};
/// The link's state, which the program places once.
pub use oer_protocols_host_link_device::link::Writer;
/// A program that serves nothing of its own.
pub use oer_protocols_host_link_device::service::NoRequests;
pub use oer_protocols_host_link_device::{image_keys, log, service};
/// What a line shows: a number as hexadecimal, an address with its dots, a word of a closed set
/// ([`text`]), an error by its path.
pub use oer_protocols_host_link_line::{DiagPath, DiagnosticPath, Hex, Ipv4, LineValue, text};
pub use oer_protocols_host_link_wire::{Level, Text, messages};
